//! Reading articles, and diagnostics for the entries that
//! [`crate::presentation`] writes (ISO 32000-2 12.2, 12.4.3, 12.4.4, 14.11.2).

use crate::geometry::Rect;
use crate::presentation::{Duplex, PageBox, PageLayout, PageMode, is_thumbnail_space};
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use crate::tags::Push;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Object, ObjectId, Result, decode_text_string};
use std::collections::{BTreeMap, BTreeSet};

/// An article of a document (12.4.3).
#[derive(Debug, Clone, PartialEq)]
pub struct ArticleInfo {
    /// The thread dictionary.
    pub id: ObjectId,
    /// The title, if there is one.
    pub title: Option<String>,
    /// The parts in reading order: the page index and the rectangle.
    pub parts: Vec<(usize, Rect)>,
}

/// The rules of Table 164.
pub(crate) fn transition_rules(d: &Dictionary) -> std::result::Result<(), &'static str> {
    const STYLES: [&str; 12] =
        ["Split", "Blinds", "Box", "Wipe", "Dissolve", "Glitter", "R", "Fly", "Push", "Cover", "Uncover", "Fade"];
    let name = |key: &str, allowed: &[&str]| {
        d.get(key).is_none_or(|v| v.as_name().is_some_and(|n| allowed.iter().any(|a| n == a)))
    };
    if !name("S", &STYLES) {
        return Err("unknown transition style S (Table 164)");
    }
    if !name("Dm", &["H", "V"]) || !name("M", &["I", "O"]) {
        return Err("Dm shall be H or V, and M shall be I or O (Table 164)");
    }
    if ["D", "SS"].iter().any(|k| d.get(k).is_some_and(|v| v.as_number().is_none_or(|n| n < 0.0))) {
        return Err("D and SS of a transition shall be numbers that are not negative (Table 164)");
    }
    if !matches!(d.get("B"), None | Some(Object::Boolean(_))) {
        return Err("B of a transition shall be a boolean (Table 164)");
    }
    let style = |s: &str| d.get_name("S").is_some_and(|n| n == s);
    let direction = match d.get("Di") {
        None => true,
        Some(Object::Name(n)) => *n == "None" && style("Fly"),
        Some(v) => match v.as_number() {
            Some(0.0 | 270.0) => true,
            Some(90.0 | 180.0) => style("Wipe"),
            Some(315.0) => style("Glitter"),
            _ => false,
        },
    };
    if direction { Ok(()) } else { Err("this transition cannot have the direction Di (Table 164)") }
}

/// The beads on each page.
type Beads = BTreeMap<ObjectId, Vec<ObjectId>>;

impl Document<'_> {
    /// The articles of the document (12.4.3). Fails if the parts are not
    /// linked as required.
    pub fn articles(&self) -> Result<Vec<ArticleInfo>> {
        let pages = self.pages()?;
        self.read_articles(&pages).map(|(articles, _)| articles)
    }

    fn read_articles(&self, pages: &[PageInfo]) -> Result<(Vec<ArticleInfo>, Beads)> {
        let file = self.file();
        let threads = match self.catalog().get("Threads").map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => Vec::new(),
            Some(Object::Array(threads)) => threads,
            Some(_) => return Err(err("Threads shall be an array (Table 29)")),
        };
        let indices: BTreeMap<ObjectId, usize> = pages.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let mut on_page = Beads::new();
        let mut seen = BTreeSet::new();
        let mut articles = Vec::with_capacity(threads.len());
        for thread in &threads {
            let id = thread.as_reference().ok_or_else(|| err("Threads shall contain references (12.4.3)"))?;
            let dict = file.get_dictionary(id)?;
            let mut parts = Vec::new();
            for (bead, d) in self.beads(id, &dict, &mut seen)? {
                let page = d.get_reference("P").ok_or_else(|| err(format!("bead {bead} has no page P (Table 163)")))?;
                let index =
                    *indices.get(&page).ok_or_else(|| err(format!("the page of bead {bead} does not exist")))?;
                on_page.entry(page).or_default().push(bead);
                parts.push((index, Rect::from_object(&file.resolve(d.get("R").unwrap_or(&Object::Null))?)?));
            }
            let title = match dict.get("I").map(|o| file.resolve(o)).transpose()? {
                Some(Object::Dictionary(info)) => match info.get("Title").map(|o| file.resolve(o)).transpose()? {
                    Some(Object::String(s)) => Some(decode_text_string(s.as_bytes())?.text),
                    _ => None,
                },
                _ => None,
            };
            articles.push(ArticleInfo { id, title, parts });
        }
        Ok((articles, on_page))
    }

    /// Follows the circular list of beads of a thread (Table 163).
    fn beads(
        &self,
        thread: ObjectId,
        dict: &Dictionary,
        seen: &mut BTreeSet<ObjectId>,
    ) -> Result<Vec<(ObjectId, Dictionary)>> {
        let first = dict.get_reference("F").ok_or_else(|| err(format!("thread {thread} has no bead F (Table 162)")))?;
        let mut beads: Vec<(ObjectId, Dictionary)> = Vec::new();
        let mut bead = first;
        loop {
            if !seen.insert(bead) {
                return Err(err(format!("bead {bead} occurs twice (12.4.3)")));
            }
            let d = self.file().get_dictionary(bead)?;
            let owner = d.get_reference("T");
            if owner != Some(thread) && (owner.is_some() || bead == first) {
                return Err(err(format!("T of bead {bead} shall be thread {thread} (Table 163)")));
            }
            if let Some((previous, _)) = beads.last()
                && d.get_reference("V") != Some(*previous)
            {
                return Err(err(format!("V of bead {bead} shall be the previous bead (Table 163)")));
            }
            let next =
                d.get_reference("N").ok_or_else(|| err(format!("bead {bead} has no next bead N (Table 163)")))?;
            beads.push((bead, d));
            if next == first {
                break;
            }
            bead = next;
        }
        if beads[0].1.get_reference("V") != Some(bead) {
            return Err(err(format!("V of the first bead {first} shall be the last one (Table 163)")));
        }
        Ok(beads)
    }

    pub(crate) fn check_presentation(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        for (key, names) in [("PageMode", PageMode::NAMES), ("PageLayout", PageLayout::NAMES)] {
            let value = self.catalog().get(key).and_then(|o| self.file().resolve(o).ok());
            if value.is_some_and(|v| !v.as_name().is_some_and(|n| names.iter().any(|k| n == k))) {
                push("7.7.2", format!("{key} has an unknown value (Table 29)"));
            }
        }
        if let Err(e) = self.check_preferences(pages.len(), push) {
            push("12.2", e.to_string());
        }
        let beads = match self.read_articles(pages) {
            Ok((_, beads)) => Some(beads),
            Err(e) => {
                push("12.4.3", e.to_string());
                None
            }
        };
        for page in pages {
            if let Err(e) = self.check_page_view(page, push) {
                push("7.7.3.3", format!("page {}: {e}", page.id));
            }
            // B is only recommended, but shall be right.
            let Some(beads) = &beads else { continue };
            if let Some(listed) = page.dict.get("B").and_then(|o| self.file().resolve(o).ok()) {
                let listed = listed.as_array().unwrap_or_default().iter().filter_map(Object::as_reference);
                let listed: BTreeSet<ObjectId> = listed.collect();
                let expected = beads.get(&page.id).into_iter().flatten().copied().collect();
                if listed != expected {
                    push("12.4.3", format!("B of page {} shall list the beads on the page (Table 31)", page.id));
                }
            }
        }
    }

    fn check_preferences(&self, pages: usize, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        let preferences = match self.catalog().get("ViewerPreferences").map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => return Ok(()),
            Some(Object::Dictionary(d)) => d,
            Some(_) => return Err(err("ViewerPreferences shall be a dictionary (Table 29)")),
        };
        for (key, value) in preferences.iter() {
            let value = file.resolve(value)?;
            let one_of = |names: &[&str]| value.as_name().is_some_and(|n| names.iter().any(|k| n == k));
            let valid = match key.as_bytes() {
                b"HideToolbar" | b"HideMenubar" | b"HideWindowUI" | b"FitWindow" | b"CenterWindow"
                | b"DisplayDocTitle" | b"PickTrayByPDFSize" => matches!(value, Object::Boolean(_)),
                b"NonFullScreenPageMode" => one_of(&PageMode::NAMES[..4]),
                b"Direction" => one_of(&["L2R", "R2L"]),
                b"ViewArea" | b"ViewClip" | b"PrintArea" | b"PrintClip" => {
                    one_of(&["MediaBox", "CropBox", "BleedBox", "TrimBox", "ArtBox"])
                }
                b"PrintScaling" => one_of(&["None", "AppDefault"]),
                b"Duplex" => one_of(&Duplex::NAMES),
                b"NumCopies" => value.as_integer().is_some_and(|n| n > 0),
                b"PrintPageRange" => {
                    let numbers: Option<Vec<i64>> =
                        value.as_array().and_then(|a| a.iter().map(Object::as_integer).collect());
                    let last = i64::try_from(pages).unwrap_or(i64::MAX);
                    numbers.is_some_and(|n| {
                        let (pairs, rest) = n.as_chunks::<2>();
                        rest.is_empty() && pairs.iter().all(|[a, b]| 1 <= *a && a <= b && *b <= last)
                    })
                }
                // Table 148: only PrintScaling, with a value other than AppDefault.
                b"Enforce" => {
                    let scaling = preferences.get_name("PrintScaling").is_some_and(|n| *n == "None");
                    value.as_array().is_some_and(|names| {
                        names.iter().all(|n| scaling && n.as_name().is_some_and(|n| *n == "PrintScaling"))
                    })
                }
                _ => true,
            };
            if !valid {
                let key = String::from_utf8_lossy(key.as_bytes());
                push("12.2", format!("the viewer preference {key} has an invalid value (Table 147)"));
            }
        }
        Ok(())
    }

    fn check_page_view(&self, page: &PageInfo, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        let value = |key: &str| page.dict.get(key).map(|o| file.resolve(o)).transpose();
        for (key, boundary) in PageBox::ALL {
            let rect = match boundary {
                PageBox::Crop => page.crop_box,
                _ => match value(key)? {
                    None | Some(Object::Null) => continue,
                    Some(rect) => Rect::from_object(&rect)?,
                },
            };
            let media = page.media_box;
            if rect.urx.min(media.urx) <= rect.llx.max(media.llx) || rect.ury.min(media.ury) <= rect.lly.max(media.lly)
            {
                push("14.11.2.1", format!("{key} of page {} is empty or outside of MediaBox", page.id));
            }
        }
        if value("UserUnit")?.is_some_and(|v| v.as_number().is_none_or(|n| n <= 0.0)) {
            push("7.7.3.3", format!("UserUnit of page {} shall be a positive number (Table 31)", page.id));
        }
        if value("Dur")?.is_some_and(|v| v.as_number().is_none_or(|n| n < 0.0)) {
            push("12.4.4.1", format!("Dur of page {} shall be a number of seconds (Table 31)", page.id));
        }
        match value("Trans")? {
            None | Some(Object::Null) => {}
            Some(Object::Dictionary(d)) => {
                if let Err(message) = transition_rules(&d) {
                    push("12.4.4.1", format!("Trans of page {}: {message}", page.id));
                }
            }
            Some(_) => push("12.4.4.1", format!("Trans of page {} shall be a dictionary (Table 31)", page.id)),
        }
        if page.dict.contains_key("Thumb") {
            let id = page.dict.get_reference("Thumb").ok_or_else(|| err("Thumb shall be a stream (Table 31)"))?;
            file.stream_dictionary(id)?.ok_or_else(|| err("Thumb shall be a stream (Table 31)"))?;
            if !is_thumbnail(file, &page.dict)? {
                push("12.3.4", format!("the thumbnail of page {} has a colour space that is not allowed", page.id));
            }
        }
        Ok(())
    }
}

/// Whether `Thumb` of a page, file or folder is a stream with a colour space
/// that thumbnails may have (12.3.4).
pub(crate) fn is_thumbnail(file: &PdfFile<'_>, owner: &Dictionary) -> Result<bool> {
    let Some(id) = owner.get_reference("Thumb") else { return Ok(false) };
    let Some(dict) = file.stream_dictionary(id)? else { return Ok(false) };
    let space = match dict.get("ColorSpace").map(|o| file.resolve(o)).transpose()? {
        // The base of an indexed colour space may be a reference, too.
        Some(Object::Array(items)) => {
            let items = items.iter().take(2).map(|o| file.resolve(o));
            Object::Array(items.collect::<Result<_>>()?)
        }
        other => other.unwrap_or(Object::Null),
    };
    Ok(is_thumbnail_space(&space, |o| o))
}
