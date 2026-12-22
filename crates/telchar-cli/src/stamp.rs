//! `telchar stamp`: page numbers, headers, footers, watermarks and Bates
//! numbers on the pages of an existing file.

use crate::{Access, Failure, page_list, write_new};
use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;
use telchar::document::{
    Artifact, ArtifactSubtype, ArtifactType, DocumentEditor, Edge, ExtGState, FontId, FormBuilder, ImageSource, Matrix,
    Rect, ResourceKind, StampOptions, SvgImage, TransparencyGroup,
};
use telchar::syntax::ObjectId;

/// Where an item is, on the page as it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    /// 0 left, 0.5 in the middle, 1 right.
    x: f64,
    /// 0 bottom, 0.5 in the middle, 1 top.
    y: f64,
}

fn place(name: &str) -> Option<Place> {
    let (y, x) = match name {
        "center" => ("", ""),
        "top" | "bottom" | "left" | "right" => {
            if matches!(name, "top" | "bottom") {
                (name, "")
            } else {
                ("", name)
            }
        }
        _ => name.split_once('-')?,
    };
    let x = match x {
        "left" => 0.0,
        "" => 0.5,
        "right" => 1.0,
        _ => return None,
    };
    let y = match y {
        "bottom" => 0.0,
        "" => 0.5,
        "top" => 1.0,
        _ => return None,
    };
    Some(Place { x, y })
}

/// What is drawn, with the settings that were given before it.
#[derive(Debug, Clone)]
struct Item {
    text: Option<String>,
    picture: Option<String>,
    font: Option<String>,
    size: f64,
    width: Option<f64>,
    place: Place,
    margin: f64,
    color: [f64; 3],
    opacity: f64,
    angle: Option<f64>,
    pages: Option<String>,
    start: u64,
    digits: usize,
    below: bool,
}

impl Item {
    fn new() -> Self {
        Self {
            text: None,
            picture: None,
            font: None,
            size: 10.0,
            width: None,
            place: Place { x: 0.5, y: 0.0 },
            margin: 28.0,
            color: [0.0; 3],
            opacity: 1.0,
            angle: None,
            pages: None,
            start: 1,
            digits: 1,
            below: false,
        }
    }

    /// What it is, for programs that read the page (Table 363).
    fn artifact(&self) -> Artifact {
        let subtype = if self.text.as_deref().is_some_and(|t| t.contains("{number}")) {
            Some(ArtifactSubtype::Bates)
        } else if self.place.y == 1.0 {
            Some(ArtifactSubtype::Header)
        } else if self.place.y == 0.0 {
            Some(ArtifactSubtype::Footer)
        } else if self.place.x == 0.5 {
            Some(ArtifactSubtype::Watermark)
        } else {
            None
        };
        let mut attached = Vec::new();
        for (edge, is) in [
            (Edge::Top, self.place.y == 1.0),
            (Edge::Bottom, self.place.y == 0.0),
            (Edge::Left, self.place.x == 0.0),
            (Edge::Right, self.place.x == 1.0),
        ] {
            if is {
                attached.push(edge);
            }
        }
        if self.place == (Place { x: 0.5, y: 0.5 }) {
            attached.clear();
        }
        Artifact { kind: Some(ArtifactType::Pagination), subtype, attached, ..Artifact::default() }
    }
}

fn number(name: &str, value: &str) -> Result<f64, Failure> {
    value.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{name} needs a number").into())
}

fn color(value: &str) -> Result<[f64; 3], Failure> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    let channel = |at: usize| u8::from_str_radix(hex.get(at..at + 2).unwrap_or("x"), 16).ok();
    match (hex.len(), channel(0), channel(2), channel(4)) {
        (6, Some(r), Some(g), Some(b)) => Ok([r, g, b].map(|c| f64::from(c) / 255.0)),
        _ => Err(format!("--color needs a colour such as #808080, not {value}").into()),
    }
}

/// Reads the command line: the file, the options of the whole run, and the
/// items.
/// The file, the options given once, and what to stamp.
type Call = (String, BTreeMap<&'static str, String>, Vec<Item>);

fn items(args: &[String]) -> Result<Call, Failure> {
    let mut files = Vec::new();
    let mut once = BTreeMap::new();
    let mut items = Vec::new();
    let mut current = Item::new();
    // The last setting that nothing has used yet.
    let mut unused = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = arg.as_str();
        if !arg.starts_with("--") {
            files.push(arg.to_owned());
            continue;
        }
        unused = match arg {
            "--text" | "--picture" => None,
            "--output" | "--password" | "--key" => unused,
            _ => Some(arg),
        };
        if arg == "--below" {
            current.below = true;
            continue;
        }
        if arg == "--above" {
            current.below = false;
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?.clone();
        match arg {
            "--output" | "--password" | "--key" => {
                let name = ["--output", "--password", "--key"].into_iter().find(|n| *n == arg).unwrap_or_default();
                if once.insert(name, value).is_some() {
                    return Err(format!("{arg} is there twice").into());
                }
            }
            "--text" | "--picture" => {
                let mut item = current.clone();
                if arg == "--text" {
                    if value.is_empty() {
                        return Err("--text needs a text".into());
                    }
                    item.text = Some(value);
                } else {
                    item.picture = Some(value);
                }
                items.push(item);
            }
            "--font" => current.font = Some(value),
            "--size" => current.size = number(arg, &value)?,
            "--width" => current.width = Some(number(arg, &value)?),
            "--margin" => current.margin = number(arg, &value)?,
            "--opacity" => current.opacity = number(arg, &value)?,
            "--color" => current.color = color(&value)?,
            "--at" => {
                current.place = place(&value).ok_or_else(|| {
                    format!("--at needs top-left, top, top-right, left, center, right, bottom-left, bottom or bottom-right, not {value}")
                })?;
            }
            "--angle" => current.angle = if value == "diagonal" { None } else { Some(number(arg, &value)?) },
            "--pages" => current.pages = Some(value),
            "--start" => current.start = value.parse().map_err(|_| "--start needs a whole number")?,
            "--digits" => {
                current.digits = value.parse().ok().filter(|d| (1..=20).contains(d)).ok_or("--digits needs 1 to 20")?;
            }
            _ => return Err(format!("there is no option {arg}; see `telchar help stamp`").into()),
        }
    }
    let [path] = &files[..] else { return Err("name one file to stamp".into()) };
    if let Some(setting) = unused.filter(|_| !items.is_empty()) {
        return Err(format!("{setting} has no effect here; settings come before the --text or --picture").into());
    }
    for item in &items {
        if item.size <= 0.0 || item.width.is_some_and(|w| w <= 0.0) || item.margin < 0.0 {
            return Err("--size and --width need positive numbers, --margin one that is not negative".into());
        }
        if !(0.0..=1.0).contains(&item.opacity) {
            return Err("--opacity needs a number from 0 to 1".into());
        }
        if item.text.is_some() && item.font.is_none() {
            return Err("a text needs --font with a font file before it".into());
        }
    }
    Ok((path.clone(), once, items))
}

/// The text of an item on a page, counted from 0.
fn text_on(item: &Item, text: &str, page: usize, pages: usize, labels: Option<&[String]>, count: u64) -> String {
    let number = format!("{:0width$}", item.start.saturating_add(count), width = item.digits);
    let label = labels.and_then(|l| l.get(page)).cloned().unwrap_or_else(|| (page + 1).to_string());
    let values =
        [("{page}", (page + 1).to_string()), ("{pages}", pages.to_string()), ("{label}", label), ("{number}", number)];
    // Labels come from the file, and can look like placeholders.
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (value, length) =
            values.iter().find(|(name, _)| rest.starts_with(name)).map_or(("{", 1), |(n, v)| (v.as_str(), n.len()));
        out.push_str(value);
        rest = &rest[length..];
    }
    out + rest
}

/// Fonts and pictures, each read once.
#[derive(Default)]
struct Loaded {
    fonts: BTreeMap<String, FontId>,
    /// The form or image, and its width and height in points.
    pictures: BTreeMap<String, (ObjectId, f64, f64)>,
    states: BTreeMap<u64, ObjectId>,
}

fn read(path: &str) -> Result<Vec<u8>, Failure> {
    std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}").into())
}

fn is_svg(path: &str) -> bool {
    let extension = std::path::Path::new(path).extension();
    extension.is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

impl Loaded {
    fn font(&mut self, editor: &mut DocumentEditor<'_, '_>, path: &str) -> Result<FontId, Failure> {
        if let Some(font) = self.fonts.get(path) {
            return Ok(*font);
        }
        let font = editor.builder().add_font(read(path)?)?;
        self.fonts.insert(path.to_owned(), font);
        Ok(font)
    }

    fn picture(&mut self, editor: &mut DocumentEditor<'_, '_>, path: &str) -> Result<(ObjectId, f64, f64), Failure> {
        if let Some(picture) = self.pictures.get(path) {
            return Ok(*picture);
        }
        let data = read(path)?;
        let picture = if is_svg(path) {
            let image = SvgImage::parse(&data)?;
            if image.has_text() {
                return Err(format!("{path} has text; give it as a text or convert the text to paths").into());
            }
            let (width, height) = image.size();
            (editor.builder().add_svg(&image)?, width, height)
        } else {
            let image = ImageSource::from_bytes(&data)?;
            // As browsers show it: 96 pixels for each inch.
            let (width, height) = image.size();
            (editor.builder().add_image(&image)?, f64::from(width) * 0.75, f64::from(height) * 0.75)
        };
        self.pictures.insert(path.to_owned(), picture);
        Ok(picture)
    }

    fn opacity(&mut self, editor: &mut DocumentEditor<'_, '_>, opacity: f64) -> Result<ObjectId, Failure> {
        let key = opacity.to_bits();
        if let Some(state) = self.states.get(&key) {
            return Ok(*state);
        }
        let state = ExtGState { fill_alpha: Some(opacity), stroke_alpha: Some(opacity), ..ExtGState::default() };
        let state = editor.builder().add_ext_gstate(&state)?;
        self.states.insert(key, state);
        Ok(state)
    }
}

/// Draws an item into a form as large as the page.
fn form(
    editor: &mut DocumentEditor<'_, '_>,
    loaded: &mut Loaded,
    item: &Item,
    text: Option<&str>,
    (width, height): (f64, f64),
) -> Result<ObjectId, Failure> {
    let mut form = FormBuilder::new(Rect::from_size(width, height));
    // The size of what is drawn, and how it is drawn there.
    let (size, font) = match (text, &item.picture) {
        (Some(text), _) => {
            let font = loaded.font(editor, item.font.as_deref().unwrap_or_default())?;
            let shaped = editor.builder().shape(font, text)?;
            let length = shaped.width(item.size);
            ((length, item.size * 0.7), Some((font, shaped)))
        }
        (None, Some(path)) => {
            let (_, natural_width, natural_height) = loaded.picture(editor, path)?;
            let room = ((width - 2.0 * item.margin).max(1.0), (height - 2.0 * item.margin).max(1.0));
            let scale = match item.width {
                Some(wanted) => wanted / natural_width,
                None => (room.0 / natural_width).min(room.1 / natural_height).min(1.0),
            };
            ((natural_width * scale, natural_height * scale), None)
        }
        (None, None) => return Err("nothing to draw".into()),
    };
    let angle = item.angle.unwrap_or_else(|| {
        // Along the diagonal for watermarks in the middle, else upright.
        if item.place == (Place { x: 0.5, y: 0.5 }) && text.is_some() { height.atan2(width).to_degrees() } else { 0.0 }
    });
    let anchor = (
        item.margin + (width - 2.0 * item.margin) * item.place.x,
        item.margin + (height - 2.0 * item.margin) * item.place.y,
    );
    let content = form.content();
    content.save();
    content.transform(Matrix::rotate(angle.to_radians()).then(&Matrix::translate(anchor.0, anchor.1)));
    let corner = (-size.0 * item.place.x, -size.1 * item.place.y);
    if item.opacity < 1.0 {
        let state = loaded.opacity(editor, item.opacity)?;
        let name = form.resources().add(ResourceKind::ExtGState, state);
        form.content().graphics_state(&name);
    }
    let [r, g, b] = item.color;
    form.content().fill_rgb(r, g, b);
    match font {
        Some((font, shaped)) => {
            form.draw_shaped_text(editor.builder(), font, item.size, corner.0, corner.1, &shaped)?;
        }
        None => {
            let path = item.picture.as_deref().unwrap_or_default();
            let (mut picture, _, _) = loaded.picture(editor, path)?;
            if item.opacity < 1.0 && is_svg(path) {
                // The opacity is for all shapes together, which can overlap
                // and have their own (11.6.6).
                let mut group = FormBuilder::new(Rect::from_size(1.0, 1.0));
                group.set_group(TransparencyGroup::default()).draw_image(picture, 0.0, 0.0, 1.0, 1.0);
                picture = editor.builder().add_form(group)?;
            }
            form.draw_image(picture, corner.0, corner.1, size.0, size.1);
        }
    }
    form.content().restore();
    Ok(editor.builder().add_form(form)?)
}

/// Stamps a file. `args` is what follows the command.
pub(crate) fn run(args: &[String]) -> Result<ExitCode, Failure> {
    let (path, once, items) = items(args)?;
    let output = once.get("--output").ok_or("name the new file with --output")?;
    if items.is_empty() {
        return Err("give what to stamp with --text or --picture".into());
    }
    let password = once.get("--password").cloned().or_else(|| std::env::var("TELCHAR_PASSWORD").ok());
    let access = Access::new(password.unwrap_or_default(), once.get("--key").map(String::as_str))?;
    let bytes = read(&path)?;
    let doc = access.open(&bytes)?;
    let count = doc.pages()?.len();
    let labels = doc.page_labels()?;
    let mut editor = doc.edit()?;
    let mut loaded = Loaded::default();
    for item in &items {
        let pages = match &item.pages {
            None => (0..count).collect(),
            Some(list) => {
                page_list(list, count).ok_or_else(|| format!("--pages {list}: the file has {count} pages"))?
            }
        };
        let mut options = StampOptions::new().artifact(Some(item.artifact()));
        if item.below {
            options = options.below();
        }
        // Forms that are the same on pages of the same size.
        let mut same: BTreeMap<(u64, u64), ObjectId> = BTreeMap::new();
        // A page that is there twice, as in 1-5,3, gets one stamp.
        let mut seen = BTreeSet::new();
        let pages: Vec<usize> = pages.iter().copied().filter(|page| seen.insert(*page)).collect();
        if item.start.checked_add(pages.len() as u64).is_none() {
            return Err("--start is too large".into());
        }
        for (counted, &page) in pages.iter().enumerate() {
            let size = editor.page_size(page)?;
            let id = match &item.text {
                Some(text) if text.contains('{') => {
                    let shown = text_on(item, text, page, count, labels.as_deref(), counted as u64);
                    form(&mut editor, &mut loaded, item, Some(&shown), size)?
                }
                text => match same.get(&(size.0.to_bits(), size.1.to_bits())) {
                    Some(id) => *id,
                    None => {
                        let id = form(&mut editor, &mut loaded, item, text.as_deref(), size)?;
                        same.insert((size.0.to_bits(), size.1.to_bits()), id);
                        id
                    }
                },
            };
            editor.stamp_page(page, id, &options)?;
        }
    }
    let stamped = editor.finish()?;
    if let Some(level) = doc.pdfa_level() {
        let checked = telchar::document::Document::open_with_password(&stamped, &access.password)
            .map(|doc| doc.check_pdfa(level).len())
            .unwrap_or_default();
        if checked > 0 {
            eprintln!("warning: the new file breaks {checked} rules of {level}; see `telchar pdfa`");
        }
    }
    Ok(write_new(output, &stamped)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert_eq!(place("top-left"), Some(Place { x: 0.0, y: 1.0 }));
        assert_eq!(place("bottom"), Some(Place { x: 0.5, y: 0.0 }));
        assert_eq!(place("right"), Some(Place { x: 1.0, y: 0.5 }));
        assert_eq!(place("center"), Some(Place { x: 0.5, y: 0.5 }));
        assert_eq!(place("left-top"), None);
        assert_eq!(place("middle"), None);
    }

    #[test]
    fn texts() {
        let item = Item { start: 41, digits: 6, ..Item::new() };
        let labels = ["i".to_owned(), "ii".to_owned(), "1".to_owned()];
        let shown = text_on(&item, "{label} ({page}/{pages}) ABC{number}", 1, 3, Some(&labels), 1);
        assert_eq!(shown, "ii (2/3) ABC000042");
        assert_eq!(text_on(&item, "{label}", 1, 3, None, 0), "2");
        // Only the text of the command line has placeholders.
        let labels = ["{number}{".to_owned()];
        assert_eq!(text_on(&item, "{{label}} {x}{", 0, 1, Some(&labels), 0), "{{number}{} {x}{");
    }

    #[test]
    fn colors() {
        assert_eq!(color("#ff0080").unwrap(), [1.0, 0.0, 128.0 / 255.0]);
        assert!(color("red").is_err());
    }
}
