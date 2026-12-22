//! The text of existing pages with its positions (ISO 32000-2 9.10, 14.8.2.5
//! and 14.9.4; ADR 0039).

use crate::annotation::{Point, Quad};
use crate::annotation_reader::annotation_list;
use crate::content::{Operation, parse_damaged_content};
use crate::drawing::DrawnFont;
use crate::geometry::{Matrix, Rect};
use crate::glyph_font::{Glyph, GlyphFont};
use crate::optional::Layers;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use telchar_fonts::is_combining_mark;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, Stream, decode_text_string,
};

/// The nesting of form XObjects that is followed.
const MAX_FORMS: usize = 32;
/// The operations of a page that are interpreted.
const MAX_OPERATIONS: usize = 5_000_000;
/// How deep `q` can be nested.
const MAX_STATES: usize = 10_000;
/// The glyphs of a page that are returned.
const MAX_GLYPHS: usize = 2_000_000;
/// The bytes of content streams and replacement texts that are read for a
/// page. Both can be used many times.
const MAX_BYTES: usize = 1_000_000_000;
/// The bytes of the replacement texts that are returned.
const MAX_REPLACEMENTS: usize = 100_000_000;
/// A gap of this part of the font size separates words.
const WORD_GAP: f64 = 0.15;
/// What glyphs stand for whose text belongs to another glyph (WORD JOINER).
const NOTHING: &str = "\u{2060}";

/// A glyph that a page shows. All positions are in the user space of the page
/// before its rotation, like those of annotations.
#[derive(Debug, Clone, PartialEq)]
pub struct TextGlyph {
    /// The characters: usually one, several for a ligature. `None` if the file
    /// does not say which ones they are (9.10.2).
    pub text: Option<String>,
    /// The area from the beginning of the glyph to the next one, and from the
    /// descent to the ascent of the font.
    pub quad: Quad,
    /// Where the glyph starts on the baseline.
    pub from: Point,
    /// Where it ends, without additional spacing.
    pub to: Point,
    /// The height of the font on the page.
    pub size: f64,
    /// The index of the font in [`PageText::fonts`].
    pub font: usize,
    /// Whether it is painted. The text that belongs to scanned pages is not
    /// (9.3.6).
    pub is_painted: bool,
    /// Whether it is an artifact, such as a page number (14.8.2.2).
    pub is_artifact: bool,
    /// The content item of the structure to which it belongs: the marked-
    /// content identifier, and the form XObject with the content unless it is
    /// that of the page (14.7.5).
    pub item: Option<(i64, Option<ObjectId>)>,
    /// The direction of the text.
    along: Point,
    is_reversed: bool,
}

/// The text of a page.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageText {
    /// The glyphs in the order of the content.
    pub glyphs: Vec<TextGlyph>,
    /// The names of the fonts, without subset tags.
    pub fonts: Vec<String>,
    /// The texts that stand for a range of glyphs (`ActualText`, 14.9.4).
    pub replacements: Vec<(Range<usize>, String)>,
    /// Why some text can be missing.
    pub faults: Vec<String>,
}

/// A line of text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    /// The words, separated by single spaces.
    pub text: String,
    /// The words of the line.
    pub words: Vec<TextWord>,
}

/// A word: characters without white space or a gap between them.
#[derive(Debug, Clone, PartialEq)]
pub struct TextWord {
    /// The characters. U+FFFD stands for a glyph whose characters the file
    /// does not state.
    pub text: String,
    /// The area of the word. It can be used for a markup annotation.
    pub quad: Quad,
    /// The glyphs of the word.
    pub glyphs: Range<usize>,
    characters: Vec<(char, Quad)>,
    along: Point,
}

/// What [`Document::text_reader`] reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextOptions<'l> {
    /// Also the appearances of annotations, such as the values of form fields,
    /// after the content of the page.
    pub annotations: bool,
    /// The states of layers. Without them, the layers are as when the document
    /// is opened. Text in hidden layers is left out (8.11.3).
    pub layers: Option<&'l Layers>,
}

/// Reads the text of the pages of a document, and each font only once.
#[derive(Debug)]
pub struct TextReader<'d, 'a> {
    doc: &'d Document<'a>,
    annotations: bool,
    layers: Option<Layers>,
    fonts: BTreeMap<ObjectId, Result<Font>>,
}

#[derive(Debug, Clone)]
enum Font {
    Read(Rc<(String, GlyphFont)>),
    /// A font of a page that was not written.
    Drawn(Arc<DrawnFont>),
}

impl Font {
    fn name(&self) -> &str {
        match self {
            Self::Read(font) => &font.0,
            Self::Drawn(font) => font.name(),
        }
    }

    fn glyphs(&self) -> &GlyphFont {
        match self {
            Self::Read(font) => &font.1,
            Self::Drawn(font) => font.glyphs(),
        }
    }
}

#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Option<Font>,
    size: f64,
    character_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    mode: i64,
}

/// An open marked-content sequence.
#[derive(Clone, Default)]
struct Mark {
    is_artifact: bool,
    is_reversed: bool,
    item: Option<(i64, Option<ObjectId>)>,
    /// Where the replaced glyphs begin, and the text for them.
    replaced: Option<(usize, String)>,
    /// Whether this sequence or one around it has such a text.
    is_replaced: bool,
}

/// The state of the interpretation of one page.
struct Walk<'w, 'd, 'a> {
    reader: &'w mut TextReader<'d, 'a>,
    out: PageText,
    left: usize,
    bytes_left: usize,
    replacements_left: usize,
    active: Vec<ObjectId>,
    /// Surrounding sequences, also around form XObjects.
    marks: Vec<Mark>,
}

fn numbers<const N: usize>(op: &Operation) -> Option<[f64; N]> {
    let values: Option<Vec<f64>> = op.operands.iter().map(Object::as_number).collect();
    values?.try_into().ok()
}

impl<'a> Document<'a> {
    /// The text of a page with its positions, in the order of the content,
    /// which is usually the order in which it is read. Text in hidden layers
    /// is missing. [`Document::text_reader`] is faster for many pages and has
    /// options.
    ///
    /// Characters come from the `ToUnicode` CMap of a font, its encoding, or
    /// the character collection (9.10.2). Text in images and text that was
    /// drawn as graphics is not found.
    pub fn page_text(&self, page: &PageInfo) -> Result<PageText> {
        self.text_reader(&TextOptions::default())?.page(page)
    }

    /// Prepares reading the text of several pages.
    pub fn text_reader(&self, options: &TextOptions<'_>) -> Result<TextReader<'_, 'a>> {
        let layers = match options.layers {
            Some(layers) => Some(layers.clone()),
            None => self.layers()?,
        };
        Ok(TextReader { doc: self, annotations: options.annotations, layers, fonts: BTreeMap::new() })
    }
}

impl TextReader<'_, '_> {
    /// The text of a page. Damaged parts are missing, which
    /// [`PageText::faults`] reports.
    pub fn page(&mut self, page: &PageInfo) -> Result<PageText> {
        let (data, errors) = self.doc.damaged_page_content(page)?;
        let with_annotations = self.annotations;
        let mut walk = Walk {
            reader: self,
            out: PageText::default(),
            left: MAX_OPERATIONS,
            bytes_left: MAX_BYTES,
            replacements_left: MAX_REPLACEMENTS,
            active: Vec::new(),
            marks: Vec::new(),
        };
        errors.into_iter().for_each(|error| walk.fault(error.message));
        walk.content(&data, &page.resources, State::new(Matrix::IDENTITY), None)?;
        if with_annotations {
            walk.annotations(page)?;
        }
        Ok(walk.out)
    }

    fn font(&mut self, object: &Object) -> Result<Font> {
        let Some(id) = object.as_reference() else { return self.read_font(object) };
        if let Some(font) = self.doc.unwritten_font(id) {
            return Ok(Font::Drawn(Arc::clone(font)));
        }
        if let Some(font) = self.fonts.get(&id) {
            return font.clone();
        }
        let font = self.read_font(object);
        self.fonts.insert(id, font.clone());
        font
    }

    fn read_font(&self, object: &Object) -> Result<Font> {
        let Object::Dictionary(dict) = self.doc.file().resolve(object)? else {
            return Err(err("a font that is used is not a resource (7.8.3)"));
        };
        let name = self.doc.file().resolve(dict.get("BaseFont").unwrap_or(&Object::Null))?;
        let name = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default();
        let name = match name.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest.to_owned(),
            _ => name,
        };
        Ok(Font::Read(Rc::new((name, GlyphFont::read(self.doc.file(), &dict)?))))
    }
}

impl State {
    fn new(ctm: Matrix) -> Self {
        Self {
            ctm,
            font: None,
            size: 0.0,
            character_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
        }
    }
}

impl Walk<'_, '_, '_> {
    fn fault(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.out.faults.len() < 100 && !self.out.faults.contains(&message) {
            self.out.faults.push(message);
        }
    }

    /// What could be read, or `otherwise` with a fault: damaged objects do
    /// not hide the text around them.
    fn found<T>(&mut self, result: Result<T>, otherwise: T) -> T {
        result.unwrap_or_else(|error| {
            self.fault(error.message);
            otherwise
        })
    }

    /// Counts what is read against the limit of the page.
    fn spend(&mut self, bytes: usize) -> Result<()> {
        let left = self.bytes_left.checked_sub(bytes);
        self.bytes_left =
            left.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "the page has too much content together"))?;
        Ok(())
    }

    fn entry(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        self.reader.doc.file().resolve(dict.get(key).unwrap_or(&Object::Null))
    }

    /// The entry of a resource category, which is often a reference.
    fn resource(&self, resources: &Dictionary, category: &str, name: &Name) -> Result<Object> {
        let list = self.entry(resources, category)?;
        Ok(list.as_dictionary().and_then(|d| d.get_bytes(name.as_bytes())).cloned().unwrap_or(Object::Null))
    }

    fn numbers(&self, dict: &Dictionary, key: &str) -> Result<Vec<f64>> {
        let list = self.entry(dict, key)?;
        let resolve = |o: &Object| Ok(self.reader.doc.file().resolve(o)?.as_number().unwrap_or(0.0));
        list.as_array().unwrap_or_default().iter().map(resolve).collect()
    }

    /// Interprets a content stream; `form` is the XObject that it belongs to.
    fn content(&mut self, data: &[u8], resources: &Dictionary, state: State, form: Option<ObjectId>) -> Result<()> {
        self.spend(data.len())?;
        let (operations, error) = parse_damaged_content(data);
        if let Some(error) = error {
            self.fault(error.message);
        }
        self.left = self
            .left
            .checked_sub(operations.len())
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "the page has too many operations"))?;
        let visible = match &self.reader.layers {
            Some(layers) => layers.visible_operations(self.reader.doc, resources, &operations),
            None => Ok(Vec::new()),
        };
        let visible = visible.unwrap_or_else(|error| {
            self.fault(error.message);
            Vec::new()
        });
        let base = self.marks.len();
        let mut state = state;
        // With the text matrices, inside of text objects (9.4.1).
        let mut saved: Vec<(State, Option<(Matrix, Matrix)>)> = Vec::new();
        let (mut matrix, mut line) = (Matrix::IDENTITY, Matrix::IDENTITY);
        let mut in_text = false;
        for (index, op) in operations.iter().enumerate() {
            let is_visible = visible.get(index).copied().unwrap_or(true);
            match op.operator.as_slice() {
                b"q" => {
                    if saved.len() >= MAX_STATES {
                        return Err(Error::new(ErrorKind::LimitExceeded, "graphics states are nested too deeply"));
                    }
                    saved.push((state.clone(), in_text.then_some((matrix, line))));
                }
                b"Q" => {
                    if let Some((before, matrices)) = saved.pop() {
                        state = before;
                        if let Some(matrices) = matrices.filter(|_| in_text) {
                            (matrix, line) = matrices;
                        }
                    }
                }
                b"cm" => {
                    if let Some([a, b, c, d, e, f]) = numbers(op) {
                        state.ctm = Matrix { a, b, c, d, e, f }.then(&state.ctm);
                    }
                }
                b"BT" => {
                    in_text = true;
                    (matrix, line) = (Matrix::IDENTITY, Matrix::IDENTITY);
                }
                b"ET" => in_text = false,
                b"Tc" => state.character_spacing = numbers(op).map_or(0.0, |[v]| v),
                b"Tw" => state.word_spacing = numbers(op).map_or(0.0, |[v]| v),
                b"Tz" => state.scale = numbers(op).map_or(1.0, |[v]| v / 100.0),
                b"TL" => state.leading = numbers(op).map_or(0.0, |[v]| v),
                b"Ts" => state.rise = numbers(op).map_or(0.0, |[v]| v),
                b"Tr" => state.mode = numbers(op).map_or(0, |[v]| v as i64),
                b"Tf" => {
                    if let [Object::Name(name), size] = op.operands.as_slice() {
                        let font = self.resource(resources, "Font", name);
                        let font = self.found(font, Object::Null);
                        self.set_font(&mut state, &font, size.as_number().unwrap_or(0.0));
                    }
                }
                b"gs" => {
                    if let [Object::Name(name)] = op.operands.as_slice() {
                        let font = self.font_of_state(resources, name);
                        if let Some((font, size)) = self.found(font, None) {
                            self.set_font(&mut state, &font, size);
                        }
                    }
                }
                b"Td" | b"TD" => {
                    if let Some([x, y]) = numbers(op) {
                        if op.operator == b"TD" {
                            state.leading = -y;
                        }
                        line = Matrix::translate(x, y).then(&line);
                        matrix = line;
                    }
                }
                b"Tm" => {
                    if let Some([a, b, c, d, e, f]) = numbers(op) {
                        line = Matrix { a, b, c, d, e, f };
                        matrix = line;
                    }
                }
                b"T*" => {
                    line = Matrix::translate(0.0, -state.leading).then(&line);
                    matrix = line;
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    if let (b"\"", [word, character, _]) = (op.operator.as_slice(), op.operands.as_slice()) {
                        state.word_spacing = word.as_number().unwrap_or(0.0);
                        state.character_spacing = character.as_number().unwrap_or(0.0);
                    }
                    if matches!(op.operator.as_slice(), b"'" | b"\"") {
                        line = Matrix::translate(0.0, -state.leading).then(&line);
                        matrix = line;
                    }
                    let items = match op.operands.last() {
                        Some(Object::Array(items)) => items.as_slice(),
                        Some(item) => std::slice::from_ref(item),
                        None => &[],
                    };
                    if let Err(error) = self.show(&state, &mut matrix, items, is_visible) {
                        if error.kind == ErrorKind::LimitExceeded {
                            return Err(error);
                        }
                        self.fault(error.message);
                    }
                }
                b"BMC" | b"BDC" => {
                    let mark = self.mark(op, resources, form)?;
                    self.marks.push(mark);
                }
                b"EMC" if self.marks.len() > base => self.close_mark()?,
                b"Do" if is_visible => {
                    if let [Object::Name(name)] = op.operands.as_slice() {
                        let form = self.form_named(resources, name);
                        if let Some((id, stream)) = self.found(form, None) {
                            self.form(id, &stream, resources, &state)?;
                        }
                    }
                }
                _ => {}
            }
        }
        while self.marks.len() > base {
            self.close_mark()?;
        }
        Ok(())
    }

    /// The font that a graphics state parameter dictionary sets, and its size.
    fn font_of_state(&self, resources: &Dictionary, name: &Name) -> Result<Option<(Object, f64)>> {
        let file = self.reader.doc.file();
        let dict = file.resolve(&self.resource(resources, "ExtGState", name)?)?;
        let Some(dict) = dict.as_dictionary() else { return Ok(None) };
        let font = self.entry(dict, "Font")?;
        let Some([font, size]) = font.as_array() else { return Ok(None) };
        Ok(Some((font.clone(), file.resolve(size)?.as_number().unwrap_or(0.0))))
    }

    /// A form XObject; `None` for other ones.
    fn form_named(&self, resources: &Dictionary, name: &Name) -> Result<Option<(ObjectId, Stream)>> {
        let Some(id) = self.resource(resources, "XObject", name)?.as_reference() else { return Ok(None) };
        let Some(IndirectBody::Stream(stream)) = self.reader.doc.file().get(id)? else { return Ok(None) };
        let is_form = stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form");
        Ok(is_form.then_some((id, stream)))
    }

    fn set_font(&mut self, state: &mut State, font: &Object, size: f64) {
        state.size = size;
        state.font = match self.reader.font(font) {
            Ok(font) => Some(font),
            Err(error) => {
                self.fault(error.message);
                None
            }
        };
    }

    fn form(&mut self, id: ObjectId, stream: &Stream, resources: &Dictionary, state: &State) -> Result<()> {
        if self.active.contains(&id) || self.active.len() >= MAX_FORMS {
            self.fault(format!("the form XObject {id} contains itself or is nested too deeply (8.10.1)"));
            return Ok(());
        }
        let (data, error) = self.reader.doc.damaged_stream_data(stream);
        if let Some(error) = error {
            self.fault(error.message);
        }
        // Old files let forms use the resources of the page.
        let own = self.entry(&stream.dict, "Resources");
        let own = match self.found(own, Object::Null) {
            Object::Dictionary(own) => own,
            _ => resources.clone(),
        };
        let mut state = state.clone();
        let matrix = self.numbers(&stream.dict, "Matrix");
        if let &[a, b, c, d, e, f] = self.found(matrix, Vec::new()).as_slice() {
            state.ctm = Matrix { a, b, c, d, e, f }.then(&state.ctm);
        }
        self.active.push(id);
        let result = self.content(&data, &own, state, Some(id));
        self.active.pop();
        result
    }

    /// What a marked-content sequence says about its text.
    fn mark(&mut self, op: &Operation, resources: &Dictionary, form: Option<ObjectId>) -> Result<Mark> {
        let mut mark = self.around();
        let tag = op.operands.first().and_then(Object::as_name);
        mark.is_artifact |= tag.is_some_and(|t| *t == "Artifact");
        mark.is_reversed |= tag.is_some_and(|t| *t == "ReversedChars");
        let properties = match op.operands.get(1) {
            Some(Object::Name(name)) => self.resource(resources, "Properties", name),
            Some(object) => Ok(object.clone()),
            None => return Ok(mark),
        };
        let properties = properties.and_then(|object| self.reader.doc.file().resolve(&object));
        let properties = self.found(properties, Object::Null);
        let Some(properties) = properties.as_dictionary() else { return Ok(mark) };
        let id = self.entry(properties, "MCID");
        if let Some(id) = self.found(id, Object::Null).as_integer() {
            mark.item = Some((id, form));
        }
        // The text of the outermost sequence counts.
        if !mark.is_replaced {
            let text = self.entry(properties, "ActualText");
            if let Object::String(text) = self.found(text, Object::Null) {
                self.spend(text.as_bytes().len())?;
                let text = decode_text_string(text.as_bytes()).map(|decoded| Some(decoded.text));
                mark.replaced = self.found(text, None).map(|text| (self.out.glyphs.len(), text));
                mark.is_replaced = mark.replaced.is_some();
            }
        }
        Ok(mark)
    }

    /// What the surrounding sequences say about the text in them, without the
    /// text that replaces it.
    fn around(&self) -> Mark {
        self.marks.last().map_or_else(Mark::default, |m| Mark { replaced: None, item: m.item, ..*m })
    }

    fn close_mark(&mut self) -> Result<()> {
        // Text for something without glyphs has no place.
        if let Some((start, text)) = self.marks.pop().and_then(|m| m.replaced)
            && start < self.out.glyphs.len()
        {
            let left = self.replacements_left.checked_sub(text.len());
            self.replacements_left = left
                .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "the texts of the page are too long together"))?;
            self.out.replacements.push((start..self.out.glyphs.len(), text));
        }
        Ok(())
    }

    /// Shows strings, and moves the text matrix (9.4.4).
    fn show(&mut self, state: &State, matrix: &mut Matrix, items: &[Object], is_visible: bool) -> Result<()> {
        let font = state.font.as_ref().ok_or_else(|| err("text is shown without a font that can be read (9.3.1)"))?;
        let glyphs = font.glyphs();
        let mark = self.around();
        let name = font.name();
        let index = self.out.fonts.iter().position(|known| known == name).unwrap_or(self.out.fonts.len());
        let is_vertical = glyphs.is_vertical();
        let moved = |matrix: &Matrix, by: f64| {
            let (x, y) = if is_vertical { (0.0, by) } else { (by * state.scale, 0.0) };
            Matrix::translate(x, y).then(matrix)
        };
        let size = Matrix { a: state.size * state.scale, b: 0.0, c: 0.0, d: state.size, e: 0.0, f: state.rise };
        let mut faults = Vec::new();
        for item in items {
            if let Some(value) = item.as_number() {
                *matrix = moved(matrix, -value / 1000.0 * state.size);
                continue;
            }
            let Object::String(string) = item else {
                return Err(err("TJ needs strings and numbers (Table 107)"));
            };
            let start = self.out.glyphs.len();
            let mut rest = string.as_bytes();
            while !rest.is_empty() {
                let (glyph, error) = glyphs.next_or_guess(rest);
                if let Some(error) = error {
                    faults.push(error.message);
                }
                rest = rest.get(glyph.length.max(1)..).unwrap_or_default();
                let spacing = state.character_spacing + if glyph.is_space { state.word_spacing } else { 0.0 };
                let rendering = size.then(matrix).then(&state.ctm);
                *matrix = moved(matrix, glyph.advance * state.size + spacing);
                if is_visible {
                    if self.out.glyphs.len() >= MAX_GLYPHS {
                        return Err(Error::new(ErrorKind::LimitExceeded, "the page has too many glyphs"));
                    }
                    if index == self.out.fonts.len() {
                        self.out.fonts.push(name.to_owned());
                    }
                    self.out.glyphs.push(placed(glyph, &rendering, is_vertical, index, state.mode, &mark));
                }
            }
            if mark.is_reversed {
                // The string shows the last character first (14.8.2.5.3).
                self.out.glyphs[start..].reverse();
            }
        }
        faults.into_iter().for_each(|fault| self.fault(fault));
        Ok(())
    }

    /// The appearances of annotations that can be seen.
    fn annotations(&mut self, page: &PageInfo) -> Result<()> {
        let list = annotation_list(self.reader.doc.file(), page);
        for annotation in self.found(list, Vec::new()) {
            if let Err(error) = self.annotation(page, &annotation) {
                if error.kind == ErrorKind::LimitExceeded {
                    return Err(error);
                }
                self.fault(error.message);
            }
        }
        Ok(())
    }

    fn annotation(&mut self, page: &PageInfo, annotation: &Object) -> Result<()> {
        const HIDDEN: i64 = 1 << 1;
        const NO_VIEW: i64 = 1 << 5;
        let Object::Dictionary(dict) = self.reader.doc.file().resolve(annotation)? else { return Ok(()) };
        let flags = self.entry(&dict, "F")?.as_integer().unwrap_or(0);
        if flags & (HIDDEN | NO_VIEW) != 0 || dict.get_name("Subtype").is_some_and(|s| *s == "Popup") {
            return Ok(());
        }
        if let (Some(layers), Some(content)) = (&self.reader.layers, dict.get("OC"))
            && !layers.is_visible(self.reader.doc, content)?
        {
            return Ok(());
        }
        let Object::Dictionary(appearances) = self.entry(&dict, "AP")? else { return Ok(()) };
        let mut normal = appearances.get("N").cloned().unwrap_or(Object::Null);
        if let Object::Dictionary(states) = self.reader.doc.file().resolve(&normal)? {
            let state = self.entry(&dict, "AS")?;
            normal = state.as_name().and_then(|s| states.get_bytes(s.as_bytes())).cloned().unwrap_or(Object::Null);
        }
        let Some(id) = normal.as_reference() else { return Ok(()) };
        let Some(IndirectBody::Stream(form)) = self.reader.doc.file().get(id)? else { return Ok(()) };
        if let (Some(layers), Some(content)) = (&self.reader.layers, form.dict.get("OC"))
            && !layers.is_visible(self.reader.doc, content)?
        {
            return Ok(());
        }
        let (&[a, b, c, d], &[e, f, g, h]) =
            (self.numbers(&dict, "Rect")?.as_slice(), self.numbers(&form.dict, "BBox")?.as_slice())
        else {
            return Err(err("an annotation with an appearance shall have a Rect and a BBox (12.5.5)"));
        };
        let rect = Rect::new(a, b, c, d);
        let matrix = match self.numbers(&form.dict, "Matrix")?.as_slice() {
            &[a, b, c, d, e, f] => Matrix { a, b, c, d, e, f },
            _ => Matrix::IDENTITY,
        };
        // The box, transformed by the matrix of the form, gets the place and
        // the size of the annotation.
        let corners = [(e, f), (g, f), (g, h), (e, h)].map(|(x, y)| matrix.apply(x, y));
        let Some(around) = crate::redact_path::bounds(corners) else { return Ok(()) };
        let (x, y) = (rect.width() / around.width(), rect.height() / around.height());
        if !(x.is_finite() && y.is_finite()) {
            return Ok(());
        }
        let fitted = Matrix { a: x, b: 0.0, c: 0.0, d: y, e: rect.llx - around.llx * x, f: rect.lly - around.lly * y };
        self.form(id, &form, &page.resources, &State::new(fitted))
    }
}

/// A glyph on the page. `rendering` is from font size 1 to the page.
fn placed(glyph: Glyph, rendering: &Matrix, is_vertical: bool, font: usize, mode: i64, mark: &Mark) -> TextGlyph {
    let area = glyph.area;
    let corners = [(area.llx, area.lly), (area.urx, area.lly), (area.urx, area.ury), (area.llx, area.ury)];
    let origin = rendering.apply(0.0, 0.0);
    let toward = |x: f64, y: f64| {
        let (x, y) = rendering.apply(x, y);
        (x - origin.0, y - origin.1)
    };
    let (dx, dy) = if is_vertical { toward(0.0, -1.0) } else { toward(1.0, 0.0) };
    let length = dx.hypot(dy);
    let (x, y) = if length > 0.0 { (dx / length, dy / length) } else { (1.0, 0.0) };
    let end = if is_vertical { (0.0, glyph.advance) } else { (glyph.advance, 0.0) };
    let to = rendering.apply(end.0, end.1);
    let (up_x, up_y) = if is_vertical { toward(1.0, 0.0) } else { toward(0.0, 1.0) };
    let (from, to, along) = if mark.is_reversed { (to, origin, (-x, -y)) } else { (origin, to, (x, y)) };
    TextGlyph {
        text: glyph.text,
        quad: Quad(corners.map(|(x, y)| rendering.apply(x, y))),
        from,
        to,
        size: up_x.hypot(up_y),
        font,
        is_painted: !matches!(mode, 3 | 7),
        is_artifact: mark.is_artifact,
        item: mark.item,
        along,
        is_reversed: mark.is_reversed,
    }
}

/// How many glyphs before one are looked at to find whether it is a copy.
const RECENT_GLYPHS: usize = 48;

/// Whether a glyph shows the same as another one at almost the same place: no
/// further away than a tenth of its size.
fn is_copy(glyph: &TextGlyph, other: &TextGlyph) -> bool {
    let near = 0.1 * glyph.size;
    let distance = (glyph.from.0 - other.from.0).hypot(glyph.from.1 - other.from.1);
    glyph.text == other.text
        && glyph.font == other.font
        && (glyph.size - other.size).abs() <= 0.01 * glyph.size
        && distance <= near
        && glyph.is_painted == other.is_painted
}

/// Glyphs with one text.
struct Unit<'t> {
    text: &'t str,
    glyphs: Range<usize>,
    /// Whether the text stands for something else than the glyphs say.
    is_replaced: bool,
}

/// Hebrew, Arabic and related scripts, which are written from right to left.
fn is_right_to_left(c: char) -> bool {
    let c = u32::from(c);
    matches!(c, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFC | 0x1_0800..=0x1_0FFF | 0x1_E800..=0x1_EFFF)
}

/// The smallest quadrilateral with edges along `along` around others.
fn around(quads: &[Quad], along: Point) -> Quad {
    let (x, y) = along;
    let (mut low, mut high) = ((f64::INFINITY, f64::INFINITY), (f64::NEG_INFINITY, f64::NEG_INFINITY));
    for corner in quads.iter().flat_map(|q| q.0) {
        let (u, v) = (corner.0 * x + corner.1 * y, corner.1 * x - corner.0 * y);
        low = (low.0.min(u), low.1.min(v));
        high = (high.0.max(u), high.1.max(v));
    }
    let place = |u: f64, v: f64| (u * x - v * y, u * y + v * x);
    Quad([place(low.0, low.1), place(high.0, low.1), place(high.0, high.1), place(low.0, high.1)])
}

/// The glyph of the line of `end` after which the text goes on. It need not be
/// the last one: letters of some scripts change their order, and their marks
/// are above or below.
fn furthest<'a>(glyphs: &'a [TextGlyph], end: &'a TextGlyph) -> &'a TextGlyph {
    let (x, y) = end.along;
    let place = |glyph: &TextGlyph| glyph.to.0 * x + glyph.to.1 * y;
    let height = |glyph: &TextGlyph| glyph.from.1 * x - glyph.from.0 * y;
    let on_line = glyphs.iter().filter(|glyph| (height(glyph) - height(end)).abs() < end.size / 2.0);
    on_line.fold(end, |best, glyph| if place(glyph) > place(best) { glyph } else { best })
}

impl PageText {
    /// The texts of the glyphs. A glyph that is shown again at almost the same
    /// place, as programs do to imitate bold text, counts once.
    fn units(&self) -> Vec<Unit<'_>> {
        let mut units: Vec<Unit<'_>> = Vec::new();
        let mut replacements = self.replacements.iter().peekable();
        let mut at = 0;
        while let Some(glyph) = self.glyphs.get(at) {
            let next = replacements.next_if(|(range, _)| range.start <= at);
            let (text, end) = match next {
                Some((range, text)) => (text.as_str(), range.end.max(at + 1).min(self.glyphs.len())),
                None => (glyph.text.as_deref().unwrap_or("\u{FFFD}"), at + 1),
            };
            let is_copy = next.is_none() && !text.trim().is_empty() && {
                let recent = units.iter().rev().take(RECENT_GLYPHS).filter(|unit| !unit.is_replaced);
                recent.map(|unit| &self.glyphs[unit.glyphs.start]).any(|other| is_copy(glyph, other))
            };
            if !is_copy {
                units.push(Unit { text, glyphs: at..end, is_replaced: next.is_some() });
            }
            at = end;
        }
        units
    }

    /// The lines in the order of the content. A line ends where the text goes
    /// on at another height or further back, so that the columns of a table
    /// can be in one line.
    ///
    /// Text that is written from right to left is returned in the order in
    /// which it is read, also if the file shows its glyphs from left to right.
    #[must_use]
    pub fn lines(&self) -> Vec<TextLine> {
        let mut lines: Vec<TextLine> = Vec::new();
        let mut words: Vec<TextWord> = Vec::new();
        // The last glyph of the line so far.
        let mut last: Option<&TextGlyph> = None;
        let mut is_separate = true;
        for unit in self.units() {
            let glyphs = &self.glyphs[unit.glyphs.clone()];
            let Some(first) = glyphs.first() else { continue };
            let is_meant = |glyph: &&TextGlyph| glyph.text.as_deref() != Some(NOTHING);
            let Some(end) = glyphs.iter().rfind(is_meant).or(glyphs.last()) else { continue };
            let end = if unit.is_replaced && !first.is_reversed { furthest(glyphs, end) } else { end };
            // The places of marks say nothing about words and lines, if they
            // are at the letter before.
            let is_mark = is_mark(unit.text);
            let is_on_last = is_mark && last.is_none_or(|last| is_at(last, first));
            match last.filter(|_| !is_on_last).map(|last| step(last, first, unit.text)) {
                None => {}
                Some(None) => {
                    lines.extend(complete(std::mem::take(&mut words)));
                    is_separate = true;
                }
                Some(Some(gap)) => is_separate |= gap > WORD_GAP * first.size.max(1e-9),
            }
            if !is_mark {
                last = Some(end);
            } else if unit.text == NOTHING && is_on_last {
                // The text of several glyphs can belong to the first one.
                last = last.map(|last| furthest(glyphs, last));
            } else if !is_on_last {
                // The letter follows, which some programs show after the mark.
                last = None;
            }
            if unit.text == NOTHING {
                if let Some(word) = words.last_mut() {
                    word.glyphs.end = unit.glyphs.end;
                }
                continue;
            }
            let along = if first.is_reversed { (-first.along.0, -first.along.1) } else { first.along };
            let quads: Vec<Quad> = glyphs.iter().map(|g| g.quad).collect();
            let quad = if unit.is_replaced { around(&quads, along) } else { first.quad };
            let mut pieces = unit.text.split(|c: char| c.is_whitespace() || c.is_control()).peekable();
            while let Some(piece) = pieces.next() {
                if !piece.is_empty() {
                    let characters = piece.chars().map(|c| (c, quad));
                    match words.last_mut() {
                        Some(word) if !is_separate => {
                            word.characters.extend(characters);
                            word.glyphs.end = unit.glyphs.end;
                        }
                        _ => words.push(TextWord {
                            text: String::new(),
                            quad,
                            glyphs: unit.glyphs.clone(),
                            characters: characters.collect(),
                            along,
                        }),
                    }
                    is_separate = false;
                }
                is_separate |= pieces.peek().is_some();
            }
        }
        lines.extend(complete(words));
        lines
    }

    /// The text of the page, with a line feed after each line.
    #[must_use]
    pub fn text(&self) -> String {
        self.lines().into_iter().map(|line| line.text + "\n").collect()
    }

    /// The text of a content item of the structure: marked content of the
    /// page, or of a form XObject (14.7.5). Its lines are joined by spaces.
    #[must_use]
    pub fn text_of_item(&self, mcid: i64, form: Option<ObjectId>) -> String {
        let is_part = |g: &&TextGlyph| g.item == Some((mcid, form));
        // Where the glyphs of a range are among those of the item.
        let mut count = 0;
        let counted = self.glyphs.iter().map(|glyph| {
            count += usize::from(is_part(&glyph));
            count
        });
        let before: Vec<usize> = std::iter::once(0).chain(counted).collect();
        let before = |at: usize| before[at.min(self.glyphs.len())];
        let ranges = self.replacements.iter().map(|(r, text)| (before(r.start)..before(r.end), text.clone()));
        let part = PageText {
            glyphs: self.glyphs.iter().filter(is_part).cloned().collect(),
            replacements: ranges.filter(|(range, _)| !range.is_empty()).collect(),
            ..Self::default()
        };
        part.lines().into_iter().map(|line| line.text).collect::<Vec<_>>().join(" ")
    }

    /// Looks for a text and returns the areas of each place where it is, one
    /// for each line. White space in `text` also stands for the end of a line.
    #[must_use]
    pub fn find(&self, text: &str, ignore_case: bool) -> Vec<Vec<Quad>> {
        let folded = |c: char| -> Vec<char> { if ignore_case { c.to_lowercase().collect() } else { vec![c] } };
        let wanted = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let wanted: Vec<char> = wanted.chars().flat_map(folded).collect();
        /// The line of a character, its direction, and the area.
        type Place = (usize, Point, Quad);
        // All characters; spaces have no area.
        let mut all: Vec<(char, Option<Place>)> = Vec::new();
        for (number, line) in self.lines().iter().enumerate() {
            for word in &line.words {
                for (c, quad) in &word.characters {
                    all.extend(folded(*c).into_iter().map(|c| (c, Some((number, word.along, *quad)))));
                }
                all.push((' ', None));
            }
        }
        let mut found = Vec::new();
        let mut at = 0;
        while !wanted.is_empty() && at + wanted.len() <= all.len() {
            let part = &all[at..at + wanted.len()];
            if !part.iter().map(|(c, _)| c).eq(&wanted) {
                at += 1;
                continue;
            }
            let mut places: Vec<(usize, Point, Vec<Quad>)> = Vec::new();
            for (number, along, quad) in part.iter().filter_map(|(_, place)| *place) {
                match places.last_mut() {
                    Some((last, _, quads)) if *last == number => quads.push(quad),
                    _ => places.push((number, along, vec![quad])),
                }
            }
            found.push(places.iter().map(|(_, along, quads)| around(quads, *along)).collect());
            at += wanted.len();
        }
        found
    }
}

/// Whether a text consists of marks that belong to a letter.
fn is_mark(text: &str) -> bool {
    text == NOTHING || !text.is_empty() && text.chars().all(is_combining_mark)
}

/// Whether a mark is above, below or in the glyph before it.
fn is_at(last: &TextGlyph, mark: &TextGlyph) -> bool {
    let (x, y) = last.along;
    let (dx, dy) = (mark.from.0 - last.to.0, mark.from.1 - last.to.1);
    let (forward, across) = (dx * x + dy * y, dy * x - dx * y);
    let width = (last.to.0 - last.from.0).hypot(last.to.1 - last.from.1);
    x * mark.along.0 + y * mark.along.1 >= 0.97
        && across.abs() <= 1.5 * last.size
        && (-width - 0.5 * last.size..=WORD_GAP * last.size).contains(&forward)
}

/// How far a glyph is from the one before it, or `None` if it is in another
/// line.
fn step(last: &TextGlyph, next: &TextGlyph, text: &str) -> Option<f64> {
    let (x, y) = last.along;
    if x * next.along.0 + y * next.along.1 < 0.97 {
        return None;
    }
    let size = last.size.max(next.size);
    let between = |a: Point, b: Point| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        (dx * x + dy * y, dy * x - dx * y)
    };
    let (forward, across) = between(last.to, next.from);
    // Letters above or below the baseline are still in the line.
    if across.abs() > 0.5 * size {
        return None;
    }
    if forward >= -0.5 * size {
        return Some(forward);
    }
    // Text in the order in which it is read, from right to left.
    let backward = between(next.to, last.from).0;
    let is_backward = text.chars().next().is_some_and(is_right_to_left)
        || text.trim().is_empty()
        || last.text.as_ref().is_some_and(|t| t.chars().any(is_right_to_left));
    (is_backward && backward >= -0.5 * size).then_some(backward)
}

/// Completes the words of a line.
fn complete(mut words: Vec<TextWord>) -> Option<TextLine> {
    let along = words.first()?.along;
    let position = |quad: &Quad| quad.0[0].0 * along.0 + quad.0[0].1 * along.1;
    // Scripts that go from right to left often stand from left to right in
    // files. Then characters and words change their order.
    for word in &mut words {
        let is_rtl = word.characters.iter().any(|(c, _)| is_right_to_left(*c));
        let letters = word.characters.iter().filter(|(c, _)| !is_combining_mark(*c));
        let letters: Vec<f64> = letters.map(|(_, quad)| position(quad)).collect();
        if is_rtl && letters.windows(2).any(|w| w[0] < w[1] - 1e-6) {
            reverse_characters(&mut word.characters);
        }
    }
    let is_rtl = |word: &TextWord| word.characters.iter().any(|(c, _)| is_right_to_left(*c));
    let mut start = 0;
    while start < words.len() {
        let length = words[start..].iter().take_while(|w| is_rtl(w)).count();
        let run = &mut words[start..start + length];
        if run.windows(2).any(|w| position(&w[0].quad) < position(&w[1].quad)) {
            run.reverse();
        }
        start += length.max(1);
    }
    for word in &mut words {
        word.text = word.characters.iter().map(|(c, _)| c).collect();
        let quads: Vec<Quad> = word.characters.iter().map(|(_, quad)| *quad).collect();
        word.quad = around(&quads, word.along);
    }
    let text = words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ");
    Some(TextLine { text, words })
}

/// Reverses characters, but not numbers and not the characters of one glyph.
fn reverse_characters(characters: &mut Vec<(char, Quad)>) {
    let is_digit = |c: char| c.is_numeric();
    let mut groups: Vec<Vec<(char, Quad)>> = Vec::new();
    for (c, quad) in std::mem::take(characters) {
        match groups.last_mut() {
            Some(group) if group.iter().any(|(last, q)| *q == quad || (is_digit(*last) && is_digit(c))) => {
                group.push((c, quad));
            }
            _ => groups.push(vec![(c, quad)]),
        }
    }
    characters.extend(groups.into_iter().rev().flatten());
}
