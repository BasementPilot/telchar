//! Removing what a content stream shows in certain areas (ISO 32000-2
//! 12.5.6.23), and finding the text that it shows.
//!
//! The content is interpreted and written again. What is not affected keeps
//! its operators. Regions are areas of the page in default user space.

use crate::annotation::Point;
use crate::content::{ContentBuilder, Operation, parse_content};
use crate::geometry::{Matrix, Rect};
use crate::glyph_font::{Glyph, GlyphFont};
use crate::redact_image::{CleanImage, clean_image, plain_stream};
use crate::redact_path::{
    Region, Segment, Subpath, bounds, crosses, cut_fill, cut_stroke, intersection, path_bounds, rects_touch,
};
use crate::rewrite::Rewrite;
use crate::structure::err;
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfString, Result, Stream};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The operations of a page with everything that it uses.
const MAX_OPERATIONS: usize = 20_000_000;
const MAX_DEPTH: usize = 32;
/// More cells of a tiling pattern are not examined.
const MAX_TILES: f64 = 64.0;

/// Entries of property lists that repeat the content as text (14.9).
pub(crate) const TEXT_ENTRIES: [&[u8]; 4] = [b"ActualText", b"Alt", b"E", b"Phoneme"];

/// Entries of form XObjects and patterns that could contain the content a
/// second time.
const COPIES: [&[u8]; 10] = [
    b"PieceInfo",
    b"Metadata",
    b"OPI",
    b"Ref",
    b"LastModified",
    b"Filter",
    b"DecodeParms",
    b"Length",
    b"DL",
    b"Resources",
];

/// What has been removed from a page.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Removed text, in pieces that stood together.
    pub(crate) text: Vec<String>,
    /// The number of removed glyphs without a known character.
    pub(crate) unknown_glyphs: usize,
    pub(crate) images_changed: usize,
    pub(crate) images_removed: usize,
    /// Images that were removed as a whole, because they cannot be decoded.
    pub(crate) undecodable: usize,
    /// Paths, shadings and their fillings.
    pub(crate) graphics: usize,
    /// Marked-content sequences that have lost content: the form XObject
    /// (`None` for the page itself) and the MCID.
    pub(crate) marks: BTreeSet<(Option<ObjectId>, i64)>,
    /// Changed form XObjects and images, with what stands for them now.
    pub(crate) replaced: BTreeMap<ObjectId, Option<ObjectId>>,
}

/// Puts single characters together to text.
#[derive(Debug, Default)]
pub(crate) struct Fragments {
    pub(crate) lines: Vec<String>,
    current: String,
    end: Option<Point>,
}

impl Fragments {
    fn add(&mut self, text: &str, from: Point, to: Point, size: f64) {
        if let Some(end) = self.end {
            let gap = (from.0 - end.0).hypot(from.1 - end.1);
            if gap > size {
                self.flush();
            } else if gap > 0.15 * size && !self.current.ends_with(char::is_whitespace) {
                self.current.push(' ');
            }
        }
        self.current.push_str(text);
        self.end = Some(to);
    }

    pub(crate) fn flush(&mut self) {
        let text = std::mem::take(&mut self.current);
        if !text.trim().is_empty() {
            self.lines.push(text.trim().to_owned());
        }
        self.end = None;
    }
}

#[derive(Clone)]
struct TextState {
    font: Option<Rc<GlyphFont>>,
    /// Why the font cannot be used.
    failure: Option<Error>,
    size: f64,
    character_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    mode: i64,
}

/// The part of the graphics state (8.4) that matters here.
#[derive(Clone)]
pub(crate) struct State {
    ctm: Matrix,
    line_width: f64,
    projecting: bool,
    /// Lengths and phase.
    dash: (Vec<f64>, f64),
    text: TextState,
    /// What can be visible, on the page.
    clip: Option<Rect>,
    /// Patterns that are selected, but not yet in the new content: for
    /// filling and for stroking.
    pending: [Option<Operation>; 2],
}

impl State {
    pub(crate) fn new(ctm: Matrix) -> Self {
        let text = TextState {
            font: None,
            failure: None,
            size: 0.0,
            character_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
        };
        Self {
            ctm,
            line_width: 1.0,
            projecting: false,
            dash: (Vec::new(), 0.0),
            text,
            clip: None,
            pending: [None, None],
        }
    }

    fn clip_to(&mut self, area: Rect) {
        self.clip = Some(self.clip.map_or(area, |clip| intersection(&clip, &area)));
    }
}

struct TextObject {
    matrix: Matrix,
    line: Matrix,
    /// Something has been removed. From here on, the new content states
    /// positions itself.
    changed: bool,
    /// The new content has to set the text matrix before the next glyph.
    moved: bool,
    /// Whether glyphs that clip (9.3.6) were kept or removed.
    clip_kept: bool,
    clip_removed: bool,
}

impl TextObject {
    fn new() -> Self {
        let i = Matrix::IDENTITY;
        Self { matrix: i, line: i, changed: false, moved: false, clip_kept: false, clip_removed: false }
    }

    fn next_line(&mut self, x: f64, y: f64) {
        self.line = Matrix::translate(x, y).then(&self.line);
        self.matrix = self.line;
        self.moved |= self.changed;
    }
}

/// An open marked-content sequence.
struct Mark {
    /// The position of its operator in the new content.
    at: usize,
    changed: bool,
}

/// The interpretation of one content stream.
struct Run {
    /// The resource categories, also with new resources.
    resources: BTreeMap<Vec<u8>, Dictionary>,
    all_resources: Dictionary,
    /// The form XObject with this content.
    owner: Option<ObjectId>,
    /// The default coordinate system, on which patterns depend (8.7.3.1).
    base: Matrix,
    state: State,
    /// The saved states, and the matrices if it was in a text object.
    stack: Vec<(State, Option<(Matrix, Matrix)>)>,
    marks: Vec<Mark>,
    out: Vec<Operation>,
    text: TextObject,
    in_text: bool,
    path: Vec<Subpath>,
    path_ops: Vec<Operation>,
    at: Point,
    /// A clipping operator before the painting operator: whether it uses the
    /// even-odd rule.
    clip: Option<bool>,
    changed: bool,
    names: u32,
}

pub(crate) struct Cleaned {
    pub(crate) data: Vec<u8>,
    /// Only what the content uses.
    pub(crate) resources: Dictionary,
    pub(crate) changed: bool,
}

/// Removes everything within regions from content.
pub(crate) struct Cleaner<'o, 'f, 'a> {
    pub(crate) objects: &'o mut Rewrite<'f, 'a>,
    pub(crate) regions: Vec<Region>,
    pub(crate) found: Found,
    removed: Fragments,
    /// Collects all text, if wanted.
    pub(crate) all_text: Option<Fragments>,
    /// Text whose characters could not be determined.
    pub(crate) unreadable: bool,
    fonts: BTreeMap<ObjectId, std::result::Result<Rc<GlyphFont>, Error>>,
    active: BTreeSet<ObjectId>,
    operations: usize,
}

fn operation(operator: &str, operands: Vec<Object>) -> Operation {
    Operation { operator: operator.as_bytes().to_vec(), operands }
}

/// Removes what is in the region from a path; `None` if there is nothing.
type Cut<'a> = dyn Fn(&[Subpath], &Region) -> Option<Vec<Subpath>> + 'a;

/// A number without the digits that only rounding has made.
fn number(v: f64) -> Object {
    crate::geometry::number((v * 1e6).round() / 1e6)
}

fn numbers(v: &[f64]) -> Vec<Object> {
    v.iter().copied().map(number).collect()
}

fn values<const N: usize>(op: &Operation) -> Result<[f64; N]> {
    let mut out = [0.0; N];
    for (value, o) in out.iter_mut().zip(&op.operands) {
        *value = o.as_number().ok_or_else(|| err(format!("{} needs numbers (Annex A)", op.operator_str())))?;
    }
    Ok(out)
}

fn corners(r: &Rect, m: &Matrix) -> [Point; 4] {
    [(r.llx, r.lly), (r.urx, r.lly), (r.urx, r.ury), (r.llx, r.ury)].map(|(x, y)| m.apply(x, y))
}

/// The rectangle around a rectangle in another coordinate system.
pub(crate) fn mapped(r: &Rect, m: &Matrix) -> Rect {
    bounds(corners(r, m)).unwrap_or(*r)
}

fn matrix_of(v: Option<Vec<f64>>) -> Result<Matrix> {
    match v.as_deref() {
        None => Ok(Matrix::IDENTITY),
        Some(&[a, b, c, d, e, f]) => Ok(Matrix { a, b, c, d, e, f }),
        Some(_) => Err(err("a matrix shall have six numbers (8.3.4)")),
    }
}

/// The factor by which a matrix enlarges areas, as a length.
fn scale_of(m: &Matrix) -> f64 {
    (m.a * m.d - m.b * m.c).abs().sqrt()
}

fn path_operations(path: &[Subpath]) -> Vec<Operation> {
    let points = |p: &[Point]| p.iter().flat_map(|p| [number(p.0), number(p.1)]).collect();
    let mut out = Vec::new();
    for subpath in path {
        out.push(operation("m", points(&[subpath.start])));
        out.extend(subpath.segments.iter().map(|s| match *s {
            Segment::Line(p) => operation("l", points(&[p])),
            Segment::Curve(a, b, c) => operation("c", points(&[a, b, c])),
        }));
        if subpath.closed {
            out.push(operation("h", Vec::new()));
        }
    }
    out
}

/// A string for text, in the shorter notation.
fn text_string(codes: Vec<u8>) -> PdfString {
    if codes.iter().all(|b| (b' '..=b'~').contains(b)) { PdfString::literal(codes) } else { PdfString::hex(codes) }
}

/// The resource that an operation uses, as category and name.
fn used_resource(op: &Operation) -> Option<(&'static str, &Name)> {
    let name = op.operands.last().and_then(Object::as_name);
    let category = match op.operator.as_slice() {
        b"Do" => "XObject",
        b"gs" => "ExtGState",
        b"sh" => "Shading",
        b"scn" | b"SCN" => "Pattern",
        b"cs" | b"CS" => "ColorSpace",
        b"BDC" | b"DP" => "Properties",
        b"Tf" => return Some(("Font", op.operands.first()?.as_name()?)),
        b"BI" => return Some(("ColorSpace", op.operands.first()?.as_dictionary()?.get_name("ColorSpace")?)),
        _ => return None,
    };
    Some((category, name?))
}

/// The resources that content uses: pairs of category and name.
pub(crate) fn used_resources(ops: &[Operation]) -> BTreeSet<(&'static str, Name)> {
    ops.iter().filter_map(used_resource).map(|(category, name)| (category, name.clone())).collect()
}

impl<'o, 'f, 'a> Cleaner<'o, 'f, 'a> {
    pub(crate) fn new(objects: &'o mut Rewrite<'f, 'a>, regions: Vec<Region>) -> Self {
        Self {
            objects,
            regions,
            found: Found::default(),
            removed: Fragments::default(),
            all_text: None,
            unreadable: false,
            fonts: BTreeMap::new(),
            active: BTreeSet::new(),
            operations: 0,
        }
    }

    /// Everything that has been removed so far.
    pub(crate) fn finish(mut self) -> Found {
        self.removed.flush();
        self.found.text = self.removed.lines;
        self.found
    }

    /// Cleans content. `owner` is its form XObject.
    pub(crate) fn content(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        state: State,
        owner: Option<ObjectId>,
    ) -> Result<Cleaned> {
        let ops = parse_content(data)?;
        self.operations += ops.len();
        if self.operations > MAX_OPERATIONS {
            return Err(Error::new(ErrorKind::LimitExceeded, "a page has too many operations"));
        }
        let mut categories = BTreeMap::new();
        for (key, value) in resources.iter() {
            if let Object::Dictionary(dict) = self.objects.resolve(value)? {
                categories.insert(key.as_bytes().to_vec(), dict);
            }
        }
        let mut run = Run {
            resources: categories,
            all_resources: resources.clone(),
            owner,
            base: state.ctm,
            state,
            stack: Vec::new(),
            marks: Vec::new(),
            out: Vec::with_capacity(ops.len()),
            text: TextObject::new(),
            in_text: false,
            path: Vec::new(),
            path_ops: Vec::new(),
            at: (0.0, 0.0),
            clip: None,
            changed: false,
            names: 0,
        };
        for op in ops {
            self.operation(&mut run, op)?;
        }
        if run.in_text {
            self.operation(&mut run, operation("ET", Vec::new()))?;
        }
        while !run.marks.is_empty() {
            self.operation(&mut run, operation("EMC", Vec::new()))?;
        }
        run.out.extend(run.stack.iter().map(|_| operation("Q", Vec::new())));
        run.finish()
    }

    /// Cleans a form XObject or tiling pattern. The result is a new object,
    /// if anything has changed.
    fn stream(
        &mut self,
        id: ObjectId,
        stream: &Stream,
        mut state: State,
        resources: &Dictionary,
    ) -> Result<Option<ObjectId>> {
        if self.active.len() >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "form XObjects are nested too deeply"));
        }
        if !self.active.insert(id) {
            return Err(err(format!("the form XObject or pattern {id} contains itself (8.10.1)")));
        }
        if let Some(&[a, b, c, d]) = self.objects.numbers(&stream.dict, "BBox")?.as_deref() {
            let area = mapped(&Rect::new(a, b, c, d), &state.ctm);
            state.clip_to(area);
        }
        state.pending = [None, None];
        // Some programs show a page of another file in place of the content
        // (8.10.4). It is not known what that page shows under a mark.
        let shows_other_page = stream.dict.contains_key("Ref")
            && self.regions.iter().any(|r| state.clip.is_none_or(|clip| rects_touch(&r.bounds(), &clip)));
        // Old files let forms use the resources of the page.
        let own = match self.objects.entry(&stream.dict, "Resources")? {
            Object::Dictionary(own) => own,
            _ => resources.clone(),
        };
        let data = self.objects.decode(stream)?;
        let cleaned = self.content(&data, &own, state, Some(id))?;
        self.active.remove(&id);
        if !cleaned.changed && !shows_other_page {
            return Ok(None);
        }
        let mut dict = stream.dict.clone();
        for key in COPIES {
            dict.remove(key);
        }
        dict.set("Resources", cleaned.resources);
        let new = self.objects.add(plain_stream(dict, &cleaned.data));
        self.found.replaced.entry(id).or_insert(Some(new));
        Ok(Some(new))
    }

    fn operation(&mut self, run: &mut Run, op: Operation) -> Result<()> {
        let text = &mut run.state.text;
        match op.operator.as_slice() {
            b"q" => {
                let matrices = run.in_text.then_some((run.text.matrix, run.text.line));
                run.stack.push((run.state.clone(), matrices));
            }
            b"Q" => {
                let Some((state, matrices)) = run.stack.pop() else { return Ok(()) };
                run.state = state;
                if run.in_text {
                    // By an erratum, the text matrices are restored as well.
                    // Not all programs do this, so that the position of the
                    // glyphs would be a matter of opinion.
                    if !self.regions.is_empty()
                        && matrices.is_some_and(|saved| saved != (run.text.matrix, run.text.line))
                    {
                        let message = "Q changes the text matrix inside of a text object (9.4.1)";
                        return Err(Error::new(ErrorKind::Unsupported("9.4.1"), message));
                    }
                    run.text.moved |= run.text.changed;
                }
            }
            b"cm" => {
                let [a, b, c, d, e, f] = values(&op)?;
                run.state.ctm = Matrix { a, b, c, d, e, f }.then(&run.state.ctm);
            }
            b"w" => [run.state.line_width] = values(&op)?,
            b"J" => run.state.projecting = op.operands.first() == Some(&Object::Integer(2)),
            b"d" => {
                if let [Object::Array(lengths), phase] = op.operands.as_slice() {
                    let lengths = lengths.iter().filter_map(Object::as_number).collect();
                    run.state.dash = (lengths, phase.as_number().unwrap_or(0.0));
                }
            }
            b"gs" => return self.graphics_state(run, op),

            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" => return run.construct(op),
            b"W" => {
                run.clip = Some(false);
                return Ok(());
            }
            b"W*" => {
                run.clip = Some(true);
                return Ok(());
            }
            b"f" | b"F" | b"f*" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" | b"n" => return self.paint(run, op),

            b"g" | b"rg" | b"k" | b"cs" | b"sc" => run.state.pending[0] = None,
            b"G" | b"RG" | b"K" | b"CS" | b"SC" => run.state.pending[1] = None,
            b"scn" | b"SCN" => {
                let side = usize::from(op.operator == b"SCN");
                run.state.pending[side] = None;
                if matches!(op.operands.last(), Some(Object::Name(_))) {
                    run.state.pending[side] = Some(op);
                    return Ok(());
                }
            }
            b"sh" => return self.shading(run, op),
            b"Do" => return self.xobject(run, op),
            b"BI" => return self.inline_image(run, op),

            b"BT" => {
                run.text = TextObject::new();
                if std::mem::replace(&mut run.in_text, true) {
                    return Ok(());
                }
            }
            b"ET" => {
                if !std::mem::replace(&mut run.in_text, false) {
                    return Ok(());
                }
                run.out.push(op);
                if run.text.clip_removed && !run.text.clip_kept {
                    // The removed glyphs would have limited what follows.
                    run.empty_clip();
                }
                return Ok(());
            }
            b"Tc" => [text.character_spacing] = values(&op)?,
            b"Tw" => [text.word_spacing] = values(&op)?,
            b"Tz" => text.scale = values::<1>(&op)?[0] / 100.0,
            b"TL" => [text.leading] = values(&op)?,
            b"Ts" => [text.rise] = values(&op)?,
            b"Tr" => text.mode = op.operands.first().and_then(Object::as_integer).unwrap_or(0),
            b"Tf" => {
                let (Some(name), Some(size)) =
                    (op.operands.first().and_then(Object::as_name), op.operands.last().and_then(Object::as_number))
                else {
                    return Err(err("Tf needs a font and a size (Table 103)"));
                };
                let font = run.resource("Font", name).cloned().unwrap_or(Object::Null);
                self.set_font(&mut run.state.text, &font, size)?;
            }
            b"Td" | b"TD" => {
                let [x, y] = values(&op)?;
                run.text.next_line(x, y);
                if op.operator == b"TD" {
                    text.leading = -y;
                }
                if run.text.changed {
                    if op.operator == b"TD" {
                        run.out.push(operation("TL", vec![number(-y)]));
                    }
                    return Ok(());
                }
            }
            b"Tm" => {
                let [a, b, c, d, e, f] = values(&op)?;
                run.text.line = Matrix { a, b, c, d, e, f };
                run.text.next_line(0.0, 0.0);
                if run.text.changed {
                    return Ok(());
                }
            }
            b"T*" => {
                run.text.next_line(0.0, -text.leading);
                if run.text.changed {
                    return Ok(());
                }
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => return self.show(run, op),

            b"BMC" | b"BDC" => run.marks.push(Mark { at: run.out.len(), changed: false }),
            b"EMC" => match run.marks.pop() {
                Some(mark) if mark.changed => self.clean_properties(run, mark.at)?,
                Some(_) => {}
                None => return Ok(()),
            },
            _ => {}
        }
        run.out.push(op);
        Ok(())
    }

    /// Removes texts that describe content that is no longer complete.
    fn clean_properties(&mut self, run: &mut Run, at: usize) -> Result<()> {
        let Some([_, properties]) = run.out.get(at).map(|op| op.operands.as_slice()) else { return Ok(()) };
        let properties = match properties {
            Object::Name(name) => run.resource("Properties", name).cloned().unwrap_or(Object::Null),
            other => other.clone(),
        };
        let is_named = matches!(run.out[at].operands[1], Object::Name(_));
        let Object::Dictionary(mut dict) = self.objects.resolve(&properties)? else { return Ok(()) };
        if let Some(mcid) = self.objects.entry(&dict, "MCID")?.as_integer() {
            self.found.marks.insert((run.owner, mcid));
        }
        let removed = TEXT_ENTRIES.iter().filter(|key| dict.remove(key).is_some()).count();
        if removed > 0 {
            run.out[at].operands[1] = if is_named {
                let new = self.objects.add(dict);
                Object::Name(run.define("Properties", new.into())?)
            } else {
                dict.into()
            };
        }
        Ok(())
    }

    fn set_font(&mut self, text: &mut TextState, font: &Object, size: f64) -> Result<()> {
        let read = |objects: &Rewrite<'_, '_>| match objects.resolve(font)? {
            Object::Dictionary(dict) => GlyphFont::read(objects.file, &dict).map(Rc::new),
            _ => Err(err("a font that is used is not a resource (7.8.3)")),
        };
        let font = match font {
            Object::Reference(id) => {
                let objects = &*self.objects;
                self.fonts.entry(*id).or_insert_with(|| read(objects)).clone()
            }
            _ => read(self.objects),
        };
        (text.font, text.failure) = match font {
            Ok(font) => (Some(font), None),
            Err(error) => (None, Some(error)),
        };
        text.size = size;
        Ok(())
    }

    /// Parameter dictionaries (8.4.5) can contain a soft mask with content.
    fn graphics_state(&mut self, run: &mut Run, mut op: Operation) -> Result<()> {
        let state = used_resource(&op).and_then(|(category, name)| run.resource(category, name)).cloned();
        let Object::Dictionary(mut dict) = self.objects.resolve(&state.unwrap_or(Object::Null))? else {
            return Err(err("gs needs a graphics state parameter dictionary (Table 56)"));
        };
        if let Some(width) = self.objects.entry(&dict, "LW")?.as_number() {
            run.state.line_width = width;
        }
        if let Some(cap) = self.objects.entry(&dict, "LC")?.as_integer() {
            run.state.projecting = cap == 2;
        }
        if let Object::Array(dash) = self.objects.entry(&dict, "D")?
            && let [lengths, phase] = dash.as_slice()
            && let Object::Array(lengths) = self.objects.resolve(lengths)?
        {
            let lengths = lengths.iter().filter_map(Object::as_number).collect();
            run.state.dash = (lengths, phase.as_number().unwrap_or(0.0));
        }
        if let Object::Array(font) = self.objects.entry(&dict, "Font")?
            && let [font, size] = font.as_slice()
        {
            let size = self.objects.resolve(size)?.as_number().unwrap_or(0.0);
            self.set_font(&mut run.state.text, font, size)?;
        }
        let mut mask = self.objects.dictionary(&dict, "SMask")?;
        if let Some((id, group)) = mask.get("G").map(|o| self.objects.stream(o)).transpose()?.flatten() {
            let mut state = run.state.clone();
            state.ctm = matrix_of(self.objects.numbers(&group.dict, "Matrix")?)?.then(&state.ctm);
            if let Some(new) = self.stream(id, &group, state, &run.all_resources)? {
                mask.set("G", new);
                dict.set("SMask", mask);
                let new = self.objects.add(dict);
                op.operands = vec![Object::Name(run.define("ExtGState", new.into())?)];
                run.touch();
            }
        }
        run.out.push(op);
        Ok(())
    }

    fn show(&mut self, run: &mut Run, op: Operation) -> Result<()> {
        let next_line = matches!(op.operator.as_slice(), b"'" | b"\"");
        if let (b"\"", [word, character, _]) = (op.operator.as_slice(), op.operands.as_slice()) {
            run.state.text.word_spacing = word.as_number().unwrap_or(0.0);
            run.state.text.character_spacing = character.as_number().unwrap_or(0.0);
        }
        if next_line {
            run.text.next_line(0.0, -run.state.text.leading);
        }
        let items = match op.operands.last() {
            Some(Object::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
            None => Vec::new(),
        };
        let pieces = match self.glyphs(run, &items) {
            Ok(pieces) => pieces,
            // Without regions, the text is only read.
            Err(_) if self.regions.is_empty() => {
                self.unreadable = true;
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        self.flush_colors(run, [true, true]);
        let clips = run.state.text.mode >= 4;
        let is_hit = |p: &Piece| matches!(p, Piece::Glyph { hit: true, .. });
        for piece in &pieces {
            if let Piece::Glyph { glyph, hit, from, to, size, .. } = piece {
                let text = glyph.text.as_deref();
                if *hit {
                    self.found.unknown_glyphs += usize::from(text.is_none());
                    self.removed.add(text.unwrap_or("\u{FFFD}"), *from, *to, *size);
                    run.text.clip_removed |= clips;
                } else {
                    self.removed.flush();
                    run.text.clip_kept |= clips && text.is_none_or(|t| !t.trim().is_empty());
                }
                if let Some(all) = &mut self.all_text {
                    all.add(text.unwrap_or("\u{FFFD}"), *from, *to, *size);
                    self.unreadable |= text.is_none();
                }
            }
        }
        if !run.text.changed && !pieces.iter().any(is_hit) {
            run.out.push(op);
            return Ok(());
        }
        if pieces.iter().any(is_hit) {
            run.touch();
        }
        if next_line {
            if op.operator == b"\"" {
                run.out.push(operation("Tw", op.operands[..1].to_vec()));
                run.out.push(operation("Tc", op.operands[1..2].to_vec()));
            }
            run.text.moved = true;
        }
        run.text.changed = true;
        let mut kept: Vec<Object> = Vec::new();
        let mut string: Vec<u8> = Vec::new();
        let finish = |kept: &mut Vec<Object>, string: &mut Vec<u8>, out: &mut Vec<Operation>, at_gap: bool| {
            if !string.is_empty() {
                kept.push(text_string(std::mem::take(string)).into());
            }
            if at_gap {
                while matches!(kept.last(), Some(o) if o.as_number().is_some()) {
                    kept.pop();
                }
            }
            match std::mem::take(kept) {
                items if items.is_empty() => {}
                items => out.push(operation("TJ", vec![Object::Array(items)])),
            }
        };
        for piece in pieces {
            match piece {
                Piece::Glyph { hit: true, .. } => {
                    finish(&mut kept, &mut string, &mut run.out, true);
                    run.text.moved = true;
                }
                Piece::Glyph { code, matrix, .. } => {
                    if std::mem::replace(&mut run.text.moved, false) {
                        run.out.push(operation("Tm", numbers(&matrix.to_array())));
                    }
                    string.extend(code);
                }
                Piece::Adjustment(_) if run.text.moved => {}
                Piece::Adjustment(value) => {
                    if !string.is_empty() {
                        kept.push(text_string(std::mem::take(&mut string)).into());
                    }
                    kept.push(number(value));
                }
            }
        }
        finish(&mut kept, &mut string, &mut run.out, false);
        Ok(())
    }

    /// Splits strings into glyphs and moves the text matrix (9.4.4).
    fn glyphs(&mut self, run: &mut Run, items: &[Object]) -> Result<Vec<Piece>> {
        let state = &run.state.text;
        let ctm = run.state.ctm;
        let mut out = Vec::new();
        for item in items {
            let font = state.font.as_ref();
            if let Some(value) = item.as_number() {
                let by = -value / 1000.0 * state.size;
                let is_vertical = font.is_some_and(|f| f.is_vertical());
                let (x, y) = if is_vertical { (0.0, by) } else { (by * state.scale, 0.0) };
                run.text.matrix = Matrix::translate(x, y).then(&run.text.matrix);
                out.push(Piece::Adjustment(value));
                continue;
            }
            let Object::String(string) = item else {
                return Err(err("TJ needs strings and numbers (Table 107)"));
            };
            let mut rest = string.as_bytes();
            while !rest.is_empty() {
                let Some(font) = font else {
                    let missing = || err("text is shown without a font (9.3.1)");
                    return Err(state.failure.clone().unwrap_or_else(missing));
                };
                let glyph = font.next(rest)?;
                let (code, tail) = rest.split_at(glyph.length);
                rest = tail;
                let matrix = run.text.matrix;
                let rendering =
                    Matrix { a: state.size * state.scale, b: 0.0, c: 0.0, d: state.size, e: 0.0, f: state.rise }
                        .then(&matrix)
                        .then(&ctm);
                let spacing = state.character_spacing + if glyph.is_space { state.word_spacing } else { 0.0 };
                let by = glyph.advance * state.size + spacing;
                let (x, y) = if font.is_vertical() { (0.0, by) } else { (by * state.scale, 0.0) };
                run.text.matrix = Matrix::translate(x, y).then(&matrix);
                let from = rendering.apply(0.0, 0.0);
                // Spaced letters are still one word.
                let unscaled = if state.size == 0.0 { 0.0 } else { state.character_spacing / state.size };
                let end = glyph.advance + unscaled;
                let end = if font.is_vertical() { (0.0, end) } else { (end, 0.0) };
                out.push(Piece::Glyph {
                    code: code.to_vec(),
                    hit: self.hits_glyph(&glyph, &rendering),
                    from,
                    to: rendering.apply(end.0, end.1),
                    size: scale_of(&rendering),
                    matrix,
                    glyph: Box::new(glyph),
                });
            }
        }
        Ok(out)
    }

    fn hits_glyph(&self, glyph: &Glyph, rendering: &Matrix) -> bool {
        if self.regions.is_empty() {
            return false;
        }
        // Neighbours that only touch the region stay.
        let area = &glyph.area;
        let slack = if glyph.is_exact { (0.0005, 0.0005) } else { (0.02, 0.05) };
        let (dx, dy) = ((area.width() / 4.0).min(slack.0), (area.height() / 4.0).min(slack.1));
        let area = Rect { llx: area.llx + dx, lly: area.lly + dy, urx: area.urx - dx, ury: area.ury - dy };
        let corners = corners(&area, rendering);
        match (Region::new(&corners), bounds(corners)) {
            (Some(glyph), Some(around)) => {
                self.regions.iter().any(|r| rects_touch(&r.bounds(), &around) && r.overlaps(&glyph, 0.0))
            }
            // Text without any extent is invisible. If it is near a region,
            // it is removed.
            (None, Some(around)) => self.regions.iter().any(|r| rects_touch(&r.bounds(), &around)),
            _ => true,
        }
    }

    /// Writes selected patterns before something uses them.
    fn flush_colors(&self, run: &mut Run, sides: [bool; 2]) {
        for (side, wanted) in sides.into_iter().enumerate() {
            if wanted && let Some(op) = run.state.pending[side].take() {
                run.out.push(op);
            }
        }
    }

    fn paint(&mut self, run: &mut Run, op: Operation) -> Result<()> {
        let mut path = std::mem::take(&mut run.path);
        let mut path_ops = std::mem::take(&mut run.path_ops);
        let clip = run.clip.take();
        let (fill, stroke) = match op.operator.as_slice() {
            b"f" | b"F" => (Some(false), false),
            b"f*" => (Some(true), false),
            b"B" | b"b" => (Some(false), true),
            b"B*" | b"b*" => (Some(true), true),
            b"S" | b"s" => (None, true),
            _ => (None, false),
        };
        if matches!(op.operator.as_slice(), b"s" | b"b" | b"b*")
            && let Some(last) = path.last_mut()
        {
            last.closed = true;
        }
        let ctm = run.state.ctm;
        let around = path_bounds(&path);
        let scale = scale_of(&ctm);
        let half = run.state.line_width / 2.0 * if run.state.projecting { 1.5 } else { 1.0 };
        let reach = if stroke { (half - 0.01 / scale).max(0.0) } else { 0.0 };
        let grown =
            around.map(|r| Rect { llx: r.llx - reach, lly: r.lly - reach, urx: r.urx + reach, ury: r.ury + reach });
        let near: Vec<&Region> = self
            .regions
            .iter()
            .filter(|r| grown.is_some_and(|g| rects_touch(&mapped(&g, &ctm), &r.bounds())))
            .collect();
        let inverse = ctm.inverse();
        if let (Some(_), Some(around)) = (clip, around) {
            run.state.clip_to(mapped(&around, &ctm));
        }
        let mut keep = |run: &mut Run, clean: &Self| {
            clean.flush_colors(run, [fill.is_some(), stroke]);
            run.out.append(&mut path_ops);
            run.out.extend(clip.map(|even_odd| operation(if even_odd { "W*" } else { "W" }, Vec::new())));
            run.out.push(op.clone());
        };
        if near.is_empty() {
            keep(run, self);
            return Ok(());
        }
        let Some(inverse) = inverse else {
            // Nothing of it can be visible.
            if fill.is_some() || stroke {
                run.touch();
            }
            if clip.is_some() {
                run.empty_clip();
            }
            return Ok(());
        };
        let near: Vec<Region> = near.iter().filter_map(|r| r.transformed(&inverse)).collect();
        let tolerance = 0.02 / scale;
        let cut = |start: &[Subpath], by: &Cut| {
            near.iter()
                .fold(None, |done: Option<Vec<Subpath>>, region| by(done.as_deref().unwrap_or(start), region).or(done))
        };
        let dashed = !run.state.dash.0.is_empty();
        let filled = fill.and_then(|even_odd| cut(&path, &|p, r| cut_fill(p, r, even_odd, tolerance)));
        let stroked = stroke.then(|| cut(&path, &|p, r| cut_stroke(p, r, reach, dashed, tolerance))).flatten();
        // Around a region, a clipping path tells nothing about what was there.
        let clipped = clip.and_then(|even_odd| {
            cut(&path, &|p, r| crosses(p, r, tolerance).then(|| cut_fill(p, r, even_odd, tolerance)).flatten())
        });
        if filled.is_none() && stroked.is_none() && clipped.is_none() {
            keep(run, self);
            return Ok(());
        }
        run.changed = true;
        if filled.is_some() || stroked.is_some() {
            self.found.graphics += 1;
            run.touch();
        }
        if let Some(even_odd) = fill {
            let hit = filled.is_some();
            let part = filled.unwrap_or_else(|| path.clone());
            if !part.is_empty() && self.fill_color(run, 0, around, hit)? {
                run.out.extend(path_operations(&part));
                run.out.push(operation(if even_odd { "f*" } else { "f" }, Vec::new()));
            }
        }
        if stroke {
            let hit = stroked.is_some();
            let part = stroked.unwrap_or_else(|| path.clone());
            if !part.is_empty() && self.fill_color(run, 1, grown, hit)? {
                run.stroke(&part);
            }
        }
        if let Some(even_odd) = clip {
            let part = clipped.unwrap_or(path);
            if part.is_empty() {
                run.empty_clip();
            } else {
                run.out.extend(path_operations(&part));
                run.out.push(operation(if even_odd { "W*" } else { "W" }, Vec::new()));
                run.out.push(operation("n", Vec::new()));
            }
        }
        Ok(())
    }

    /// Selects a pattern for a path with the extent `area`. If the path lay
    /// in a region, the pattern may have to change. Returns whether the path
    /// can be painted.
    fn fill_color(&mut self, run: &mut Run, side: usize, area: Option<Rect>, hit: bool) -> Result<bool> {
        let Some(op) = run.state.pending[side].clone() else { return Ok(true) };
        if hit && let (Some(area), Some((category, name))) = (area, used_resource(&op)) {
            let pattern = run.resource(category, name).cloned().unwrap_or(Object::Null);
            if let Some((id, tile)) = self.objects.stream(&pattern)? {
                let area = mapped(&area, &run.state.ctm);
                if let Some(new) = self.tile(run, id, &tile, &area)? {
                    let mut op = op;
                    op.operands.pop();
                    op.operands.push(Object::Name(run.define("Pattern", new.into())?));
                    // The next path decides again.
                    run.out.push(op);
                    return Ok(true);
                }
            } else if let Object::Dictionary(dict) = self.objects.resolve(&pattern)?
                && self.shading_type(dict.get("Shading").unwrap_or(&Object::Null))?.0 >= 4
            {
                // A mesh can contain anything, like an image.
                return Ok(false);
            }
        }
        self.flush_colors(run, [side == 0, side == 1]);
        Ok(true)
    }

    /// Cleans the cell of a tiling pattern (8.7.3), unless it is also
    /// completely visible outside of the regions.
    fn tile(&mut self, run: &Run, id: ObjectId, tile: &Stream, area: &Rect) -> Result<Option<ObjectId>> {
        let dict = &tile.dict;
        let to_page = matrix_of(self.objects.numbers(dict, "Matrix")?)?.then(&run.base);
        let step = |key| Ok::<_, Error>(self.objects.entry(dict, key)?.as_number().unwrap_or(0.0).abs());
        let (dx, dy) = (step("XStep")?, step("YStep")?);
        let cell = match self.objects.numbers(dict, "BBox")?.as_deref() {
            Some(&[a, b, c, d]) => Rect::new(a, b, c, d),
            _ => return Err(err("a tiling pattern shall have a BBox (Table 74)")),
        };
        let Some(inverse) = to_page.inverse() else { return Ok(None) };
        if dx == 0.0 || dy == 0.0 {
            return Err(err("XStep and YStep shall not be zero (Table 74)"));
        }
        let inner = mapped(area, &inverse);
        let range = |low: f64, high: f64, from: f64, to: f64, step: f64| {
            (((from - high) / step).ceil(), ((to - low) / step).floor())
        };
        let (left, right) = range(cell.llx, cell.urx, inner.llx, inner.urx, dx);
        let (bottom, top) = range(cell.lly, cell.ury, inner.lly, inner.ury, dy);
        if (right - left + 1.0).max(0.0) * (top - bottom + 1.0).max(0.0) > MAX_TILES {
            return Ok(None);
        }
        let mut regions = Vec::new();
        for i in left as i64..=right as i64 {
            for j in bottom as i64..=top as i64 {
                let (x, y) = (i as f64 * dx, j as f64 * dy);
                let place = Rect { llx: cell.llx + x, lly: cell.lly + y, urx: cell.urx + x, ury: cell.ury + y };
                let shown = Region::from_rect(&place).and_then(|r| r.transformed(&to_page));
                let Some(shown) = shown else { return Ok(None) };
                let before = regions.len();
                let back = inverse.then(&Matrix::translate(-x, -y)).then(&to_page);
                let hit = self.regions.iter().filter(|r| r.overlaps(&shown, 0.0));
                regions.extend(hit.filter_map(|r| r.transformed(&back)));
                let is_inside = place.llx >= inner.llx
                    && place.lly >= inner.lly
                    && place.urx <= inner.urx
                    && place.ury <= inner.ury;
                if regions.len() == before && is_inside {
                    return Ok(None);
                }
            }
        }
        if regions.is_empty() {
            return Ok(None);
        }
        let outside = std::mem::replace(&mut self.regions, regions);
        let new = self.stream(id, tile, State::new(to_page), &Dictionary::new());
        self.regions = outside;
        new
    }

    /// The type of a shading, and its area in its own coordinates: `BBox`,
    /// and for meshes the greatest one that the data can describe.
    fn shading_type(&self, shading: &Object) -> Result<(i64, Option<Rect>)> {
        let dict = match self.objects.stream(shading)? {
            Some((_, stream)) => stream.dict,
            None => self.objects.resolve(shading)?.as_dictionary().cloned().unwrap_or_default(),
        };
        let kind = self.objects.entry(&dict, "ShadingType")?.as_integer().unwrap_or(0);
        let mut area = match self.objects.numbers(&dict, "BBox")?.as_deref() {
            Some(&[a, b, c, d]) => Some(Rect::new(a, b, c, d)),
            _ => None,
        };
        if kind >= 4
            && let Some(&[left, right, bottom, top, ..]) = self.objects.numbers(&dict, "Decode")?.as_deref()
        {
            let all = Rect::new(left, bottom, right, top);
            area = Some(area.map_or(all, |a| intersection(&a, &all)));
        }
        Ok((kind, area))
    }

    fn shading(&mut self, run: &mut Run, op: Operation) -> Result<()> {
        let shading = used_resource(&op).and_then(|(category, name)| run.resource(category, name)).cloned();
        let (kind, area) = self.shading_type(&shading.unwrap_or(Object::Null))?;
        let area = area.map(|a| mapped(&a, &run.state.ctm));
        let hits = |r: &&Region| {
            let around = r.bounds();
            [area, run.state.clip].iter().flatten().all(|a| rects_touch(a, &around))
        };
        let hit: Vec<Region> = self.regions.iter().filter(hits).cloned().collect();
        if hit.is_empty() {
            run.out.push(op);
            return Ok(());
        }
        run.touch();
        self.found.graphics += 1;
        let Some(inverse) = run.state.ctm.inverse() else { return Ok(()) };
        if kind >= 4 {
            return Ok(());
        }
        // Everything that can be visible, without the regions.
        let around = run.state.clip.or(area).unwrap_or(Rect::new(-14400.0, -14400.0, 14400.0, 14400.0));
        let Some(around) = Region::from_rect(&around).and_then(|r| r.transformed(&inverse)) else { return Ok(()) };
        run.out.push(operation("q", Vec::new()));
        for region in hit.iter().filter_map(|r| r.transformed(&inverse)) {
            let tolerance = 0.02 / scale_of(&run.state.ctm);
            let path = [Subpath::polygon(around.points())];
            let path = cut_fill(&path, &region, false, tolerance).unwrap_or_else(|| path.to_vec());
            if path.is_empty() {
                run.empty_clip();
            } else {
                run.out.extend(path_operations(&path));
                run.out.push(operation("W", Vec::new()));
                run.out.push(operation("n", Vec::new()));
            }
        }
        run.out.push(op);
        run.out.push(operation("Q", Vec::new()));
        Ok(())
    }

    fn xobject(&mut self, run: &mut Run, mut op: Operation) -> Result<()> {
        self.flush_colors(run, [true, true]);
        let object = used_resource(&op).and_then(|(category, name)| run.resource(category, name)).cloned();
        let Some((id, stream)) = self.objects.stream(&object.unwrap_or(Object::Null))? else {
            return Err(err("Do needs an external object (Table 86)"));
        };
        let new = match stream.dict.get_name("Subtype").map(Name::as_bytes) {
            Some(b"Form") => {
                let mut state = run.state.clone();
                state.ctm = matrix_of(self.objects.numbers(&stream.dict, "Matrix")?)?.then(&state.ctm);
                match self.stream(id, &stream, state, &run.all_resources)? {
                    Some(new) => Some(new),
                    None => {
                        run.out.push(op);
                        return Ok(());
                    }
                }
            }
            Some(b"Image") => match self.image(&stream, &run.state.ctm)? {
                CleanImage::Unchanged => {
                    run.out.push(op);
                    return Ok(());
                }
                CleanImage::Removed { .. } => None,
                CleanImage::Changed(stream) => Some(self.objects.add(*stream)),
            },
            // PostScript XObjects are obsolete. What they show is unknown.
            _ if self.regions.is_empty() => Some(id),
            _ => None,
        };
        run.touch();
        self.found.replaced.entry(id).or_insert(new);
        if let Some(new) = new {
            op.operands = vec![Object::Name(run.define("XObject", new.into())?)];
            run.out.push(op);
        }
        Ok(())
    }

    fn image(&mut self, image: &Stream, matrix: &Matrix) -> Result<CleanImage> {
        let around = mapped(&Rect { llx: 0.0, lly: 0.0, urx: 1.0, ury: 1.0 }, matrix);
        let near: Vec<Region> = self.regions.iter().filter(|r| rects_touch(&r.bounds(), &around)).cloned().collect();
        if near.is_empty() {
            return Ok(CleanImage::Unchanged);
        }
        let result = clean_image(self.objects, image, matrix, &near)?;
        match &result {
            CleanImage::Unchanged => {}
            CleanImage::Changed(_) => self.found.images_changed += 1,
            CleanImage::Removed { undecodable } => {
                self.found.images_removed += 1;
                self.found.undecodable += usize::from(*undecodable);
            }
        }
        Ok(result)
    }

    fn inline_image(&mut self, run: &mut Run, op: Operation) -> Result<()> {
        self.flush_colors(run, [true, true]);
        let Some(mut image) = op.inline_image() else { return Ok(()) };
        if let Some(space) = image.dict.get_name("ColorSpace").and_then(|name| run.resource("ColorSpace", name)) {
            image.dict.set("ColorSpace", space.clone());
        }
        match self.image(&image, &run.state.ctm)? {
            CleanImage::Unchanged => run.out.push(op),
            CleanImage::Removed { .. } => run.touch(),
            CleanImage::Changed(mut stream) => {
                // It may be too large now for an inline image.
                stream.dict.set("Type", Object::name("XObject"));
                stream.dict.set("Subtype", Object::name("Image"));
                let new = self.objects.add(*stream);
                let name = run.define("XObject", new.into())?;
                run.out.push(operation("Do", vec![Object::Name(name)]));
                run.touch();
            }
        }
        Ok(())
    }
}

/// A part of the operand of a text-showing operator.
enum Piece {
    Glyph {
        code: Vec<u8>,
        glyph: Box<Glyph>,
        hit: bool,
        /// The text matrix before it.
        matrix: Matrix,
        /// Start, end and font size on the page.
        from: Point,
        to: Point,
        size: f64,
    },
    Adjustment(f64),
}

impl Run {
    fn resource(&self, category: &str, name: &Name) -> Option<&Object> {
        self.resources.get(category.as_bytes())?.get_bytes(name.as_bytes())
    }

    /// Adds a resource under a new name.
    fn define(&mut self, category: &str, object: Object) -> Result<Name> {
        let dict = self.resources.entry(category.as_bytes().to_vec()).or_default();
        loop {
            self.names += 1;
            let name = format!("Rd{}", self.names);
            if !dict.contains_key(&name) {
                let name = Name::new(name)?;
                dict.insert(name.clone(), object);
                return Ok(name);
            }
        }
    }

    /// Something visible has been removed or changed here.
    fn touch(&mut self) {
        self.changed = true;
        self.marks.iter_mut().for_each(|mark| mark.changed = true);
    }

    /// Draws lines. Those that were cut continue their dashes.
    fn stroke(&mut self, path: &[Subpath]) {
        let (lengths, phase) = self.state.dash.clone();
        let dash = |phase| operation("d", vec![Object::Array(numbers(&lengths)), number(phase)]);
        let (moved, whole): (Vec<_>, Vec<_>) =
            path.iter().cloned().partition(|s| s.offset > 0.0 && !lengths.is_empty());
        if !whole.is_empty() {
            self.out.extend(path_operations(&whole));
            self.out.push(operation("S", Vec::new()));
        }
        for subpath in &moved {
            self.out.push(dash(phase + subpath.offset));
            self.out.extend(path_operations(std::slice::from_ref(subpath)));
            self.out.push(operation("S", Vec::new()));
        }
        if !moved.is_empty() {
            self.out.push(dash(phase));
        }
    }

    fn empty_clip(&mut self) {
        self.out.push(operation("re", numbers(&[0.0; 4])));
        self.out.push(operation("W", Vec::new()));
        self.out.push(operation("n", Vec::new()));
        self.state.clip_to(Rect { llx: 0.0, lly: 0.0, urx: -1.0, ury: -1.0 });
    }

    fn construct(&mut self, op: Operation) -> Result<()> {
        let mut add = |segment: Segment, from: Point| {
            // After `h`, a new subpath begins at the same point.
            if self.path.last().is_none_or(|s| s.closed) {
                self.path.push(Subpath { start: from, segments: Vec::new(), closed: false, offset: 0.0 });
            }
            if let Some(subpath) = self.path.last_mut() {
                subpath.segments.push(segment);
            }
        };
        match op.operator.as_slice() {
            b"m" => {
                let [x, y] = values(&op)?;
                self.at = (x, y);
                self.path.push(Subpath { start: self.at, segments: Vec::new(), closed: false, offset: 0.0 });
            }
            b"re" => {
                let [x, y, w, h] = values(&op)?;
                self.at = (x, y);
                self.path.push(Subpath::polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)]));
            }
            b"h" => {
                if let Some(last) = self.path.last_mut() {
                    last.closed = true;
                    self.at = last.start;
                }
            }
            b"l" => {
                let [x, y] = values(&op)?;
                add(Segment::Line((x, y)), self.at);
                self.at = (x, y);
            }
            kind => {
                let segment = if kind == b"c" {
                    let [a, b, c, d, e, f] = values(&op)?;
                    Segment::Curve((a, b), (c, d), (e, f))
                } else {
                    let [a, b, c, d] = values(&op)?;
                    if kind == b"v" {
                        Segment::Curve(self.at, (a, b), (c, d))
                    } else {
                        Segment::Curve((a, b), (c, d), (c, d))
                    }
                };
                add(segment, self.at);
                self.at = segment.end();
            }
        }
        self.path_ops.push(op);
        Ok(())
    }

    fn finish(self) -> Result<Cleaned> {
        let used = used_resources(&self.out);
        let mut resources = Dictionary::new();
        if let Some(sets) = self.all_resources.get("ProcSet") {
            resources.set("ProcSet", sets.clone());
        }
        for (category, dict) in &self.resources {
            let mut kept = Dictionary::new();
            for (name, object) in dict.iter() {
                let is_used = used.iter().any(|(c, n)| c.as_bytes() == *category && n == name);
                // These replace the device colour spaces (8.6.5.6).
                let is_default = category == b"ColorSpace" && name.as_bytes().starts_with(b"Default");
                if is_used || is_default {
                    kept.insert(name.clone(), object.clone());
                }
            }
            if !kept.is_empty() {
                resources.insert(Name::new(category.clone())?, kept);
            }
        }
        Ok(Cleaned { data: write_operations(&self.out)?, resources, changed: self.changed })
    }
}

/// Content from operations.
pub(crate) fn write_operations(ops: &[Operation]) -> Result<Vec<u8>> {
    let mut content = ContentBuilder::new();
    for op in ops {
        if let Some(image) = op.inline_image() {
            crate::inline_image::write(&mut content, &image.dict, &image.data);
            continue;
        }
        for operand in &op.operands {
            content.object(operand);
            content.raw(b" ");
        }
        content.raw(&op.operator);
        content.raw(b"\n");
    }
    content.finish()
}
