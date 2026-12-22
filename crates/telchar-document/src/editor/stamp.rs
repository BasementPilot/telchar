//! Stamps on the pages of existing documents: page numbers, headers, footers,
//! watermarks and Bates numbers. Each is a form XObject (ISO 32000-2 8.10)
//! that the content of the page paints, marked as an artifact (14.8.2.2.2).

use super::DocumentEditor;
use crate::content::{ContentBuilder, parse_content};
use crate::geometry::{Matrix, Rect};
use crate::marked::{Artifact, ArtifactType};
use crate::structure::err;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result};

/// How a stamp is placed, for [`DocumentEditor::stamp_page`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct StampOptions {
    /// Below the content of the page, as a background. The default is
    /// above it.
    pub below: bool,
    /// What the stamp is, for programs that read pages aloud or take their
    /// text. The default is a pagination artifact. `None` leaves the stamp
    /// unmarked, which tagged documents shall not have (14.8.2.2.2).
    pub artifact: Option<Artifact>,
}

impl Default for StampOptions {
    fn default() -> Self {
        Self { below: false, artifact: Some(Artifact { kind: Some(ArtifactType::Pagination), ..Artifact::default() }) }
    }
}

impl StampOptions {
    /// Above the content, as a pagination artifact.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Below the content of the page.
    #[must_use]
    pub fn below(mut self) -> Self {
        self.below = true;
        self
    }

    /// Marks the stamp as this artifact, or not at all.
    #[must_use]
    pub fn artifact(mut self, artifact: Option<Artifact>) -> Self {
        self.artifact = artifact;
        self
    }
}

/// A stamp that waits for [`DocumentEditor::finish`].
#[derive(Debug, Clone)]
pub(super) struct Placed {
    form: ObjectId,
    options: StampOptions,
}

/// What the content of a page leaves open: `q`, marked content and a text
/// object.
#[derive(Debug, Default, PartialEq, Eq)]
struct Open {
    /// How many `Q` have no `q` before them.
    surplus: usize,
    states: usize,
    marks: usize,
    text: bool,
}

fn open_at_end(content: &[u8]) -> Result<Open> {
    let mut open = Open::default();
    for operation in parse_content(content)? {
        match operation.operator.as_slice() {
            b"q" => open.states += 1,
            b"Q" if open.states == 0 => open.surplus += 1,
            b"Q" => open.states -= 1,
            b"BMC" | b"BDC" => open.marks += 1,
            b"EMC" => open.marks = open.marks.saturating_sub(1),
            b"BT" => open.text = true,
            b"ET" => open.text = false,
            _ => {}
        }
    }
    Ok(open)
}

/// From the page as it is shown, with its origin at the lower left corner,
/// to default user space: the crop box turned clockwise by `turn` (Table 31).
fn shown_to_user(area: Rect, turn: i64) -> Matrix {
    let (x, y, width, height) = (area.llx, area.lly, area.width(), area.height());
    match turn {
        90 => Matrix { a: 0.0, b: 1.0, c: -1.0, d: 0.0, e: x + width, f: y },
        180 => Matrix { a: -1.0, b: 0.0, c: 0.0, d: -1.0, e: x + width, f: y + height },
        270 => Matrix { a: 0.0, b: -1.0, c: 1.0, d: 0.0, e: x, f: y + height },
        _ => Matrix::translate(x, y),
    }
}

fn paint(content: &mut ContentBuilder, name: &Name, matrix: Matrix, artifact: Option<&Artifact>) {
    content.save().transform(matrix);
    if let Some(artifact) = artifact {
        content.begin_artifact(artifact);
    }
    content.draw_xobject(name);
    if artifact.is_some() {
        content.end_marked_content();
    }
    content.restore();
}

impl DocumentEditor<'_, '_> {
    /// The crop box of a page within its media box (14.11.2), and how far
    /// it is turned.
    fn shown_area(&self, page: usize) -> Result<(Rect, i64)> {
        let info = self.pages.get(page).ok_or_else(|| err(format!("the document has no page {page}")))?;
        let (media, crop) = (info.media_box, info.crop_box);
        let area = Rect {
            llx: media.llx.min(media.urx).max(crop.llx.min(crop.urx)),
            lly: media.lly.min(media.ury).max(crop.lly.min(crop.ury)),
            urx: media.llx.max(media.urx).min(crop.llx.max(crop.urx)),
            ury: media.lly.max(media.ury).min(crop.lly.max(crop.ury)),
        };
        if !area.is_finite() || area.width() <= 0.0 || area.height() <= 0.0 {
            return Err(err(format!("page {} shows nothing: its crop box is outside of its media box", page + 1)));
        }
        if info.rotate % 90 != 0 {
            return Err(err(format!("Rotate of page {} shall be a multiple of 90 (Table 31)", page + 1)));
        }
        Ok((area, info.rotate.rem_euclid(360)))
    }

    /// The width and the height of a page, counted from 0, as it is shown:
    /// of its crop box, turned by `Rotate`.
    pub fn page_size(&self, page: usize) -> Result<(f64, f64)> {
        let (area, turn) = self.shown_area(page)?;
        Ok(if turn % 180 == 0 { (area.width(), area.height()) } else { (area.height(), area.width()) })
    }

    /// Paints a form XObject on a page, counted from 0: a page number, a
    /// header, a watermark or a picture. The coordinates of the form are
    /// those of the page as it is shown, upright, with the origin at its
    /// lower left corner and the size of [`DocumentEditor::page_size`].
    ///
    /// Make the form with the [`builder`](DocumentEditor::builder):
    /// `add_form`, or `add_svg` for an SVG image. A form can be placed on many
    /// pages, and a page can have many. What the page had drawn stays as it
    /// was: the stamp begins with the graphics state of a new page.
    ///
    /// ```no_run
    /// # fn example(pdf: &[u8], font_file: Vec<u8>) -> telchar_syntax::Result<Vec<u8>> {
    /// use telchar_document::{ArtifactSubtype, Artifact, Document, FormBuilder, Rect, StampOptions};
    ///
    /// let document = Document::open(pdf)?;
    /// let mut editor = document.edit()?;
    /// let font = editor.builder().add_font(font_file)?;
    /// for page in 0..document.pages()?.len() {
    ///     let (width, _) = editor.page_size(page)?;
    ///     let text = format!("{}", page + 1);
    ///     let mut form = FormBuilder::new(Rect::from_size(width, 40.0));
    ///     let text_width = editor.builder().measure(font, &text, 10.0)?;
    ///     form.draw_text(editor.builder(), font, 10.0, (width - text_width) / 2.0, 20.0, &text)?;
    ///     let form = editor.builder().add_form(form)?;
    ///     let artifact = Artifact::pagination(ArtifactSubtype::PageNum);
    ///     editor.stamp_page(page, form, &StampOptions::new().artifact(Some(artifact)))?;
    /// }
    /// editor.finish()
    /// # }
    /// ```
    pub fn stamp_page(&mut self, page: usize, form: ObjectId, options: &StampOptions) -> Result<()> {
        self.shown_area(page)?;
        if !matches!(self.builder.object(form), Some(IndirectBody::Stream(_))) {
            return Err(err(format!("object {form} is no form XObject of the editor's builder")));
        }
        self.stamps.entry(page).or_default().push(Placed { form, options: options.clone() });
        Ok(())
    }

    /// Adds the stamps to the content of their pages.
    pub(super) fn write_stamps(&mut self) -> Result<()> {
        for (page, placed) in std::mem::take(&mut self.stamps) {
            let info = self.pages[page].clone();
            let (area, turn) = self.shown_area(page)?;
            let matrix = shown_to_user(area, turn);
            let content = self.document.page_content(&info)?;
            let open = open_at_end(&content)
                .map_err(|e| err(format!("the content of page {} cannot be read: {}", page + 1, e.message)))?;

            // The resources of the page become its own, with the stamps.
            let mut resources = self.adopt_dictionary(&info.resources, &[]);
            let mut xobjects = match resources.get("XObject") {
                Some(Object::Dictionary(d)) => d.clone(),
                Some(Object::Reference(id)) => {
                    let original = self.existing.get(id).copied().unwrap_or(*id);
                    let dict = self.document.file().get_dictionary(original)?;
                    self.adopt_dictionary(&dict, &[])
                }
                _ => Dictionary::new(),
            };
            let mut names = Vec::new();
            for one in &placed {
                let mut number = 1;
                let name = loop {
                    let name = format!("TS{number}");
                    if !xobjects.contains_key(name.as_str()) || xobjects.get(name.as_str()) == Some(&one.form.into()) {
                        break name;
                    }
                    number += 1;
                };
                let name = Name::new(name.into_bytes())?;
                xobjects.insert(name.clone(), one.form);
                names.push(name);
            }
            resources.set("XObject", xobjects);

            let (mut before, mut after) = (ContentBuilder::new(), ContentBuilder::new());
            for (one, name) in placed.iter().zip(&names) {
                let content = if one.options.below { &mut before } else { &mut after };
                paint(content, name, matrix, one.options.artifact.as_ref());
            }
            let mut first = before.finish()?;
            // A `Q` without `q` would restore the state for the stamp too early.
            first.extend(b"q\n".repeat(open.surplus + 1));
            let mut last = b"\n".to_vec();
            if open.text {
                last.extend_from_slice(b"ET\n");
            }
            last.extend(b"EMC\n".repeat(open.marks));
            last.extend(b"Q\n".repeat(open.states + 1));
            last.extend(after.finish()?);

            let list = match info.dict.get("Contents") {
                Some(contents @ Object::Reference(_)) => match self.document.file().resolve(contents)? {
                    Object::Array(items) => Some(items.iter().map(|o| self.adopt(o)).collect::<Vec<_>>()),
                    _ => None,
                },
                _ => None,
            };
            let first = self.builder.add_stream(Dictionary::new(), &first);
            let last = self.builder.add_stream(Dictionary::new(), &last);
            let id = self.placeholder(info.id);
            let dict = self.dictionary(id)?;
            let mut contents = vec![Object::Reference(first)];
            match dict.get("Contents") {
                Some(Object::Array(items)) => contents.extend(items.iter().cloned()),
                // Also an array can be an object of its own (Table 31).
                Some(Object::Reference(id)) => match list {
                    Some(items) => contents.extend(items),
                    None => contents.push(Object::Reference(*id)),
                },
                _ => {}
            }
            contents.push(Object::Reference(last));
            dict.set("Contents", Object::Array(contents));
            dict.set("Resources", resources);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_pages() {
        let area = Rect::new(10.0, 20.0, 110.0, 220.0);
        // The lower left corner of the page as it is shown.
        assert_eq!(shown_to_user(area, 0).apply(0.0, 0.0), (10.0, 20.0));
        assert_eq!(shown_to_user(area, 90).apply(0.0, 0.0), (110.0, 20.0));
        assert_eq!(shown_to_user(area, 180).apply(0.0, 0.0), (110.0, 220.0));
        assert_eq!(shown_to_user(area, 270).apply(0.0, 0.0), (10.0, 220.0));
        // Upwards on the page as it is shown.
        assert_eq!(shown_to_user(area, 90).apply(0.0, 1.0), (109.0, 20.0));
    }

    #[test]
    fn what_stays_open() {
        let open = open_at_end(b"q q 1 0 0 1 5 5 cm Q /P <<>> BDC BT /F1 1 Tf").unwrap();
        assert_eq!(open, Open { surplus: 0, states: 1, marks: 1, text: true });
        assert_eq!(open_at_end(b"q Q Q EMC").unwrap(), Open { surplus: 1, ..Open::default() });
    }
}
