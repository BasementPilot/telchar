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
    Region, Segment, Subpath, bounds, construct, crosses, cut_fill, cut_stroke, intersection, painted_areas,
    path_bounds, rects_touch, values,
};
use crate::rewrite::Rewrite;
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfString, Result, Stream};

/// The operations of a page with everything that it uses.
const MAX_OPERATIONS: usize = 20_000_000;
/// What counts for each content stream besides its operations. Forms can show
/// forms again and again, also those with hardly any operations; but maps show
/// their symbols several hundred thousand times.
const STREAM_COST: usize = 10;
const MAX_DEPTH: usize = 32;
/// More cells of a tiling pattern are not examined.
const MAX_TILES: f64 = 64.0;
/// Limits for finding out what is visible of cells. Beyond them, more is
/// removed than necessary.
const MAX_PIECES: usize = 1000;
const MAX_COMPARISONS: usize = 4_000_000;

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
    /// The streams of removed glyphs of Type 3 fonts.
    pub(crate) glyphs: BTreeSet<ObjectId>,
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
    /// The convex areas of the page that clipping paths leave: the first
    /// `None` if they are not known, the second one if there are none.
    open: Option<Option<Rc<Vec<Region>>>>,
    /// Patterns that are selected, but not yet in the new content: for
    /// filling and for stroking.
    pending: [Option<Operation>; 2],
    /// Whether these operations have been written.
    selected: [bool; 2],
    /// Whether the colours are still those that a form began with.
    inherited: [bool; 2],
}

impl Painted {
    fn add(&mut self, area: Option<Rect>, clip: Option<Rect>, seen: Option<&[Region]>) {
        let Some(area) = area.map(|area| clip.map_or(area, |clip| intersection(&clip, &area))) else { return };
        if area.llx > area.urx || area.lly > area.ury {
            return;
        }
        let both = self.around.into_iter().chain([area]).flat_map(|r| [(r.llx, r.lly), (r.urx, r.ury)]);
        self.around = bounds(both);
        self.areas = self.areas.take().zip(seen).map(|(areas, seen)| [&areas, seen].concat());
        self.areas = self.areas.take().filter(|areas| areas.len() <= MAX_PIECES);
    }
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
            open: Some(None),
            pending: [None, None],
            selected: [false; 2],
            inherited: [false; 2],
        }
    }

    /// The parts of areas that clipping paths leave, if they are known.
    fn visible(&self, areas: Vec<Region>) -> Option<Vec<Region>> {
        let Some(open) = self.open.as_ref()? else { return Some(areas) };
        if areas.len() * open.len() > MAX_PIECES * MAX_PIECES {
            return None;
        }
        let parts: Vec<Region> = areas.iter().flat_map(|a| open.iter().filter_map(|b| a.common(b))).collect();
        (parts.len() <= MAX_PIECES).then_some(parts)
    }

    fn open_only(&mut self, areas: Option<Vec<Region>>) {
        self.open = areas.and_then(|areas| self.visible(areas)).map(|areas| Some(Rc::new(areas)));
    }

    fn new_color(&mut self, side: usize) {
        self.pending[side] = None;
        self.inherited[side] = false;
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
    /// Strings have their characters in reverse order (14.8.2.5.3).
    reversed: bool,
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
    /// Resources that forms and Type 3 fonts without own ones use.
    lent: Used,
    /// Such fonts, by their names or those of the graphics states that select
    /// them.
    lenders: BTreeMap<(&'static str, Name), Rc<GlyphFont>>,
}

pub(crate) struct Cleaned {
    pub(crate) data: Vec<u8>,
    /// Only what the content uses.
    pub(crate) resources: Dictionary,
    used: Used,
    pub(crate) changed: bool,
}

/// What a form paints with a colour that was selected before it: the
/// rectangle around it on the page, and the exact areas, if they are known.
#[derive(Clone)]
struct Painted {
    around: Option<Rect>,
    areas: Option<Vec<Region>>,
}

/// The matrix of a cell, its regions, what is visible of it, and the new cell
/// if it has changed.
type CleanTile = (Matrix, Vec<Region>, Option<Vec<Region>>, Option<ObjectId>);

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
    /// What an unchanged form has just used of the resources around it.
    lent: Used,
    operations: usize,
    /// What became of the cells of patterns.
    /// Many paths can use the same pattern.
    tiles: BTreeMap<ObjectId, Vec<CleanTile>>,
    /// Steps that were necessary to find out where cells are visible.
    comparisons: usize,
    /// For filling and stroking, while a form is only examined.
    painted: Option<[Painted; 2]>,
    /// The streams of the glyphs of Type 3 fonts that are still shown.
    pub(crate) glyphs: BTreeSet<ObjectId>,
    /// Patterns whose text has been collected.
    searched: BTreeSet<ObjectId>,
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

/// Resources in use: pairs of category and name.
type Used = BTreeSet<(&'static str, Name)>;

/// The resources that content uses.
pub(crate) fn used_resources(ops: &[Operation]) -> Used {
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
            lent: Used::new(),
            operations: 0,
            tiles: BTreeMap::new(),
            comparisons: 0,
            painted: None,
            glyphs: BTreeSet::new(),
            searched: BTreeSet::new(),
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
        self.operations += cost(ops.len(), data.len());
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
            lent: Used::new(),
            lenders: BTreeMap::new(),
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
        let gone = self.found.glyphs.difference(&self.glyphs).copied().collect();
        run.finish(&gone)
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
            let area = Rect::new(a, b, c, d);
            let shown = Region::from_rect(&area).and_then(|area| area.transformed(&state.ctm));
            state.open_only(Some(shown.into_iter().collect()));
            state.clip_to(mapped(&area, &state.ctm));
        }
        state.pending = [None, None];
        // Some programs show a page of another file in place of the content
        // (8.10.4). It is not known what that page shows under a mark.
        let shows_other_page = stream.dict.contains_key("Ref")
            && self.regions.iter().any(|r| state.clip.is_none_or(|clip| rects_touch(&r.bounds(), &clip)));
        // Old files let forms use the resources of the page.
        let own = self.objects.entry(&stream.dict, "Resources")?.as_dictionary().cloned();
        let borrows = own.is_none();
        let own = own.unwrap_or_else(|| resources.clone());
        let data = self.objects.decode(stream)?;
        let cleaned = self.content(&data, &own, state, Some(id))?;
        self.active.remove(&id);
        if !cleaned.changed && !shows_other_page {
            if borrows {
                self.lent.extend(cleaned.used);
            }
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

            b"g" | b"rg" | b"k" | b"cs" | b"sc" => run.state.new_color(0),
            b"G" | b"RG" | b"K" | b"CS" | b"SC" => run.state.new_color(1),
            b"scn" | b"SCN" => {
                let side = usize::from(op.operator == b"SCN");
                run.state.new_color(side);
                if matches!(op.operands.last(), Some(Object::Name(_))) {
                    run.state.pending[side] = Some(op);
                    run.state.selected[side] = false;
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
                run.lend_to_font("Font", name);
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

            b"BMC" | b"BDC" => {
                let reversed = op.operands.first().and_then(Object::as_name).is_some_and(|n| *n == "ReversedChars");
                run.marks.push(Mark { at: run.out.len(), changed: false, reversed });
            }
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
            if let Some((category, name)) = used_resource(&op) {
                run.lend_to_font(category, name);
            }
        }
        let mut mask = self.objects.dictionary(&dict, "SMask")?;
        if let Some((id, group)) = mask.get("G").map(|o| self.objects.stream(o)).transpose()?.flatten() {
            // The group begins with the colours that are selected here.
            self.inherited_colors(run, id, &group)?;
            let mut state = run.state.clone();
            state.ctm = matrix_of(self.objects.numbers(&group.dict, "Matrix")?)?.then(&state.ctm);
            let new = self.stream(id, &group, state, &run.all_resources)?;
            run.lent.append(&mut self.lent);
            if let Some(new) = new {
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
        let mut pieces = pieces;
        if !self.show_colors(run, &pieces)? {
            pieces.iter_mut().for_each(|piece| {
                if let Piece::Glyph { hit, .. } = piece {
                    *hit = true;
                }
            });
        }
        let clips = run.state.text.mode >= 4;
        if clips {
            run.state.open = None;
        }
        let is_hit = |p: &Piece| matches!(p, Piece::Glyph { hit: true, .. });
        // The order of reading.
        let reversed = run.marks.iter().any(|mark| mark.reversed);
        let mut reading: Vec<&Piece> = pieces.iter().collect();
        if reversed {
            reading.split_mut(|p| matches!(p, Piece::End)).for_each(<[&Piece]>::reverse);
        }
        for piece in reading {
            if let Piece::Glyph { code, glyph, hit, from, to, size, .. } = piece {
                let procedure = run.state.text.font.as_ref().and_then(|font| font.procedure(code));
                if *hit { &mut self.found.glyphs } else { &mut self.glyphs }.extend(procedure);
                let (from, to) = if reversed { (to, from) } else { (from, to) };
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
                Piece::End => {}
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

    /// Selects the patterns for glyphs. Returns whether they can be painted.
    fn show_colors(&mut self, run: &mut Run, pieces: &[Piece]) -> Result<bool> {
        if run.state.pending.iter().all(Option::is_none) {
            return Ok(true);
        }
        let Some(inverse) = run.state.ctm.inverse() else {
            self.flush_colors(run, [true, true]);
            return Ok(true);
        };
        let hit = pieces.iter().any(|p| matches!(p, Piece::Glyph { hit: true, .. }));
        let around = pieces.iter().filter_map(|p| if let Piece::Glyph { around, .. } = p { *around } else { None });
        let around = bounds(around.flat_map(|r| [(r.llx, r.lly), (r.urx, r.ury)])).map(|r| mapped(&r, &inverse));
        let mode = run.state.text.mode;
        // The mode does not apply to Type 3 fonts, which can use both colours.
        let any = run.state.text.font.as_ref().is_some_and(|font| font.descriptions().is_some());
        let used = [any || matches!(mode, 0 | 2 | 4 | 6), any || matches!(mode, 1 | 2 | 5 | 6)];
        let mut can_paint = true;
        for (side, used) in used.into_iter().enumerate() {
            // What is not used stays pending.
            if used {
                can_paint &= self.fill_color(run, side, around, hit)?;
            }
        }
        Ok(can_paint)
    }

    /// Splits strings into glyphs and moves the text matrix (9.4.4).
    fn glyphs(&mut self, run: &mut Run, items: &[Object]) -> Result<Vec<Piece>> {
        let state = &run.state.text;
        let ctm = run.state.ctm;
        let is_drawn = state.font.as_ref().is_some_and(|font| font.descriptions().is_none());
        let is_outlined = is_drawn && matches!(state.mode, 1 | 2 | 5 | 6);
        let reach = if is_outlined { run.state.line_width / 2.0 * scale_of(&ctm) } else { 0.0 };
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
                    hit: self.hits_glyph(&glyph, &rendering, reach),
                    around: bounds(corners(&glyph.area, &rendering)),
                    from,
                    to: rendering.apply(end.0, end.1),
                    size: scale_of(&rendering),
                    matrix,
                    glyph: Box::new(glyph),
                });
            }
            out.push(Piece::End);
        }
        Ok(out)
    }

    /// `reach` is what the outlines of glyphs add to their size.
    fn hits_glyph(&self, glyph: &Glyph, rendering: &Matrix, reach: f64) -> bool {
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
                let is_hit = |r: &Region| rects_touch(&r.bounds(), &around) && r.overlaps(&glyph, 0.0);
                self.regions.iter().any(|r| if reach > 0.0 { is_hit(&r.grown(reach)) } else { is_hit(r) })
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
            // It stays pending, as it can also be used in a region later.
            if wanted
                && let Some(op) = &run.state.pending[side]
                && !std::mem::replace(&mut run.state.selected[side], true)
            {
                run.out.push(op.clone());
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
        // For cells of patterns, it matters what is visible of them.
        let visible = |even_odd| {
            let areas = painted_areas(&path, even_odd, 0.2 / scale)?;
            Some(areas.iter().filter_map(|area| area.transformed(&ctm)).collect::<Vec<_>>())
        };
        if let (Some(even_odd), Some(around)) = (clip, around) {
            if !self.regions.is_empty() || self.painted.is_some() {
                run.state.open_only(visible(even_odd));
            }
            run.state.clip_to(mapped(&around, &ctm));
        }
        let mut keep = |run: &mut Run, clean: &mut Self| {
            for (side, used) in [fill.is_some(), stroke].into_iter().enumerate() {
                if used && clean.painted.is_some() && side == 0 {
                    let seen = fill.and_then(visible).and_then(|seen| run.state.visible(seen));
                    clean.fill_seen(run, side, around.map(|r| mapped(&r, &ctm)), false, seen.as_deref())?;
                } else if used {
                    clean.fill_color(run, side, grown, false)?;
                }
            }
            run.out.append(&mut path_ops);
            run.out.extend(clip.map(|even_odd| operation(if even_odd { "W*" } else { "W" }, Vec::new())));
            run.out.push(op.clone());
            Ok(())
        };
        if near.is_empty() {
            return keep(run, self);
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
        let cut = |start: &[Subpath], reach: f64, by: &Cut| {
            // Each cut can add parts, but looks only at those near its region.
            let mut parts: Vec<(Option<Rect>, Subpath)> = start.iter().map(|s| (s.bounds(), s.clone())).collect();
            let mut changed = false;
            for region in &near {
                let around = region.grown(reach).bounds();
                let is_near = |area: &Option<Rect>| area.is_some_and(|area| rects_touch(&area, &around));
                let close: Vec<Subpath> = parts.iter().filter(|p| is_near(&p.0)).map(|p| p.1.clone()).collect();
                if let Some(rest) = by(&close, region) {
                    parts.retain(|part| !is_near(&part.0));
                    parts.extend(rest.into_iter().map(|s| (s.bounds(), s)));
                    changed = true;
                }
            }
            changed.then(|| parts.into_iter().map(|part| part.1).collect::<Vec<_>>())
        };
        let dashed = !run.state.dash.0.is_empty();
        let filled = fill.and_then(|even_odd| cut(&path, 0.0, &|p, r| cut_fill(p, r, even_odd, tolerance)));
        let stroked = stroke.then(|| cut(&path, reach, &|p, r| cut_stroke(p, r, reach, dashed, tolerance))).flatten();
        // Around a region, a clipping path tells nothing about what was there.
        let clipped = clip.and_then(|even_odd| {
            cut(&path, 0.0, &|p, r| crosses(p, r, tolerance).then(|| cut_fill(p, r, even_odd, tolerance)).flatten())
        });
        if filled.is_none() && stroked.is_none() && clipped.is_none() {
            return keep(run, self);
        }
        run.changed = true;
        if filled.is_some() || stroked.is_some() {
            self.found.graphics += 1;
            run.touch();
        }
        if let Some(even_odd) = fill {
            let hit = filled.is_some();
            let part = filled.unwrap_or_else(|| path.clone());
            let seen = if hit && run.state.pending[0].is_some() { visible(even_odd) } else { None };
            let seen = seen.and_then(|seen| run.state.visible(seen));
            if !part.is_empty() && self.fill_seen(run, 0, around.map(|r| mapped(&r, &ctm)), hit, seen.as_deref())? {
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

    /// Selects a pattern for something with the extent `area` in the
    /// coordinates of the content. If it lay in a region, the pattern may
    /// have to change. Outside of the regions, it changes if that cannot be
    /// seen there, so that nothing hidden stays. Returns whether it can be
    /// painted.
    fn fill_color(&mut self, run: &mut Run, side: usize, area: Option<Rect>, hit: bool) -> Result<bool> {
        self.fill_seen(run, side, area.map(|area| mapped(&area, &run.state.ctm)), hit, None)
    }

    /// The same with the extent on the page, and the exact areas there, if
    /// they are known.
    fn fill_seen(
        &mut self,
        run: &mut Run,
        side: usize,
        area: Option<Rect>,
        hit: bool,
        seen: Option<&[Region]>,
    ) -> Result<bool> {
        if let Some(painted) = &mut self.painted
            && run.state.inherited[side]
        {
            painted[side].add(area, run.state.clip, seen);
        }
        let Some(op) = run.state.pending[side].clone() else { return Ok(true) };
        self.search_pattern(run, &op)?;
        if !self.regions.is_empty()
            && let (Some(area), Some((category, name))) = (area, used_resource(&op))
        {
            let pattern = run.resource(category, name).cloned().unwrap_or(Object::Null);
            if let Some((id, tile)) = self.objects.stream(&pattern)? {
                // Behind a clipping path, a cell can be completely hidden
                // outside of the regions.
                let area = run.state.clip.map_or(area, |clip| intersection(&clip, &area));
                let is_empty = area.llx > area.urx || area.lly > area.ury;
                if hit && is_empty {
                    return Ok(false);
                }
                if !is_empty && let Some(new) = self.tile(run, id, &tile, &area, hit, seen)? {
                    run.changed = true;
                    let mut op = op;
                    op.operands.pop();
                    let known = run.resources.get("Pattern".as_bytes()).and_then(|patterns| {
                        let same = patterns.iter().find(|(_, pattern)| pattern.as_reference() == Some(new));
                        same.map(|(name, _)| name.clone())
                    });
                    let name = known.map_or_else(|| run.define("Pattern", new.into()), Ok)?;
                    op.operands.push(Object::Name(name));
                    // The next path decides again.
                    run.state.selected[side] = false;
                    run.out.push(op);
                    return Ok(true);
                }
            } else if hit
                && let Object::Dictionary(dict) = self.objects.resolve(&pattern)?
                && self.shading_type(dict.get("Shading").unwrap_or(&Object::Null))?.0 >= 4
            {
                // A mesh can contain anything, like an image.
                return Ok(false);
            }
        }
        self.flush_colors(run, [side == 0, side == 1]);
        Ok(true)
    }

    /// Cleans the cell of a tiling pattern (8.7.3), unless it is probably also
    /// completely visible outside of the regions. Without `hit`, nothing may
    /// change in the area. If the areas are known in which it is `seen`,
    /// everything stays that is visible outside of the regions.
    fn tile(
        &mut self,
        run: &Run,
        id: ObjectId,
        tile: &Stream,
        area: &Rect,
        hit: bool,
        seen: Option<&[Region]>,
    ) -> Result<Option<ObjectId>> {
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
        // For each cell the way to the first one, and its regions there.
        let mut places: Vec<(Matrix, Region, std::ops::Range<usize>)> = Vec::new();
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
                places.push((back, shown, before..regions.len()));
                let is_inside = place.llx >= inner.llx
                    && place.lly >= inner.lly
                    && place.urx <= inner.urx
                    && place.ury <= inner.ury;
                if seen.is_none() && regions.len() == before && is_inside {
                    return Ok(None);
                }
            }
        }
        if regions.is_empty() {
            return Ok(None);
        }
        if let Some(seen) = seen {
            regions = self.unseen(&regions, &places, seen);
            if regions.is_empty() {
                return Ok(None);
            }
        }
        if !hit {
            let area = Region::from_rect(area);
            for i in left as i64..=right as i64 {
                for j in bottom as i64..=top as i64 {
                    let moved = Matrix::translate(-(i as f64) * dx, -(j as f64) * dy);
                    let back = inverse.then(&moved).then(&to_page);
                    let seen = area.as_ref().and_then(|area| area.transformed(&back));
                    if seen.is_none_or(|seen| regions.iter().any(|r| r.overlaps(&seen, 0.0))) {
                        return Ok(None);
                    }
                }
            }
        }
        // Patterns within the cell are only visible where it is.
        let open = seen.map(|seen| {
            let shown = places.iter().flat_map(|(back, shown, _)| {
                let near = seen.iter().filter(|area| area.overlaps(shown, 0.0));
                near.filter_map(|area| area.transformed(back))
            });
            shown.take(MAX_PIECES + 1).collect::<Vec<_>>()
        });
        let open = open.filter(|open| open.len() <= MAX_PIECES);
        let known = self.tiles.entry(id).or_default().iter();
        if let Some((_, _, _, new)) = known.into_iter().find(|t| t.0 == to_page && t.1 == regions && t.2 == open) {
            return Ok(*new);
        }
        let outside = std::mem::replace(&mut self.regions, regions.clone());
        let state = State { open: Some(open.clone().map(Rc::new)), ..State::new(to_page) };
        let new = self.stream(id, tile, state, &Dictionary::new());
        self.regions = outside;
        let new = new?;
        self.tiles.entry(id).or_default().push((to_page, regions, open, new));
        Ok(new)
    }

    /// The parts of the regions in a cell that no other cell shows.
    fn unseen(
        &mut self,
        regions: &[Region],
        places: &[(Matrix, Region, std::ops::Range<usize>)],
        seen: &[Region],
    ) -> Vec<Region> {
        self.comparisons += regions.len() * regions.len();
        if self.comparisons > MAX_COMPARISONS {
            return regions.to_vec();
        }
        let mut left = Region::disjoint(regions);
        for (back, shown, own) in places {
            let own = Region::disjoint(&regions[own.clone()]);
            for area in seen.iter().filter(|area| area.overlaps(shown, 0.0)) {
                let Some(area) = area.transformed(back) else { continue };
                self.comparisons += left.len() * (1 + own.len());
                if left.len() > MAX_PIECES || self.comparisons > MAX_COMPARISONS {
                    return left;
                }
                let mut next = Vec::new();
                for piece in left {
                    match piece.common(&area) {
                        Some(both) => {
                            next.extend(own.iter().filter_map(|region| both.common(region)));
                            next.extend(piece.without(&area));
                        }
                        None => next.push(piece),
                    }
                }
                left = next;
            }
        }
        left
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

    /// Selects the pattern that a stencil mask is painted with; `hit` if its
    /// samples have changed. Returns whether that is possible.
    fn mask_color(&mut self, run: &mut Run, image: &Stream, hit: bool) -> Result<bool> {
        // Images with colours of their own use none.
        if self.objects.entry(&image.dict, "ImageMask")? != Object::Boolean(true) {
            return Ok(true);
        }
        self.fill_color(run, 0, Some(Rect { llx: 0.0, lly: 0.0, urx: 1.0, ury: 1.0 }), hit)
    }

    fn xobject(&mut self, run: &mut Run, mut op: Operation) -> Result<()> {
        let object = used_resource(&op).and_then(|(category, name)| run.resource(category, name)).cloned();
        let Some((id, stream)) = self.objects.stream(&object.unwrap_or(Object::Null))? else {
            return Err(err("Do needs an external object (Table 86)"));
        };
        let subtype = stream.dict.get_name("Subtype").map(Name::as_bytes);
        match subtype {
            Some(b"Image") => {}
            Some(b"Form") => self.inherited_colors(run, id, &stream)?,
            _ => self.flush_colors(run, [true, true]),
        }
        let new = match subtype {
            Some(b"Form") => {
                let mut state = run.state.clone();
                state.ctm = matrix_of(self.objects.numbers(&stream.dict, "Matrix")?)?.then(&state.ctm);
                let new = self.stream(id, &stream, state, &run.all_resources)?;
                run.lent.append(&mut self.lent);
                match new {
                    Some(new) => Some(new),
                    None => {
                        run.out.push(op);
                        return Ok(());
                    }
                }
            }
            Some(b"Image") => match self.image(&stream, &run.state.ctm)? {
                CleanImage::Unchanged => {
                    self.mask_color(run, &stream, false)?;
                    run.out.push(op);
                    return Ok(());
                }
                CleanImage::Changed(image) if self.mask_color(run, &image, true)? => Some(self.objects.add(*image)),
                CleanImage::Changed(_) | CleanImage::Removed { .. } => None,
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

    /// Cleans the patterns that a form begins with (8.10.1), according to
    /// what it paints with them.
    fn inherited_colors(&mut self, run: &mut Run, id: ObjectId, form: &Stream) -> Result<()> {
        if self.painted.is_some() || run.state.pending.iter().all(Option::is_none) {
            return Ok(());
        }
        if self.regions.is_empty() {
            self.flush_colors(run, [true, true]);
            return run.state.pending.clone().iter().flatten().try_for_each(|op| self.search_pattern(run, op));
        }
        let painted = self.painted_by(run, id, form)?;
        for (side, Painted { around, areas }) in painted.into_iter().enumerate() {
            let Some(around) = around else { continue };
            let hit = self.regions.iter().any(|r| rects_touch(&r.bounds(), &around));
            if !self.fill_seen(run, side, Some(around), hit, areas.as_deref())? {
                self.empty_pattern(run, side)?;
            }
        }
        Ok(())
    }

    /// Examines what a form paints with the colours selected before it.
    fn painted_by(&mut self, run: &Run, id: ObjectId, form: &Stream) -> Result<[Painted; 2]> {
        let mut state = run.state.clone();
        state.ctm = matrix_of(self.objects.numbers(&form.dict, "Matrix")?)?.then(&state.ctm);
        state.inherited = [true, true];
        let nothing = Painted { around: None, areas: Some(Vec::new()) };
        self.painted = Some([nothing.clone(), nothing.clone()]);
        // Nothing changes without regions.
        let regions = std::mem::take(&mut self.regions);
        let (found, removed) = (std::mem::take(&mut self.found), std::mem::take(&mut self.removed));
        let (lent, glyphs) = (std::mem::take(&mut self.lent), self.glyphs.clone());
        let result = self.stream(id, form, state, &run.all_resources);
        self.regions = regions;
        (self.found, self.removed, self.lent, self.glyphs) = (found, removed, lent, glyphs);
        let painted = self.painted.take();
        result?;
        Ok(painted.unwrap_or([nothing.clone(), nothing]))
    }

    /// Selects a pattern that shows nothing, for a form that cannot be painted
    /// with the one that it would inherit.
    fn empty_pattern(&mut self, run: &mut Run, side: usize) -> Result<()> {
        let cell = Dictionary::new()
            .with("Type", Object::name("Pattern"))
            .with("PatternType", 1)
            .with("PaintType", 1)
            .with("TilingType", 1)
            .with("BBox", Rect { llx: 0.0, lly: 0.0, urx: 1.0, ury: 1.0 }.to_object())
            .with("XStep", 1)
            .with("YStep", 1)
            .with("Resources", Dictionary::new());
        let cell = self.objects.add(Stream::new(cell, Vec::new()));
        let name = run.define("Pattern", cell.into())?;
        run.out.push(operation(["scn", "SCN"][side], vec![Object::Name(name)]));
        run.state.selected[side] = false;
        run.touch();
        Ok(())
    }

    /// Collects the text in the cell of a pattern, if text is wanted.
    fn search_pattern(&mut self, run: &Run, op: &Operation) -> Result<()> {
        if self.all_text.is_none() {
            return Ok(());
        }
        let pattern = used_resource(op).and_then(|(category, name)| run.resource(category, name));
        if let Some((id, tile)) = self.objects.stream(pattern.unwrap_or(&Object::Null))?
            && self.searched.insert(id)
        {
            let to_page = matrix_of(self.objects.numbers(&tile.dict, "Matrix")?)?.then(&run.base);
            self.all_text.iter_mut().for_each(Fragments::flush);
            self.stream(id, &tile, State::new(to_page), &Dictionary::new())?;
            self.all_text.iter_mut().for_each(Fragments::flush);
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
        let Some(mut image) = op.inline_image() else { return Ok(()) };
        if let Some(space) = image.dict.get_name("ColorSpace").and_then(|name| run.resource("ColorSpace", name)) {
            image.dict.set("ColorSpace", space.clone());
        }
        match self.image(&image, &run.state.ctm)? {
            CleanImage::Unchanged => {
                self.mask_color(run, &image, false)?;
                run.out.push(op);
            }
            CleanImage::Changed(mut stream) if self.mask_color(run, &stream, true)? => {
                // It may be too large now for an inline image.
                stream.dict.set("Type", Object::name("XObject"));
                stream.dict.set("Subtype", Object::name("Image"));
                let new = self.objects.add(*stream);
                let name = run.define("XObject", new.into())?;
                run.out.push(operation("Do", vec![Object::Name(name)]));
                run.touch();
            }
            CleanImage::Changed(_) | CleanImage::Removed { .. } => run.touch(),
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
        /// Its box on the page.
        around: Option<Rect>,
        /// The text matrix before it.
        matrix: Matrix,
        /// Start, end and font size on the page.
        from: Point,
        to: Point,
        size: f64,
    },
    Adjustment(f64),
    /// The end of a string.
    End,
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

    /// The glyphs of a Type 3 font without resources use those of the page
    /// (Table 110).
    fn lend_to_font(&mut self, category: &'static str, name: &Name) {
        if let Some(font) = &self.state.text.font
            && font.descriptions().is_some_and(|glyphs| glyphs.resources().is_none())
        {
            self.lenders.entry((category, name.clone())).or_insert_with(|| font.clone());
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
        construct(&op, &mut self.path, &mut self.at)?;
        self.path_ops.push(op);
        Ok(())
    }

    /// `gone` are glyphs of Type 3 fonts that are not shown any more.
    fn finish(self, gone: &BTreeSet<ObjectId>) -> Result<Cleaned> {
        let mut used = used_resources(&self.out);
        used.extend(self.lent);
        let glyphs = self.lenders.values().flat_map(|font| font.borrowing(gone));
        used.extend(glyphs.filter_map(|content| parse_content(content).ok()).flat_map(|ops| used_resources(&ops)));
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
        Ok(Cleaned { data: write_operations(&self.out)?, resources, used, changed: self.changed })
    }
}

/// What content counts of [`MAX_OPERATIONS`]. Reading it takes time, too.
fn cost(operations: usize, bytes: usize) -> usize {
    operations + bytes / 16 + STREAM_COST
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_with_many_symbols() {
        // `q 1 0 0 1 100 100 cm /X Do Q` for a small form with six operations.
        let symbols = 600_000;
        assert!(cost(4 * symbols, 30 * symbols) + symbols * cost(6, 40) < MAX_OPERATIONS);
        // A form that shows another one twice, 24 times in each other.
        assert!((1 << 24) * cost(2, 3000) > MAX_OPERATIONS);
    }
}
