//! Print production (ISO 32000-2 14.11): the forms of printer's marks
//! (14.11.3), preseparated pages (14.11.4) and the trapping state (14.11.6).
//!
//! Separation dictionaries and the `Trapped` entry of the information
//! dictionary are deprecated in PDF 2.0: they are read from any file, but
//! only written to files of earlier versions. The metadata stream of a
//! document can still say whether it is trapped.

use crate::annotation_reader::AnnotationInfo;
use crate::builder::DocumentBuilder;
use crate::color::{ColorSpace, check_colorants, write_colorants};
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_file::Version;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, encode_text_string, read_text_string,
};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// Whether a document has been modified to include traps, which hide gaps
/// between colourants that are not printed in register (14.11.6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Trapped {
    /// It is fully trapped.
    True,
    /// It is not trapped yet.
    False,
    /// This is not known, or it is trapped in part.
    #[default]
    Unknown,
}

impl Trapped {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::True => "True",
            Self::False => "False",
            Self::Unknown => "Unknown",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [Self::True, Self::False, Self::Unknown].into_iter().find(|t| t.name() == name)
    }
}

/// What the form XObject of a printer's mark says about it (Table 399).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MarkDetails {
    /// `MarkStyle`: the mark in words, for the user.
    pub style: Option<String>,
    /// `Colorants`: Separation spaces of the colourants that belong to the
    /// mark, for example of the fields of a colour bar.
    pub colorants: Vec<ColorSpace>,
}

impl MarkDetails {
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, form: &mut Dictionary) -> Result<()> {
        check_colorants(&self.colorants)?;
        if let Some(style) = &self.style {
            form.set("MarkStyle", encode_text_string(style));
        }
        if !self.colorants.is_empty() {
            form.set("Colorants", write_colorants(doc, &self.colorants)?);
        }
        Ok(())
    }
}

/// A printer's mark as read from a file (14.11.3).
#[derive(Debug, Clone, PartialEq)]
pub struct PrinterMark {
    /// `MN`: the type of the mark, such as `ColorBar`.
    pub name: Option<String>,
    /// The name of the appearance that is shown, if there are several.
    pub state: Option<String>,
    /// The appearances: their names (empty if there is only one), their
    /// forms, and what these say about the mark.
    pub appearances: Vec<(String, ObjectId, MarkDetails)>,
}

/// One page of a document whose colourants are on separate pages
/// (Table 400).
#[derive(Debug, Clone, PartialEq)]
pub struct Separation {
    /// The index of the page that has the marks of this colourant, usually
    /// in `DeviceGray`.
    pub page: usize,
    /// `DeviceColorant`: the colourant to print this page with.
    pub colorant: String,
    /// `ColorSpace`: the Separation or DeviceN space of the colourant, for
    /// showing the page in its colour.
    pub color_space: Option<ColorSpace>,
}

/// A separation to be written by [`DocumentBuilder::finish`].
pub(crate) struct PendingSeparation {
    page: usize,
    entries: Dictionary,
}

fn check_colorant(separation: &Separation) -> Result<()> {
    let matches = |name: &Name| name.as_bytes() == separation.colorant.as_bytes();
    match &separation.color_space {
        None => Ok(()),
        Some(ColorSpace::Separation { name, .. }) if matches(name) => Ok(()),
        Some(ColorSpace::DeviceN(n)) if n.names.iter().any(matches) => Ok(()),
        Some(ColorSpace::Separation { .. } | ColorSpace::DeviceN(_)) => Err(bad(format!(
            "the ColorSpace of a separation shall have the colourant {:?} (Table 400)",
            separation.colorant
        ))),
        Some(_) => Err(bad("the ColorSpace of a separation shall be a Separation or DeviceN space (Table 400)")),
    }
}

impl DocumentBuilder {
    /// Says that pages are the separations of one page, each for one
    /// colourant (14.11.4). The pages have to be added before. This is
    /// deprecated in PDF 2.0 and an error for documents of that version.
    pub fn add_separations(&mut self, separations: &[Separation]) -> Result<()> {
        if self.version() >= Version::PDF_2_0 {
            return Err(bad("separation dictionaries are deprecated in PDF 2.0 (14.11.4)"));
        }
        if separations.is_empty() {
            return Err(bad("a page has at least one separation (14.11.4)"));
        }
        let mut group: Vec<PendingSeparation> = Vec::new();
        for (i, separation) in separations.iter().enumerate() {
            let page = separation.page;
            if page >= self.page_count() {
                return Err(bad(format!("there is no page {page} for a separation")));
            }
            if self.separations.iter().flatten().chain(&group).any(|s| s.page == page) {
                return Err(bad(format!("page {page} belongs to two separations (14.11.4)")));
            }
            if separations[..i].iter().any(|s| s.colorant == separation.colorant) {
                return Err(bad(format!("two separations of a page have the colourant {:?}", separation.colorant)));
            }
            check_colorant(separation)?;
            let mut entries = Dictionary::new().with("DeviceColorant", Name::new(separation.colorant.as_str())?);
            if let Some(space) = &separation.color_space {
                entries.set("ColorSpace", self.color_space_object(space)?);
            }
            group.push(PendingSeparation { page, entries });
        }
        self.separations.push(group);
        Ok(())
    }

    /// The separation dictionaries with the indices of their pages.
    pub(crate) fn separation_dictionaries(&mut self, pages: &[ObjectId]) -> Vec<(usize, Dictionary)> {
        let mut out = Vec::new();
        for group in std::mem::take(&mut self.separations) {
            let list: Vec<Object> = group.iter().map(|s| pages[s.page].into()).collect();
            let list = self.add_object(Object::Array(list));
            out.extend(group.into_iter().map(|s| (s.page, s.entries.with("Pages", list))));
        }
        out
    }
}

/// The lists of the pages that belong together, while separations are read.
struct SeparationLists {
    /// The indices of the pages.
    positions: BTreeMap<ObjectId, usize>,
    /// The lists that are objects of their own.
    known: BTreeMap<ObjectId, Rc<Vec<usize>>>,
}

impl SeparationLists {
    fn new(pages: &[PageInfo]) -> Self {
        let positions = pages.iter().enumerate().rev().map(|(i, page)| (page.id, i)).collect();
        Self { positions, known: BTreeMap::new() }
    }
}

impl Document<'_> {
    /// Whether the document is trapped, as its information dictionary says
    /// (14.3.3); `Unknown` without an entry. In PDF 2.0 this entry is
    /// deprecated, and `pdf:Trapped` in the metadata stream has this
    /// information; that stream is not examined here.
    pub fn trapped(&self) -> Result<Trapped> {
        let info = self.resolved_dictionary(self.file().trailer(), "Info")?.unwrap_or_default();
        match info.get("Trapped").map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(Trapped::Unknown),
            Some(Object::Name(name)) => name
                .as_str()
                .and_then(Trapped::from_name)
                .ok_or_else(|| bad("Trapped shall be True, False or Unknown (Table 349)")),
            Some(_) => Err(bad("Trapped shall be a name (Table 349)")),
        }
    }

    /// The pages that are separations of others, in groups (14.11.4). Empty
    /// for ordinary documents.
    pub fn separations(&self) -> Result<Vec<Vec<Separation>>> {
        let pages = self.pages()?;
        let mut lists = SeparationLists::new(&pages);
        let mut groups = Vec::new();
        let mut seen = vec![false; pages.len()];
        for (index, page) in pages.iter().enumerate() {
            if seen[index] {
                continue;
            }
            let Some((group, _)) = self.separation(&pages, index, &mut lists)? else { continue };
            let mut out = Vec::new();
            for &member in group.iter() {
                if std::mem::replace(&mut seen[member], true) {
                    return Err(bad(format!("page {member} belongs to two separations (14.11.4)")));
                }
                let (_, separation) = self.separation(&pages, member, &mut lists)?.ok_or_else(|| {
                    bad(format!("page {member} is a separation and shall have SeparationInfo (Table 400)"))
                })?;
                out.push(separation);
            }
            if !seen[index] {
                return Err(bad(format!("Pages of {} shall contain the page itself (Table 400)", page.id)));
            }
            groups.push(out);
        }
        Ok(groups)
    }

    /// The pages with which a page belongs together, and its own separation.
    fn separation(
        &self,
        pages: &[PageInfo],
        index: usize,
        lists: &mut SeparationLists,
    ) -> Result<Option<(Rc<Vec<usize>>, Separation)>> {
        let page = &pages[index];
        let Some(d) = self.resolved_dictionary(&page.dict, "SeparationInfo")? else { return Ok(None) };
        let get = |key: &str| d.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o));
        // Usually all pages of a group refer to the same list.
        let id = d.get_reference("Pages");
        let group = match id.and_then(|id| lists.known.get(&id)) {
            Some(group) => group.clone(),
            None => {
                let Object::Array(list) = get("Pages")? else {
                    return Err(bad("Pages of a separation shall be an array (Table 400)"));
                };
                let position = |o: &Object| lists.positions.get(&o.as_reference()?).copied();
                let group: Option<Vec<usize>> = list.iter().map(position).collect();
                let group = group
                    .ok_or_else(|| bad("Pages of a separation shall contain pages of the document (Table 400)"))?;
                let group = Rc::new(group);
                lists.known.extend(id.map(|id| (id, group.clone())));
                group
            }
        };
        let colorant = match get("DeviceColorant")? {
            Object::Name(name) => String::from_utf8_lossy(name.as_bytes()).into_owned(),
            Object::String(name) => read_text_string(name.as_bytes()),
            _ => return Err(bad("DeviceColorant shall be a name or a string (Table 400)")),
        };
        let color_space = match d.get("ColorSpace") {
            None | Some(Object::Null) => None,
            Some(space) => Some(self.color_space(space)?),
        };
        let separation = Separation { page: index, colorant, color_space };
        check_colorant(&separation)?;
        Ok(Some((group, separation)))
    }

    /// The details of a printer's mark; `None` for other annotations.
    pub fn printer_mark(&self, annotation: &AnnotationInfo) -> Result<Option<PrinterMark>> {
        if annotation.subtype != "PrinterMark" {
            return Ok(None);
        }
        let text = |key: &str| -> Result<Option<String>> {
            let value = annotation.dict.get(key).map(|o| self.file().resolve(o)).transpose()?;
            Ok(value.and_then(|o| o.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())))
        };
        let forms = self.resolved_dictionary(&annotation.dict, "AP")?.unwrap_or_default();
        let normal = forms.get("N").ok_or_else(|| bad("a printer's mark shall have an appearance (14.11.3)"))?;
        let mut appearances = Vec::new();
        let is_form = |id| Ok::<_, Error>(matches!(self.file().get(id)?, Some(IndirectBody::Stream(_))));
        match normal.as_reference() {
            Some(id) if is_form(id)? => appearances.push((String::new(), id, self.mark_details(id)?)),
            _ => {
                let Object::Dictionary(states) = self.file().resolve(normal)? else {
                    return Err(bad("the appearance of a printer's mark shall be a form XObject (14.11.3)"));
                };
                for (name, form) in states.iter() {
                    let id = form.as_reference().ok_or_else(|| bad("an appearance shall be a stream (12.5.5)"))?;
                    let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
                    appearances.push((name, id, self.mark_details(id)?));
                }
            }
        }
        Ok(Some(PrinterMark { name: text("MN")?, state: text("AS")?, appearances }))
    }

    fn mark_details(&self, form: ObjectId) -> Result<MarkDetails> {
        let Some(IndirectBody::Stream(stream)) = self.file().get(form)? else {
            return Err(bad("the appearance of a printer's mark shall be a form XObject (14.11.3)"));
        };
        let style = match stream.dict.get("MarkStyle").map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => None,
            Some(Object::String(s)) => Some(read_text_string(s.as_bytes())),
            Some(_) => return Err(bad("MarkStyle shall be a text string (Table 399)")),
        };
        Ok(MarkDetails { style, colorants: self.colorants(&stream.dict)? })
    }

    /// Checks separations, printer's marks and the place of trap networks.
    pub(crate) fn check_production(&self, push: &mut Push<'_>) {
        if let Err(e) = self.trapped() {
            push("14.3.3", e.message);
        }
        let Ok(pages) = self.pages() else { return };
        let mut lists = SeparationLists::new(&pages);
        let separations: Vec<_> = (0..pages.len()).map(|index| self.separation(&pages, index, &mut lists)).collect();
        for (index, page) in pages.iter().enumerate() {
            match &separations[index] {
                Err(e) if matches!(e.kind, ErrorKind::Unsupported(_)) => {}
                Err(e) => push("14.11.4", format!("page {index}: {}", e.message)),
                Ok(None) => {}
                Ok(Some((group, _))) => {
                    if !group.contains(&index) {
                        push("14.11.4", format!("page {index}: Pages shall contain the page itself (Table 400)"));
                    }
                    for &other in group.iter() {
                        let has_same = match &separations[other] {
                            Ok(Some((list, _))) => Rc::ptr_eq(list, group) || list == group,
                            Ok(None) => false,
                            // Reported for that page.
                            Err(_) => true,
                        };
                        if !has_same {
                            let message = format!("page {index}: page {other} shall have the same Pages (Table 400)");
                            push("14.11.4", message);
                            // One is enough: there can be very many.
                            break;
                        }
                    }
                }
            }
            let Ok(annotations) = self.annotations(page) else { continue };
            for annotation in &annotations {
                match self.printer_mark(annotation) {
                    Err(e) if !matches!(e.kind, ErrorKind::Unsupported(_)) => {
                        push("14.11.3", format!("printer's mark on page {index}: {}", e.message));
                    }
                    _ => {}
                }
            }
            let networks = annotations.iter().filter(|a| a.subtype == "TrapNet").count();
            if networks > 1 || (networks == 1 && annotations.last().is_some_and(|a| a.subtype != "TrapNet")) {
                let message = "there shall be at most one trap network annotation, at the end of Annots";
                push("14.11.6", format!("page {index}: {message}"));
            }
        }
    }
}
