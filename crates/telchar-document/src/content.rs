//! Content streams (ISO 32000-2 7.8.2): a builder for graphics operators
//! (clause 8) and a parser that validates operators against Annex A.

use crate::color::PaintSpaces;
use crate::color_glyph::ColorNames;
use crate::geometry::{Matrix, Rect};
use telchar_barcodes::Barcode;
use telchar_syntax::{
    Error, ErrorKind, Item, Name, Object, Parser, ParserOptions, Result, serialize::write_name, serialize::write_object,
};

/// The operand count of a known operator: `Some(Some(n))` for fixed arity,
/// `Some(None)` for variable arity, `None` for unknown operators (Annex A,
/// Table A.1).
#[must_use]
pub fn operator_arity(op: &[u8]) -> Option<Option<usize>> {
    Some(match op {
        b"b" | b"B" | b"b*" | b"B*" | b"BI" | b"BT" | b"BX" | b"EI" | b"EMC" | b"ET" | b"EX" | b"f" | b"F" | b"f*"
        | b"h" | b"ID" | b"n" | b"q" | b"Q" | b"s" | b"S" | b"T*" | b"W" | b"W*" => Some(0),
        b"BMC" | b"CS" | b"cs" | b"Do" | b"G" | b"g" | b"gs" | b"i" | b"j" | b"J" | b"M" | b"MP" | b"ri" | b"sh"
        | b"Tc" | b"Tj" | b"TJ" | b"TL" | b"Tr" | b"Ts" | b"Tw" | b"Tz" | b"w" | b"'" => Some(1),
        b"BDC" | b"d" | b"d0" | b"DP" | b"l" | b"m" | b"Td" | b"TD" | b"Tf" => Some(2),
        b"RG" | b"rg" | b"\"" => Some(3),
        b"K" | b"k" | b"re" | b"v" | b"y" => Some(4),
        b"c" | b"cm" | b"d1" | b"Tm" => Some(6),
        b"SC" | b"sc" | b"SCN" | b"scn" => None,
        _ => return None,
    })
}

/// One operation: operands followed by an operator (7.8.2).
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// The operator keyword.
    pub operator: Vec<u8>,
    /// The operands, in order.
    pub operands: Vec<Object>,
}

impl Operation {
    /// The operator as text.
    #[must_use]
    pub fn operator_str(&self) -> &str {
        std::str::from_utf8(&self.operator).unwrap_or("?")
    }
}

/// Parses a decoded content stream into operations.
///
/// Unknown operators are errors except inside a `BX`/`EX` compatibility
/// section, where they are skipped with their operands (Table 33). Operand
/// counts of known operators are checked against Annex A. Indirect
/// references are not permitted (7.8.2). An inline image becomes one operation
/// with the operator `BI`, see [`Operation::inline_image`].
pub fn parse_content(data: &[u8]) -> Result<Vec<Operation>> {
    let mut ops = Vec::new();
    parse_into(data, &mut ops, &mut Err)?;
    Ok(ops)
}

/// Like [`parse_content`], for programs that show damaged pages as far as
/// possible: the operations, and the first error. Operators that do not exist
/// or have another number of operands than they should are left out; after an
/// error in the syntax, the rest is missing.
#[must_use]
pub fn parse_damaged_content(data: &[u8]) -> (Vec<Operation>, Option<Error>) {
    let mut ops = Vec::new();
    let mut first = None;
    let end = parse_into(data, &mut ops, &mut |error| {
        first.get_or_insert(error);
        Ok(())
    });
    (ops, first.or(end.err()))
}

/// `fault` decides whether to go on after an operator that is not valid.
fn parse_into(data: &[u8], ops: &mut Vec<Operation>, fault: &mut dyn FnMut(Error) -> Result<()>) -> Result<()> {
    let mut parser = Parser::with_options(data, ParserOptions { max_depth: 64, allow_references: false });
    let mut operands = Vec::new();
    let mut compat_depth = 0usize;
    let mut searched = crate::inline_image::Searched::default();
    while let Some(item) = parser.parse_item()? {
        match item {
            Item::Object(o) => operands.push(o),
            Item::Keyword(kw, pos) => {
                match operator_arity(kw) {
                    None if compat_depth > 0 => {
                        operands.clear();
                        continue;
                    }
                    None => {
                        operands.clear();
                        fault(Error::at(
                            ErrorKind::InvalidContent,
                            pos,
                            format!("unknown operator '{}'", String::from_utf8_lossy(kw)),
                        ))?;
                        continue;
                    }
                    Some(Some(n)) if n != operands.len() => {
                        let found = operands.len();
                        operands.clear();
                        fault(Error::at(
                            ErrorKind::InvalidContent,
                            pos,
                            format!("operator '{}' takes {n} operands, found {found}", String::from_utf8_lossy(kw)),
                        ))?;
                        continue;
                    }
                    _ => {}
                }
                match kw {
                    b"BI" => {
                        ops.push(crate::inline_image::read(&mut parser, pos, compat_depth > 0, &mut searched)?);
                        continue;
                    }
                    b"ID" | b"EI" => {
                        let operator = String::from_utf8_lossy(kw);
                        operands.clear();
                        fault(Error::at(
                            ErrorKind::InvalidContent,
                            pos,
                            format!("{operator} without matching BI (8.9.7)"),
                        ))?;
                        continue;
                    }
                    b"BX" => compat_depth += 1,
                    b"EX" => {
                        let Some(outer) = compat_depth.checked_sub(1) else {
                            fault(Error::at(ErrorKind::InvalidContent, pos, "EX without matching BX (Table 33)"))?;
                            continue;
                        };
                        compat_depth = outer;
                    }
                    _ => {}
                }
                ops.push(Operation { operator: kw.to_vec(), operands: std::mem::take(&mut operands) });
            }
        }
    }
    if !operands.is_empty() {
        return Err(Error::at(ErrorKind::InvalidContent, data.len(), "operands left over at end of content stream"));
    }
    if compat_depth != 0 {
        return Err(Error::at(ErrorKind::InvalidContent, data.len(), "BX without matching EX (Table 33)"));
    }
    Ok(())
}

/// Checks that `q`/`Q` are balanced (8.4.2), `BT`/`ET` are paired, not nested
/// and properly nested with `q`/`Q` (9.4.1), and marked-content sequences are balanced and properly
/// nested with text objects (14.6.1).
pub fn check_nesting(ops: &[Operation]) -> Result<()> {
    let mut q = 0usize;
    let mut in_text = false;
    let mut q_outside = 0;
    let crossed = || Error::new(ErrorKind::InvalidContent, "q/Q and BT/ET shall be properly nested (9.4.1)");
    // For each open marked-content sequence: was it opened inside a text object?
    let mut marks: Vec<bool> = Vec::new();
    for op in ops {
        match op.operator.as_slice() {
            b"q" => q += 1,
            b"Q" if in_text && q == q_outside && q > 0 => return Err(crossed()),
            b"Q" => {
                q = q
                    .checked_sub(1)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidContent, "Q without matching q (8.4.2)"))?;
            }
            b"BT" if in_text => return Err(Error::new(ErrorKind::InvalidContent, "BT inside a text object (9.4.1)")),
            b"BT" => (in_text, q_outside) = (true, q),
            b"ET" if !in_text => return Err(Error::new(ErrorKind::InvalidContent, "ET without BT (9.4.1)")),
            b"ET" if marks.last() == Some(&true) => {
                return Err(Error::new(ErrorKind::InvalidContent, "ET inside a marked-content sequence (14.6.1)"));
            }
            b"ET" if q != q_outside => return Err(crossed()),
            b"ET" => in_text = false,
            b"BMC" | b"BDC" => marks.push(in_text),
            b"EMC" => match marks.pop() {
                None => return Err(Error::new(ErrorKind::InvalidContent, "EMC without BMC or BDC (14.6.1)")),
                Some(m) if m != in_text => {
                    return Err(Error::new(
                        ErrorKind::InvalidContent,
                        "marked-content sequences and text objects shall be properly nested (14.6.1)",
                    ));
                }
                Some(_) => {}
            },
            _ => {}
        }
    }
    if q != 0 {
        return Err(Error::new(ErrorKind::InvalidContent, "q and Q are not balanced (8.4.2)"));
    }
    if in_text {
        return Err(Error::new(ErrorKind::InvalidContent, "text object not closed by ET (9.4.1)"));
    }
    if !marks.is_empty() {
        return Err(Error::new(ErrorKind::InvalidContent, "marked content not closed by EMC (14.6.1)"));
    }
    Ok(())
}

/// Checks that marked-content sequences are properly nested with `q`/`Q` and
/// `BX`/`EX`, which errata to ISO 32000-2 14.6.1 require. Many older files do
/// not comply, so [`check_nesting`] does not look at this.
pub fn check_mark_nesting(ops: &[Operation]) -> Result<()> {
    let mut open: Vec<u8> = Vec::new();
    for op in ops {
        let (kind, begins) = match op.operator.as_slice() {
            b"q" => (b'q', true),
            b"Q" => (b'q', false),
            b"BX" => (b'X', true),
            b"EX" => (b'X', false),
            b"BMC" | b"BDC" => (b'M', true),
            b"EMC" => (b'M', false),
            _ => continue,
        };
        if begins {
            open.push(kind);
            continue;
        }
        // Unbalanced operators are found by `check_nesting`.
        let Some(at) = open.iter().rposition(|k| *k == kind) else { continue };
        let crossed = &open[at + 1..];
        if !crossed.is_empty() && (kind == b'M' || crossed.contains(&b'M')) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                "marked-content sequences shall be properly nested with q/Q and BX/EX (14.6.1, with errata)",
            ));
        }
        open.remove(at);
    }
    Ok(())
}

/// Line cap style (8.4.3.3, Table 53).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCap {
    /// 0: butt cap.
    Butt = 0,
    /// 1: round cap.
    Round = 1,
    /// 2: projecting square cap.
    ProjectingSquare = 2,
}

/// Line join style (8.4.3.4, Table 54).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineJoin {
    /// 0: miter join.
    Miter = 0,
    /// 1: round join.
    Round = 1,
    /// 2: bevel join.
    Bevel = 2,
}

/// Fill rule (8.5.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    /// Non-zero winding number rule.
    NonZero,
    /// Even-odd rule.
    EvenOdd,
}

/// What an open marked-content sequence stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkKind {
    /// A structure content item (it has an MCID).
    Structure,
    /// An artifact.
    Artifact,
    /// Anything else.
    Other,
}

/// An open marked-content sequence.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    pub(crate) kind: MarkKind,
    /// Whether it was opened inside a text object.
    pub(crate) in_text: bool,
    /// Number of `q` without `Q` where it was opened.
    pub(crate) depth: usize,
}

/// What is restored with the graphics state: whether there is character and word
/// spacing, the font size and the text rise.
type TextState = ([bool; 2], Option<f64>, f64);

/// Builds a content stream. Errors (invalid values, unbalanced `q`/`Q`,
/// unpainted paths) are collected and reported by [`ContentBuilder::finish`].
#[derive(Debug, Clone, Default)]
pub struct ContentBuilder {
    buf: Vec<u8>,
    error: Option<Error>,
    q_depth: usize,
    in_path: bool,
    pub(crate) in_text: bool,
    /// Number of `q` without `Q` where the text object began.
    pub(crate) text_depth: usize,
    pub(crate) marks: Vec<Mark>,
    pub(crate) spaces: PaintSpaces,
    /// Whether character and word spacing are not 0.
    pub(crate) spacing: [bool; 2],
    /// The font size, once a font was chosen, and the text rise.
    pub(crate) font_size: Option<f64>,
    pub(crate) rise: f64,
    /// Where glyphs with colours are, while such a text is shown.
    pub(crate) color_names: Option<ColorNames>,
    space_stack: Vec<(PaintSpaces, TextState)>,
    uncolored: bool,
    /// How many decimals numbers have beyond the usual ones, for content
    /// that is enlarged very much.
    pub(crate) more_decimals: usize,
}

impl ContentBuilder {
    /// An empty content stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The content of an uncoloured tiling pattern, in which colour
    /// operators are errors (8.7.3.3).
    pub(crate) fn uncolored() -> Self {
        Self { uncolored: true, ..Self::default() }
    }

    pub(crate) fn fail(&mut self, message: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(Error::new(ErrorKind::InvalidContent, message));
        }
    }

    fn number(&self, v: f64) -> String {
        let mut s = if self.more_decimals == 0 { format_number(v) } else { with_decimals(v, 6 + self.more_decimals) };
        // Without a point it would be an integer that is out of range (7.3.3).
        if v.abs() >= i64::MAX as f64 {
            s.push_str(".0");
        }
        s
    }

    pub(crate) fn num(&mut self, v: f64) {
        if !v.is_finite() {
            self.fail(format!("non-finite number {v}"));
            self.buf.push(b'0');
            return;
        }
        let number = self.number(v);
        self.buf.extend_from_slice(number.as_bytes());
    }

    pub(crate) fn op(&mut self, operands: &[f64], operator: &str) {
        for &v in operands {
            self.num(v);
            self.buf.push(b' ');
        }
        self.buf.extend_from_slice(operator.as_bytes());
        self.buf.push(b'\n');
    }

    /// Puts operators before all others.
    pub(crate) fn prepend(&mut self, bytes: &[u8]) {
        self.buf.splice(0..0, bytes.iter().copied());
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub(crate) fn object(&mut self, o: &Object) {
        if let Err(e) = write_object(&mut self.buf, o) {
            self.error.get_or_insert(e);
        }
    }

    pub(crate) fn name(&mut self, n: &Name) {
        write_name(&mut self.buf, n);
    }

    fn unit(&mut self, values: &[f64], what: &str) -> bool {
        if values.iter().all(|v| (0.0..=1.0).contains(v)) {
            true
        } else {
            self.fail(format!("{what} components shall be between 0.0 and 1.0 (8.6.8)"));
            false
        }
    }

    pub(crate) fn graphics_state_op(&mut self, what: &str) -> bool {
        if self.in_path {
            self.fail(format!("{what} is not allowed inside a path object (8.2, Figure 9)"));
            return false;
        }
        true
    }

    /// For operators that are not allowed in text objects either.
    pub(crate) fn page_op(&mut self, what: &str) -> bool {
        if self.in_text {
            self.fail(format!("{what} is not allowed inside a text object (8.2, Figure 9)"));
            return false;
        }
        self.graphics_state_op(what)
    }

    /// Begins or continues a path object.
    fn begin_path(&mut self) {
        if self.in_text {
            self.fail("a path is not allowed inside a text object (8.2, Figure 9)");
        }
        self.in_path = true;
    }

    pub(crate) fn is_uncolored(&self) -> bool {
        self.uncolored
    }

    /// Whether a colour operator is allowed here; records an error if not.
    pub(crate) fn color_op(&mut self) -> bool {
        if self.uncolored {
            self.fail("an uncoloured tiling pattern or glyph shall not specify colours (8.6.8)");
            return false;
        }
        self.graphics_state_op("a colour operator")
    }

    /// Writes a device colour operator and notes the space it selects.
    fn device_color(&mut self, values: &[f64], what: &str, operator: &str, stroke: bool) -> &mut Self {
        if self.color_op() && self.unit(values, what) {
            self.op(values, operator);
            let ranges = Some(vec![[0.0, 1.0]; values.len()].into());
            self.spaces.set(stroke, ranges, true);
        }
        self
    }

    /// `q`: saves the graphics state (8.4.2).
    pub fn save(&mut self) -> &mut Self {
        if self.graphics_state_op("q") {
            self.q_depth += 1;
            self.space_stack.push((self.spaces.clone(), (self.spacing, self.font_size, self.rise)));
            self.op(&[], "q");
        }
        self
    }

    /// `Q`: restores the graphics state (8.4.2).
    pub fn restore(&mut self) -> &mut Self {
        if !self.graphics_state_op("Q") {
            return self;
        }
        if self.q_depth == 0 {
            self.fail("Q without matching q (8.4.2)");
        } else if self.in_text && self.q_depth == self.text_depth {
            self.fail("q/Q and BT/ET shall be properly nested (9.4.1)");
        } else if self.marks.last().is_some_and(|m| m.depth == self.q_depth) {
            self.fail("marked-content sequences and q/Q shall be properly nested (14.6.1, with errata)");
        } else {
            self.q_depth -= 1;
            (self.spaces, (self.spacing, self.font_size, self.rise)) = self.space_stack.pop().unwrap_or_default();
            self.op(&[], "Q");
        }
        self
    }

    /// `cm`: concatenates `m` to the current transformation matrix (8.4.4).
    pub fn transform(&mut self, m: Matrix) -> &mut Self {
        if self.page_op("cm") {
            self.op(&m.to_array(), "cm");
        }
        self
    }

    /// `w`: line width (8.4.3.2).
    pub fn line_width(&mut self, width: f64) -> &mut Self {
        if width < 0.0 {
            self.fail("line width shall not be negative");
        }
        if self.graphics_state_op("w") {
            self.op(&[width], "w");
        }
        self
    }

    /// `J`: line cap style.
    pub fn line_cap(&mut self, cap: LineCap) -> &mut Self {
        if self.graphics_state_op("J") {
            self.op(&[f64::from(cap as u8)], "J");
        }
        self
    }

    /// `j`: line join style.
    pub fn line_join(&mut self, join: LineJoin) -> &mut Self {
        if self.graphics_state_op("j") {
            self.op(&[f64::from(join as u8)], "j");
        }
        self
    }

    /// `M`: miter limit (8.4.3.5).
    pub fn miter_limit(&mut self, limit: f64) -> &mut Self {
        if limit < 1.0 {
            self.fail("miter limit shall be at least 1");
        }
        if self.graphics_state_op("M") {
            self.op(&[limit], "M");
        }
        self
    }

    /// `ri`: rendering intent (8.6.5.8). Not for uncoloured content.
    pub fn rendering_intent(&mut self, intent: crate::graphics::RenderingIntent) -> &mut Self {
        if self.color_op() {
            self.raw(b"/");
            self.op(&[], &format!("{} ri", intent.name()));
        }
        self
    }

    /// `i`: flatness tolerance in device pixels, 0 to 100; 0 is the default
    /// of the device (10.7.2).
    pub fn flatness(&mut self, flatness: f64) -> &mut Self {
        if !(0.0..=100.0).contains(&flatness) {
            self.fail("flatness shall be 0 to 100 (10.7.2)");
        }
        if self.graphics_state_op("i") {
            self.op(&[flatness], "i");
        }
        self
    }

    /// `d`: dash pattern (8.4.3.6). An empty array means a solid line.
    pub fn dash(&mut self, array: &[f64], phase: f64) -> &mut Self {
        if array.iter().any(|&v| v < 0.0) || (!array.is_empty() && array.iter().all(|&v| self.number(v) == "0")) {
            self.fail("dash array elements shall be non-negative and not all zero (8.4.3.6)");
        }
        if !self.graphics_state_op("d") {
            return self;
        }
        self.raw(b"[");
        for (i, &v) in array.iter().enumerate() {
            if i > 0 {
                self.raw(b" ");
            }
            self.num(v);
        }
        self.raw(b"] ");
        self.op(&[phase], "d");
        self
    }

    /// `m`: begins a new subpath (8.5.2).
    pub fn move_to(&mut self, x: f64, y: f64) -> &mut Self {
        self.begin_path();
        self.op(&[x, y], "m");
        self
    }

    fn require_path(&mut self, op: &str) {
        if !self.in_path {
            self.fail(format!("'{op}' requires a current point (8.5.2)"));
        }
    }

    /// `l`: straight line segment.
    pub fn line_to(&mut self, x: f64, y: f64) -> &mut Self {
        self.require_path("l");
        self.op(&[x, y], "l");
        self
    }

    /// `c`: cubic Bezier curve.
    pub fn curve_to(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) -> &mut Self {
        self.require_path("c");
        self.op(&[x1, y1, x2, y2, x3, y3], "c");
        self
    }

    /// `v`: cubic Bezier curve to (x3, y3), whose first control point is the
    /// current point.
    pub fn curve_from_current(&mut self, x2: f64, y2: f64, x3: f64, y3: f64) -> &mut Self {
        self.require_path("v");
        self.op(&[x2, y2, x3, y3], "v");
        self
    }

    /// `y`: cubic Bezier curve to (x3, y3), which is also its second control
    /// point.
    pub fn curve_into_end(&mut self, x1: f64, y1: f64, x3: f64, y3: f64) -> &mut Self {
        self.require_path("y");
        self.op(&[x1, y1, x3, y3], "y");
        self
    }

    /// `h`: closes the current subpath.
    pub fn close_path(&mut self) -> &mut Self {
        self.require_path("h");
        self.op(&[], "h");
        self
    }

    /// `re`: appends a rectangle as a complete subpath.
    pub fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        self.begin_path();
        self.op(&[x, y, width, height], "re");
        self
    }

    /// Appends a rectangle given as [`Rect`].
    pub fn rectangle(&mut self, r: Rect) -> &mut Self {
        self.rect(r.llx, r.lly, r.width(), r.height())
    }

    /// Appends an approximated ellipse (four Bezier curves) centred at (cx, cy).
    pub fn ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64) -> &mut Self {
        // Control point distance for a quarter circle: 4/3 * (sqrt(2) - 1).
        const K: f64 = 0.552_284_749_830_793_4;
        let (kx, ky) = (rx * K, ry * K);
        self.move_to(cx + rx, cy)
            .curve_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry)
            .curve_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy)
            .curve_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry)
            .curve_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy)
            .close_path()
    }

    fn paint(&mut self, op: &str) -> &mut Self {
        self.require_path(op);
        self.in_path = false;
        self.op(&[], op);
        self
    }

    /// `S`: strokes the path (8.5.3).
    pub fn stroke(&mut self) -> &mut Self {
        self.paint("S")
    }

    /// `s`: closes and strokes the path.
    pub fn close_stroke(&mut self) -> &mut Self {
        self.paint("s")
    }

    /// `f` / `f*`: fills the path.
    pub fn fill(&mut self, rule: FillRule) -> &mut Self {
        self.paint(if rule == FillRule::NonZero { "f" } else { "f*" })
    }

    /// `B` / `B*`: fills and strokes the path.
    pub fn fill_stroke(&mut self, rule: FillRule) -> &mut Self {
        self.paint(if rule == FillRule::NonZero { "B" } else { "B*" })
    }

    /// `b` / `b*`: closes, fills and strokes the path.
    pub fn close_fill_stroke(&mut self, rule: FillRule) -> &mut Self {
        self.paint(if rule == FillRule::NonZero { "b" } else { "b*" })
    }

    /// `n`: ends the path without painting (used after clipping).
    pub fn end_path(&mut self) -> &mut Self {
        self.paint("n")
    }

    /// `W` / `W*`: marks the current path as clipping path; a painting
    /// operator (usually `n`) must follow (8.5.4).
    pub fn clip(&mut self, rule: FillRule) -> &mut Self {
        self.require_path("W");
        self.op(&[], if rule == FillRule::NonZero { "W" } else { "W*" });
        self
    }

    /// `G`: stroking DeviceGray colour (8.6.8).
    pub fn stroke_gray(&mut self, gray: f64) -> &mut Self {
        self.device_color(&[gray], "gray", "G", true)
    }

    /// `g`: non-stroking DeviceGray colour.
    pub fn fill_gray(&mut self, gray: f64) -> &mut Self {
        self.device_color(&[gray], "gray", "g", false)
    }

    /// `RG`: stroking DeviceRGB colour.
    pub fn stroke_rgb(&mut self, r: f64, g: f64, b: f64) -> &mut Self {
        self.device_color(&[r, g, b], "RGB", "RG", true)
    }

    /// `rg`: non-stroking DeviceRGB colour.
    pub fn fill_rgb(&mut self, r: f64, g: f64, b: f64) -> &mut Self {
        self.device_color(&[r, g, b], "RGB", "rg", false)
    }

    /// `K`: stroking DeviceCMYK colour.
    pub fn stroke_cmyk(&mut self, c: f64, m: f64, y: f64, k: f64) -> &mut Self {
        self.device_color(&[c, m, y, k], "CMYK", "K", true)
    }

    /// `k`: non-stroking DeviceCMYK colour.
    pub fn fill_cmyk(&mut self, c: f64, m: f64, y: f64, k: f64) -> &mut Self {
        self.device_color(&[c, m, y, k], "CMYK", "k", false)
    }

    /// `gs`: applies a named graphics state parameter dictionary (8.4.5).
    pub fn graphics_state(&mut self, name: &Name) -> &mut Self {
        if self.graphics_state_op("gs") {
            self.name(name);
            self.raw(b" gs\n");
        }
        self
    }

    /// `Do`: paints a named XObject (8.8).
    pub fn draw_xobject(&mut self, name: &Name) -> &mut Self {
        if self.page_op("Do") {
            self.name(name);
            self.raw(b" Do\n");
        }
        self
    }

    /// Paints an image XObject into the rectangle (x, y, width, height):
    /// `q width 0 0 height x y cm /Name Do Q` (8.9.5, image space maps to the unit square).
    pub fn draw_image(&mut self, name: &Name, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        self.save();
        self.transform(Matrix { a: width, b: 0.0, c: 0.0, d: height, e: x, f: y });
        self.draw_xobject(name);
        self.restore()
    }

    /// Paints a QR code, a Data Matrix code or a barcode into the rectangle
    /// (x, y, width, height), as areas in the current nonstroking colour.
    /// Bars fill the rectangle. Matrix codes keep their square modules: they
    /// are as large as possible, and in the middle.
    ///
    /// The quiet zone is outside of the rectangle and shall stay light:
    /// [`Barcode::quiet_zone`] modules on each side.
    ///
    /// ```
    /// use telchar_barcodes::{Barcode, QrOptions};
    /// use telchar_document::{PageBuilder, Rect, mm};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// let code = Barcode::qr_code("https://example.org/", &QrOptions::default())?;
    /// let mut page = PageBuilder::new(Rect::a4());
    /// page.content().draw_barcode(&code, mm(20.0), mm(20.0), mm(25.0), mm(25.0));
    /// # Ok(())
    /// # }
    /// ```
    pub fn draw_barcode(&mut self, code: &Barcode, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        if !(width > 0.0 && height > 0.0) {
            self.fail("the width and the height of a barcode shall be positive");
            return self;
        }
        let (columns, rows) = (code.width() as f64, code.height() as f64);
        let (mut across, mut down) = (width / columns, height / rows);
        if !code.is_linear() {
            (across, down) = (across.min(down), across.min(down));
        }
        let left = x + (width - across * columns) / 2.0;
        let top = y + (height + down * rows) / 2.0;
        self.save();
        // One unit is one module, and the rows go down.
        self.transform(Matrix { a: across, b: 0.0, c: 0.0, d: -down, e: left, f: top });
        for outline in code.outlines() {
            let mut corners = outline.into_iter().map(|(x, y)| (x as f64, y as f64));
            if let Some((x, y)) = corners.next() {
                self.move_to(x, y);
            }
            corners.for_each(|(x, y)| {
                self.line_to(x, y);
            });
            self.close_path();
        }
        if self.in_path {
            self.fill(FillRule::NonZero);
        }
        self.restore()
    }

    /// Finishes the stream; fails on any recorded error, unbalanced `q`/`Q`,
    /// an open text object or an unpainted path.
    pub fn finish(self) -> Result<Vec<u8>> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.q_depth != 0 {
            return Err(Error::new(ErrorKind::InvalidContent, "q and Q are not balanced (8.4.2)"));
        }
        if self.in_text {
            return Err(Error::new(ErrorKind::InvalidContent, "text object not closed by ET (9.4.1)"));
        }
        if !self.marks.is_empty() {
            return Err(Error::new(ErrorKind::InvalidContent, "marked content not closed by EMC (14.6.1)"));
        }
        if self.in_path {
            return Err(Error::new(ErrorKind::InvalidContent, "path constructed but never painted (8.5.3)"));
        }
        Ok(self.buf)
    }

    pub(crate) fn state_depth(&self) -> usize {
        self.q_depth
    }

    /// Whether a path object is open.
    #[must_use]
    pub fn in_path(&self) -> bool {
        self.in_path
    }
}

/// Formats a number for content streams: at most six decimals, trailing
/// zeros removed, never exponent notation (7.3.3).
#[must_use]
pub fn format_number(v: f64) -> String {
    let rounded = (v * 1e6).round() / 1e6;
    // The largest numbers have no decimals.
    let rounded = if rounded.is_finite() { rounded } else { v };
    if rounded == 0.0 {
        return "0".into();
    }
    with_decimals(rounded, 6)
}

fn with_decimals(v: f64, decimals: usize) -> String {
    let mut s = format!("{v:.decimals$}");
    if s.trim_matches(['-', '0', '.']).is_empty() {
        return "0".into();
    }
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_content_goes_on_after_wrong_operators() {
        let names = |data: &[u8]| {
            let (operations, error) = parse_damaged_content(data);
            let names: Vec<String> = operations.iter().map(|o| o.operator_str().to_owned()).collect();
            (names.join(" "), error.map(|e| e.message))
        };
        assert_eq!(names(b"q 1 w Q"), ("q w Q".into(), None));
        let (found, error) = names(b"q 5 bogus 1 2 w EI 1 w Q 7");
        assert_eq!(found, "q w Q");
        assert!(error.unwrap().contains("bogus"));
        let (found, error) = names(b"q EX 1 w Q");
        assert_eq!(found, "q w Q");
        assert!(error.unwrap().contains("EX without"));
        let (found, error) = names(b"q 1 w (no end");
        assert_eq!((found.as_str(), error.is_some()), ("q w", true));
        assert!(parse_content(b"q 5 bogus Q").is_err());
    }

    #[test]
    fn number_format() {
        assert_eq!(format_number(72.0), "72");
        assert_eq!(format_number(0.5), "0.5");
        assert_eq!(format_number(-0.0000001), "0");
        assert_eq!(format_number(1.0 / 3.0), "0.333333");
        assert_eq!(format_number(1e20), "100000000000000000000");
        let mut huge = ContentBuilder::new();
        huge.move_to(1e20, -1e30).line_to(9e18, 1.5).stroke();
        let huge = parse_content(&huge.finish().unwrap()).unwrap();
        assert_eq!(huge[0].operands, [Object::Real(1e20), Object::Real(-1e30)]);
        assert_eq!(huge[1].operands[0], Object::Integer(9_000_000_000_000_000_000));
        assert_eq!(format_number(-1.7e308).parse::<f64>().unwrap(), -1.7e308);
    }

    #[test]
    fn build_and_parse_round_trip() {
        let mut c = ContentBuilder::new();
        c.save()
            .line_width(2.0)
            .line_cap(LineCap::Round)
            .line_join(LineJoin::Bevel)
            .miter_limit(4.0)
            .dash(&[3.0, 2.0], 0.0)
            .stroke_rgb(1.0, 0.0, 0.0)
            .fill_cmyk(0.0, 0.5, 1.0, 0.0)
            .transform(Matrix::translate(10.0, 10.0))
            .move_to(0.0, 0.0)
            .line_to(100.0, 0.0)
            .curve_to(120.0, 0.0, 120.0, 20.0, 100.0, 20.0)
            .close_path()
            .fill_stroke(FillRule::EvenOdd)
            .rect(0.0, 0.0, 10.0, 10.0)
            .clip(FillRule::NonZero)
            .end_path()
            .ellipse(50.0, 50.0, 20.0, 10.0)
            .fill(FillRule::NonZero)
            .restore();
        let bytes = c.finish().unwrap();
        let ops = parse_content(&bytes).unwrap();
        check_nesting(&ops).unwrap();
        let names: Vec<&str> = ops.iter().map(Operation::operator_str).collect();
        assert_eq!(&names[..8], &["q", "w", "J", "j", "M", "d", "RG", "k"]);
        assert_eq!(ops[5].operands, vec![Object::Array(vec![3.into(), 2.into()]), 0.into()]);
        assert_eq!(*names.last().unwrap(), "Q");
    }

    #[test]
    fn builder_errors() {
        let mut c = ContentBuilder::new();
        c.fill_rgb(1.5, 0.0, 0.0);
        assert_eq!(c.finish().unwrap_err().kind, ErrorKind::InvalidContent);
        let mut c = ContentBuilder::new();
        c.save();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.restore();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.line_to(1.0, 1.0);
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.move_to(0.0, 0.0).line_to(1.0, 1.0);
        assert!(c.finish().is_err(), "unpainted path");
        let mut c = ContentBuilder::new();
        c.move_to(0.0, 0.0).save();
        assert!(c.finish().is_err(), "q inside path object");
        let mut c = ContentBuilder::new();
        c.move_to(f64::NAN, 0.0).stroke();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.dash(&[0.0, 0.0], 0.0);
        assert!(c.finish().is_err());
    }

    #[test]
    fn parse_errors() {
        assert_eq!(parse_content(b"1 2 3 m").unwrap_err().kind, ErrorKind::InvalidContent);
        assert_eq!(parse_content(b"foo").unwrap_err().kind, ErrorKind::InvalidContent);
        assert_eq!(parse_content(b"1 2").unwrap_err().kind, ErrorKind::InvalidContent);
        assert_eq!(parse_content(b"EX").unwrap_err().kind, ErrorKind::InvalidContent);
        assert_eq!(parse_content(b"BX").unwrap_err().kind, ErrorKind::InvalidContent);
        // References are forbidden in content streams: "R" is not an operator.
        assert_eq!(parse_content(b"1 0 R Do").unwrap_err().kind, ErrorKind::InvalidContent);
    }

    #[test]
    fn compatibility_section_skips_unknown_operators() {
        let ops = parse_content(b"BX 1 2 3 foo /X bar EX 0 g").unwrap();
        let names: Vec<&str> = ops.iter().map(Operation::operator_str).collect();
        assert_eq!(names, vec!["BX", "EX", "g"]);
    }

    #[test]
    fn nesting_checks() {
        assert!(check_nesting(&parse_content(b"q Q").unwrap()).is_ok());
        assert!(check_nesting(&parse_content(b"q").unwrap()).is_err());
        assert!(check_nesting(&parse_content(b"Q q").unwrap()).is_err());
        for (content, proper) in [
            ("/A BMC q /B BMC EMC Q EMC", true),
            ("q BX Q EX", true),
            ("q /A BMC Q EMC", false),
            ("/A BMC q EMC Q", false),
            ("/A BMC BX EMC EX", false),
        ] {
            let ops = parse_content(content.as_bytes()).unwrap();
            assert!(check_nesting(&ops).is_ok(), "{content}");
            assert_eq!(check_mark_nesting(&ops).is_ok(), proper, "{content}");
        }
        for (content, proper) in
            [("q BT q Q ET Q", true), ("BT q q Q Q ET", true), ("q BT Q ET", false), ("BT q ET Q", false)]
        {
            assert_eq!(check_nesting(&parse_content(content.as_bytes()).unwrap()).is_ok(), proper, "{content}");
            let mut c = ContentBuilder::new();
            for operator in content.split(' ') {
                match operator {
                    "q" => c.save(),
                    "Q" => c.restore(),
                    "BT" => c.begin_text(),
                    _ => c.end_text(),
                };
            }
            assert_eq!(c.finish().is_ok(), proper, "{content}");
        }
        assert!(check_nesting(&parse_content(b"BT BT ET ET").unwrap()).is_err());
        assert!(check_nesting(&parse_content(b"ET").unwrap()).is_err());
        assert!(check_nesting(&parse_content(b"BT").unwrap()).is_err());
    }

    #[test]
    fn arity_table_matches_annex_a() {
        // In the order of Annex A; * for a variable number of operands.
        let all = "b=0 B=0 b*=0 B*=0 BDC=2 BI=0 BMC=1 BT=0 BX=0 c=6 cm=6 CS=1 cs=1 d=2 d0=2 d1=6 Do=1 DP=2 EI=0 \
             EMC=0 ET=0 EX=0 f=0 F=0 f*=0 G=1 g=1 gs=1 h=0 i=1 ID=0 j=1 J=1 K=4 k=4 l=2 m=2 M=1 MP=1 n=0 q=0 \
             Q=0 re=4 RG=3 rg=3 ri=1 s=0 S=0 SC=* sc=* SCN=* scn=* sh=1 T*=0 Tc=1 Td=2 TD=2 Tf=2 Tj=1 TJ=1 \
             TL=1 Tm=6 Tr=1 Ts=1 Tw=1 Tz=1 v=4 w=1 W=0 W*=0 y=4 '=1 \"=3";
        assert_eq!(all.split(' ').count(), 73);
        for (operator, count) in all.split(' ').filter_map(|entry| entry.rsplit_once('=')) {
            assert_eq!(operator_arity(operator.as_bytes()), Some(count.parse().ok()), "{operator}");
        }
        assert_eq!(operator_arity(b"re"), Some(Some(4)));
        assert_eq!(operator_arity(b"scn"), Some(None));
        for unknown in [&b"xyz"[..], b"", b"t*", b"bdc", b"BTT", b"re "] {
            assert_eq!(operator_arity(unknown), None);
        }
    }

    #[test]
    fn operators_stay_in_their_objects_8_2() {
        let fails = |change: &dyn Fn(&mut ContentBuilder)| {
            let mut in_path = ContentBuilder::new();
            in_path.move_to(0.0, 0.0).line_to(1.0, 1.0);
            change(&mut in_path);
            in_path.stroke();
            in_path.finish().is_err()
        };
        assert!(!fails(&|c| _ = c.clip(FillRule::NonZero).close_path()));
        assert!(fails(&|c| _ = c.line_width(1.0)));
        assert!(fails(&|c| _ = c.line_cap(LineCap::Round)));
        assert!(fails(&|c| _ = c.line_join(LineJoin::Round)));
        assert!(fails(&|c| _ = c.miter_limit(2.0)));
        assert!(fails(&|c| _ = c.dash(&[1.0], 0.0)));
        assert!(fails(&|c| _ = c.word_spacing(1.0)));
        assert!(fails(&|c| _ = c.font(&Name::from_static("F1"), 1.0)));
        let in_text = |change: &dyn Fn(&mut ContentBuilder)| {
            let mut c = ContentBuilder::new();
            c.begin_text();
            change(&mut c);
            c.end_text();
            c.finish()
        };
        assert!(in_text(&|c| _ = c.line_width(1.0).fill_gray(0.5)).is_ok());
        assert!(in_text(&|c| _ = c.transform(Matrix::IDENTITY)).is_err());
        assert!(in_text(&|c| _ = c.rect(0.0, 0.0, 1.0, 1.0).end_path()).is_err());
        assert!(in_text(&|c| _ = c.move_to(0.0, 0.0).end_path()).is_err());
        assert!(in_text(&|c| _ = c.draw_xobject(&Name::from_static("X1"))).is_err());
        assert!(in_text(&|c| _ = c.shade(&Name::from_static("Sh1"))).is_err());
    }

    #[test]
    fn dashes_are_not_rounded_to_nothing() {
        let mut c = ContentBuilder::new();
        c.dash(&[1e-7, 1e-7], 0.0);
        assert!(c.finish().is_err());
    }
}
