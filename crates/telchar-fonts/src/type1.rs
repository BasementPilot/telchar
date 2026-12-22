//! Type 1 font programs (Adobe Type 1 Font Format, version 1.1): files in
//! the formats PFB and PFA, converted to the Compact Font Format, so that the
//! rest of the library needs to know only one of them.
//!
//! The outlines, the names of the glyphs and the widths remain exactly the
//! same. The hints for low resolutions are not converted.

use crate::cff::{FontPart, Program, Strings, standard_name, write_entry};
use crate::charstring::{Glyph, add_to};
use crate::outline::Segment;
use crate::reader::font_error;
use std::collections::BTreeMap;
use telchar_syntax::Result;

const MAX_DEPTH: usize = 32;
const MAX_STACK: usize = 256;
const MAX_STEPS: usize = 1_000_000;
/// How often a key without a usable value is looked for again. Fonts have a
/// key once or a few times.
const MAX_TRIES: usize = 100;

/// The charstring of a glyph that is damaged: an operator that does not exist.
const DAMAGED: &[u8] = &[2];

/// Whether data look like a Type 1 font program.
pub(crate) fn is_type1(data: &[u8]) -> bool {
    data.starts_with(b"%!") || data.starts_with(&[0x80, 1])
}

/// A Type 1 font in the Compact Font Format, and its encoding.
pub(crate) struct Converted {
    pub(crate) cff: Vec<u8>,
    pub(crate) encoding: BTreeMap<u8, u16>,
}

/// Converts a font file.
pub(crate) fn convert(data: &[u8]) -> Result<Converted> {
    let data = join_segments(data)?;
    let at = find(&data, b"eexec").ok_or_else(|| font_error("the Type 1 font has no encrypted part"))?;
    let (clear, rest) = (&data[..at], &data[at + 5..]);
    let private = decrypt_eexec(rest)?;
    let public = PublicPart::read(clear);
    let private = PrivatePart::read(&private)?;

    let subrs: Vec<&[u8]> = private.subrs.iter().map(Vec::as_slice).collect();
    let mut names: Vec<&str> = vec![".notdef"];
    names.extend(private.glyphs.keys().map(String::as_str).filter(|n| *n != ".notdef"));
    if names.len() > usize::from(u16::MAX) {
        return Err(font_error("the Type 1 font has too many glyphs"));
    }
    let glyph = |name: &str| match private.glyphs.get(name) {
        Some(program) => run(program, &subrs, &public.weights),
        None if name == ".notdef" => Ok(Glyph { width: Some(0.0), ..Glyph::default() }),
        None => Err(font_error(format!("the glyph {name}, a part of an accented character, is missing"))),
    };
    // A glyph with its parts.
    let complete = |name: &str| {
        let mut result = glyph(name)?;
        if let Some((dx, dy, base, accent)) = result.parts {
            for (code, dx, dy) in [(base, 0.0, 0.0), (accent, dx, dy)] {
                let part = standard_name(code).ok_or_else(|| font_error("seac with a code without a glyph"))?;
                let part = glyph(part)?;
                if part.parts.is_some() {
                    return Err(font_error("an accented character consists of another one"));
                }
                result.add(&part, dx, dy);
            }
        }
        Ok(result.to_charstring())
    };
    let (mut char_strings, mut total) = (Vec::with_capacity(names.len()), 0);
    let (mut is_readable, mut damage) = (false, None);
    for name in &names {
        let program = complete(name).unwrap_or_else(|error| {
            damage.get_or_insert(error);
            DAMAGED.to_vec()
        });
        is_readable |= *name != ".notdef" && program != DAMAGED;
        add_to(&mut char_strings, &mut total, program)?;
    }
    // The other glyphs can be used if some are damaged.
    if let Some(error) = damage.filter(|_| !is_readable) {
        return Err(error);
    }

    let mut strings = Strings::default();
    let mut top = Vec::new();
    for (key, text) in [(2, &public.full_name), (3, &public.family), (4, &public.weight)] {
        if let Some(text) = text {
            let sid = strings.add(text.as_bytes())?;
            write_entry(&mut top, key, &[f64::from(sid)]);
        }
    }
    if public.fixed_pitch {
        write_entry(&mut top, 1201, &[1.0]);
    }
    if public.italic_angle != 0.0 {
        write_entry(&mut top, 1202, &[public.italic_angle]);
    }
    if let Some(bbox) = public.bbox {
        write_entry(&mut top, 5, &bbox);
    }
    if let Some(matrix) = public.matrix.filter(|m| *m != [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]) {
        write_entry(&mut top, 1207, &matrix);
    }
    let mut dict = Vec::new();
    for (key, width) in [(10, private.std_hw), (11, private.std_vw)] {
        if let Some(width) = width {
            write_entry(&mut dict, key, &[width]);
        }
    }
    let mut charset = vec![0];
    for name in &names[1..] {
        charset.push(strings.add(name.as_bytes())?);
    }
    let position = |name: &str| names.iter().position(|n| *n == name).filter(|&g| g != 0).map(|g| g as u16);
    let encoding = match &public.encoding {
        Some(codes) => codes.iter().filter_map(|(&code, name)| Some((code, position(name)?))).collect(),
        None => (0..=255).filter_map(|code| Some((code, position(standard_name(code)?)?))).collect(),
    };
    let name = public.name.chars().filter(char::is_ascii_graphic).take(127).collect::<String>();
    let cff = Program {
        name: if name.is_empty() { "Unnamed" } else { &name },
        top,
        strings,
        global: Vec::new(),
        char_strings,
        charset,
        fonts: vec![FontPart { private: dict, ..FontPart::default() }],
        select: None,
    }
    .write()?;
    Ok(Converted { cff, encoding })
}

/// Removes the headers of the segments of a PFB file.
fn join_segments(data: &[u8]) -> Result<Vec<u8>> {
    if data.first() != Some(&0x80) {
        return Ok(data.to_vec());
    }
    let mut out = Vec::with_capacity(data.len());
    let mut rest = data;
    while let [0x80, 1 | 2, a, b, c, d, after @ ..] = rest {
        let length = u32::from_le_bytes([*a, *b, *c, *d]) as usize;
        let (segment, after) =
            after.split_at_checked(length).ok_or_else(|| font_error("a segment of the PFB file is truncated"))?;
        out.extend_from_slice(segment);
        rest = after;
    }
    Ok(out)
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

fn decrypt(data: impl IntoIterator<Item = u8>, mut key: u16) -> Vec<u8> {
    let step = |c: u8| {
        let plain = c ^ (key >> 8) as u8;
        key = u16::from(c).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
        plain
    };
    data.into_iter().map(step).collect()
}

/// The part after `eexec`, which can be binary or hexadecimal.
fn decrypt_eexec(data: &[u8]) -> Result<Vec<u8>> {
    // Binary data do not begin with blanks, but a line end can have two
    // characters.
    let start = data.iter().position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')).unwrap_or(data.len());
    let data = &data[start..];
    let plain = if data.len() >= 4 && data[..4].iter().all(u8::is_ascii_hexdigit) {
        let digits: Vec<u8> = data.iter().filter_map(|&b| char::from(b).to_digit(16)).map(|d| d as u8).collect();
        decrypt(digits.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b), 55665)
    } else {
        decrypt(data.iter().copied(), 55665)
    };
    plain.get(4..).map(<[u8]>::to_vec).ok_or_else(|| font_error("the encrypted part of the Type 1 font is empty"))
}

/// The tokens of a PostScript program, as far as fonts need them.
struct Tokens<'a> {
    data: &'a [u8],
    at: usize,
}

fn is_delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_blank(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

impl<'a> Tokens<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    /// Strings count as one token with their parentheses.
    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            let b = *self.data.get(self.at)?;
            if is_blank(b) {
                self.at += 1;
            } else if b == b'%' {
                let end = self.data[self.at..].iter().position(|b| matches!(b, b'\r' | b'\n'));
                self.at += end?;
            } else {
                break;
            }
        }
        let start = self.at;
        let first = self.data[start];
        self.at += 1;
        match first {
            b'(' => {
                let mut depth = 1;
                while depth > 0 {
                    match *self.data.get(self.at)? {
                        b'\\' => self.at += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    self.at += 1;
                }
            }
            _ if first != b'/' && is_delimiter(first) => {}
            _ => {
                while self.data.get(self.at).is_some_and(|&b| !is_blank(b) && !is_delimiter(b)) {
                    self.at += 1;
                }
            }
        }
        self.data.get(start..self.at)
    }

    fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.next()?).ok()
    }

    fn number<T: std::str::FromStr>(&mut self) -> Option<T> {
        self.text()?.parse().ok()
    }

    /// An array of numbers that contains no other array.
    fn numbers(&mut self) -> Option<Vec<f64>> {
        if !matches!(self.next()?, b"[" | b"{") {
            return None;
        }
        let mut out = Vec::new();
        loop {
            match self.next()? {
                b"]" | b"}" => return Some(out),
                token => out.push(std::str::from_utf8(token).ok()?.parse().ok().filter(|v: &f64| v.is_finite())?),
            }
        }
    }

    /// `n` bytes after a blank.
    fn binary(&mut self, n: usize) -> Option<&'a [u8]> {
        let start = self.at.checked_add(1)?;
        let bytes = self.data.get(start..start.checked_add(n)?)?;
        self.at = start + n;
        Some(bytes)
    }
}

/// The first value after a key that `read` accepts.
fn value<'a, T>(data: &'a [u8], key: &[u8], read: impl Fn(&mut Tokens<'a>) -> Option<T>) -> Option<T> {
    let (mut from, mut tries) = (0, 0);
    while let Some(at) = data.get(from..).and_then(|d| find(d, key)).filter(|_| tries < MAX_TRIES) {
        from += at + key.len();
        if data.get(from).is_some_and(|&b| is_blank(b) || is_delimiter(b)) {
            if let Some(value) = read(&mut Tokens::new(data, from)) {
                return Some(value);
            }
            tries += 1;
        }
    }
    None
}

/// What the part that is not encrypted says.
struct PublicPart {
    name: String,
    full_name: Option<String>,
    family: Option<String>,
    weight: Option<String>,
    matrix: Option<[f64; 6]>,
    bbox: Option<[f64; 4]>,
    italic_angle: f64,
    fixed_pitch: bool,
    /// The weights of the masters of a multiple master font.
    weights: Vec<f64>,
    /// `None` for the standard encoding.
    encoding: Option<BTreeMap<u8, String>>,
}

impl PublicPart {
    fn read(data: &[u8]) -> Self {
        let string = |key: &[u8]| {
            value(data, key, |t| {
                let text = t.next()?.strip_prefix(b"(")?.strip_suffix(b")")?;
                Some(text.iter().filter(|b| b.is_ascii() && **b != b'\\').map(|&b| char::from(b)).collect::<String>())
            })
            .filter(|s| !s.is_empty())
        };
        Self {
            name: value(data, b"/FontName", |t| Some(t.text()?.strip_prefix('/')?.to_owned())).unwrap_or_default(),
            full_name: string(b"/FullName"),
            family: string(b"/FamilyName"),
            weight: string(b"/Weight"),
            matrix: value(data, b"/FontMatrix", |t| t.numbers()?.try_into().ok()),
            bbox: value(data, b"/FontBBox", |t| t.numbers()?.try_into().ok()),
            italic_angle: value(data, b"/ItalicAngle", Tokens::number).filter(|v: &f64| v.is_finite()).unwrap_or(0.0),
            fixed_pitch: value(data, b"/isFixedPitch", Tokens::text) == Some("true"),
            weights: value(data, b"/WeightVector", Tokens::numbers).unwrap_or_default(),
            encoding: value(data, b"/Encoding", encoding).flatten(),
        }
    }
}

/// `StandardEncoding def`, or entries such as `dup 65 /A put`.
fn encoding(tokens: &mut Tokens<'_>) -> Option<Option<BTreeMap<u8, String>>> {
    let mut out = BTreeMap::new();
    let first = tokens.next()?;
    if first == b"StandardEncoding" {
        return Some(None);
    }
    if first == b"[" {
        // All the names in order.
        for code in 0..=255 {
            match tokens.text()?.strip_prefix('/') {
                Some(name) => out.insert(code, name.to_owned()),
                None => break,
            };
        }
        return Some(Some(out));
    }
    loop {
        match tokens.next()? {
            b"def" | b"readonly" => return Some(Some(out)),
            b"dup" => {
                let code = tokens.text()?;
                let code = match code.split_once('#') {
                    Some((base, digits)) => {
                        let base = base.parse().ok().filter(|b| (2..=36).contains(b));
                        base.and_then(|b| u8::from_str_radix(digits, b).ok())
                    }
                    None => code.parse().ok(),
                };
                if let (Some(code), Some(name)) = (code, tokens.text()?.strip_prefix('/')) {
                    out.insert(code, name.to_owned());
                }
            }
            _ => {}
        }
    }
}

/// What the encrypted part says. The programs are decrypted.
struct PrivatePart {
    subrs: Vec<Vec<u8>>,
    glyphs: BTreeMap<String, Vec<u8>>,
    std_hw: Option<f64>,
    std_vw: Option<f64>,
}

impl PrivatePart {
    fn read(data: &[u8]) -> Result<Self> {
        let skipped: i32 = value(data, b"/lenIV", Tokens::number).unwrap_or(4);
        let plain = |program: &[u8]| match usize::try_from(skipped) {
            Ok(n) => {
                let plain = decrypt(program.iter().copied(), 4330);
                plain.get(n..).unwrap_or_default().to_vec()
            }
            Err(_) => program.to_vec(),
        };
        let subrs = value(data, b"/Subrs", |t| {
            let count: usize = t.number()?;
            let mut subrs = Vec::new();
            loop {
                match t.next()? {
                    b"dup" => {
                        let (index, length): (usize, usize) = (t.number()?, t.number()?);
                        t.next()?;
                        let program = t.binary(length)?;
                        if index >= count.min(65536) {
                            return None;
                        }
                        if subrs.len() <= index {
                            subrs.resize(index + 1, Vec::new());
                        }
                        subrs[index] = plain(program);
                    }
                    b"array" | b"NP" | b"|" | b"put" | b"noaccess" | b"readonly" => {}
                    _ => return Some(subrs),
                }
            }
        });
        let glyphs = value(data, b"/CharStrings", |t| {
            let mut glyphs = BTreeMap::new();
            loop {
                match t.next() {
                    Some([b'/', name @ ..]) => {
                        let length: usize = t.number()?;
                        t.next()?;
                        let name = std::str::from_utf8(name).ok()?.to_owned();
                        let program = plain(t.binary(length)?);
                        glyphs.entry(name).or_insert(program);
                    }
                    Some(b"end") | None => return Some(glyphs).filter(|g| !g.is_empty()),
                    _ => {}
                }
            }
        });
        let width = |key: &[u8]| {
            value(data, key, Tokens::numbers).and_then(|v| v.first().copied()).filter(|w| (1.0..10000.0).contains(w))
        };
        Ok(Self {
            subrs: subrs.unwrap_or_default(),
            glyphs: glyphs.ok_or_else(|| font_error("the Type 1 font has no glyphs"))?,
            std_hw: width(b"/StdHW"),
            std_vw: width(b"/StdVW"),
        })
    }
}

#[derive(Default)]
struct State {
    glyph: Glyph,
    stack: Vec<f64>,
    /// What procedures of PostScript leave for `pop`.
    results: Vec<f64>,
    at: [f64; 2],
    /// Whether the current contour has begun.
    open: bool,
    /// The points of a flex that is being described.
    flex: Option<Vec<[f64; 2]>>,
}

impl State {
    fn args<const N: usize>(&mut self) -> Result<[f64; N]> {
        let args = self.stack.get(..N).and_then(|s| s.try_into().ok());
        self.stack.clear();
        args.ok_or_else(|| font_error("Type 1 charstring operator without its operands"))
    }

    fn pop(&mut self) -> Result<f64> {
        self.stack.pop().ok_or_else(|| font_error("Type 1 charstring operator without its operands"))
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.at = [self.at[0] + dx, self.at[1] + dy];
        match &mut self.flex {
            Some(points) => points.push(self.at),
            None => self.open = false,
        }
    }

    fn begin(&mut self) {
        if !self.open {
            self.glyph.outline.segments.push(Segment::Move(self.at));
            self.open = true;
        }
    }

    fn line(&mut self, dx: f64, dy: f64) {
        self.begin();
        self.at = [self.at[0] + dx, self.at[1] + dy];
        self.glyph.outline.segments.push(Segment::Line(self.at));
    }

    fn curve(&mut self, [a, b, c, d, e, f]: [f64; 6]) {
        self.begin();
        let [x, y] = self.at;
        let (p, q) = ([x + a, y + b], [x + a + c, y + b + d]);
        self.at = [q[0] + e, q[1] + f];
        self.glyph.outline.segments.push(Segment::Curve([p[0], p[1], q[0], q[1], self.at[0], self.at[1]]));
    }

    /// The procedures of `OtherSubrs`, which fonts may only use as defined.
    fn other_subroutine(&mut self, weights: &[f64]) -> Result<()> {
        let (number, count) = (self.pop()?, self.pop()?);
        let start = (count >= 0.0).then(|| self.stack.len().checked_sub(count as usize)).flatten();
        let start = start.ok_or_else(|| font_error("callothersubr without its operands"))?;
        let args = self.stack.split_off(start);
        self.results.clear();
        match number as i64 {
            0 => {
                let points = self.flex.take().unwrap_or_default();
                // The first point is only a reference for the others.
                let &[_, a, b, c, d, e, f] = points.as_slice() else {
                    return Err(font_error("a flex does not have seven points"));
                };
                self.begin();
                self.glyph.outline.segments.push(Segment::Curve([a[0], a[1], b[0], b[1], c[0], c[1]]));
                self.glyph.outline.segments.push(Segment::Curve([d[0], d[1], e[0], e[1], f[0], f[1]]));
                self.at = f;
                self.results.extend([f[1], f[0]]);
            }
            1 => {
                self.begin();
                self.flex = Some(Vec::new());
            }
            // The points have been noted when moving.
            2 => {}
            number @ 14..=18 if weights.len() > 1 => {
                let values = [1, 2, 3, 4, 6][(number - 14) as usize];
                if args.len() != values * weights.len() {
                    return Err(font_error("a blend of masters has a wrong number of operands"));
                }
                let (base, deltas) = args.split_at(values);
                let deltas = deltas.chunks(weights.len() - 1);
                let blend = |(b, d): (&f64, &[f64])| b + d.iter().zip(&weights[1..]).map(|(d, w)| d * w).sum::<f64>();
                self.results.extend(base.iter().zip(deltas).map(blend).rev());
            }
            // Hint replacement (3), and unknown procedures: the operands
            // remain on the stack of PostScript.
            _ => self.results.extend(args.into_iter().rev()),
        }
        Ok(())
    }
}

/// Runs a Type 1 charstring that is not encrypted. The width of the result is
/// the advance width. `weights` are the weights of the masters.
pub(crate) fn run(program: &[u8], subrs: &[&[u8]], weights: &[f64]) -> Result<Glyph> {
    let mut state = State::default();
    let mut calls: Vec<&[u8]> = Vec::new();
    let mut code = program;
    let bad = || font_error("truncated Type 1 charstring");
    for _ in 0..MAX_STEPS {
        let Some((&b0, rest)) = code.split_first() else {
            match calls.pop() {
                Some(caller) => code = caller,
                None => return Ok(state.glyph),
            }
            continue;
        };
        code = rest;
        let mut take = || {
            let (&b, rest) = code.split_first().ok_or_else(bad)?;
            code = rest;
            Ok::<u8, telchar_syntax::Error>(b)
        };
        match b0 {
            32..=246 => state.stack.push(f64::from(b0) - 139.0),
            247..=250 => state.stack.push((f64::from(b0) - 247.0) * 256.0 + f64::from(take()?) + 108.0),
            251..=254 => state.stack.push(-(f64::from(b0) - 251.0) * 256.0 - f64::from(take()?) - 108.0),
            255 => state.stack.push(f64::from(i32::from_be_bytes([take()?, take()?, take()?, take()?]))),
            // Hints.
            1 | 3 => state.stack.clear(),
            4 => {
                let [dy] = state.args()?;
                state.move_by(0.0, dy);
            }
            5 => {
                let [dx, dy] = state.args()?;
                state.line(dx, dy);
            }
            6 => {
                let [dx] = state.args()?;
                state.line(dx, 0.0);
            }
            7 => {
                let [dy] = state.args()?;
                state.line(0.0, dy);
            }
            8 => {
                let args = state.args()?;
                state.curve(args);
            }
            9 => {
                state.open = false;
                state.stack.clear();
            }
            10 => {
                let index = state.pop()?;
                let subr = (index >= 0.0).then(|| subrs.get(index as usize)).flatten();
                let subr = subr.ok_or_else(|| font_error("a Type 1 charstring calls a missing subroutine"))?;
                if calls.len() == MAX_DEPTH {
                    return Err(font_error("too many nested subroutines"));
                }
                calls.push(std::mem::replace(&mut code, subr));
            }
            11 => code = calls.pop().ok_or_else(|| font_error("return outside of a subroutine"))?,
            13 => {
                let [bearing, width] = state.args()?;
                state.at = [bearing, 0.0];
                state.glyph.width = Some(width);
            }
            14 => return Ok(state.glyph),
            21 => {
                let [dx, dy] = state.args()?;
                state.move_by(dx, dy);
            }
            22 => {
                let [dx] = state.args()?;
                state.move_by(dx, 0.0);
            }
            30 => {
                let [a, b, c, d] = state.args()?;
                state.curve([0.0, a, b, c, d, 0.0]);
            }
            31 => {
                let [a, b, c, d] = state.args()?;
                state.curve([a, 0.0, b, c, 0.0, d]);
            }
            12 => match take()? {
                0..=2 => state.stack.clear(),
                6 => {
                    let left = state.at[0];
                    let [bearing, dx, dy, base, accent] = state.args()?;
                    state.glyph.parts = Some((left - bearing + dx, dy, base as u8, accent as u8));
                    return Ok(state.glyph);
                }
                7 => {
                    let [x, y, width, _] = state.args()?;
                    state.at = [x, y];
                    state.glyph.width = Some(width);
                }
                12 => {
                    let (b, a) = (state.pop()?, state.pop()?);
                    if b == 0.0 {
                        return Err(font_error("division by zero in a charstring"));
                    }
                    state.stack.push(a / b);
                }
                16 => state.other_subroutine(weights)?,
                17 => {
                    let value = state.results.pop().ok_or_else(|| font_error("pop without a result"))?;
                    state.stack.push(value);
                }
                33 => state.at = state.args()?,
                _ => return Err(font_error("unknown operator in a Type 1 charstring")),
            },
            _ => return Err(font_error("unknown operator in a Type 1 charstring")),
        }
        if state.stack.len() > MAX_STACK {
            return Err(font_error("the operands of a charstring overflow"));
        }
    }
    Err(font_error("a charstring does not end"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(items: &[i32]) -> Vec<u8> {
        items.iter().map(|&i| if i >= 1000 { (i - 1000) as u8 } else { (i + 139) as u8 }).collect()
    }

    #[test]
    fn charstrings() {
        use Segment::{Curve, Line, Move};
        let glyph = |items: &[i32]| run(&program(items), &[], &[]).unwrap();
        let g = glyph(&[10, 100, 1013, 0, 20, 1001, 5, 6, 1021, 7, 1006, 8, 1007, 1009, 1, 2, 1005, 1009, 1014]);
        assert_eq!(g.width, Some(100.0));
        // The second contour begins where the first one ended.
        assert_eq!(
            g.outline.segments,
            [Move([15.0, 6.0]), Line([22.0, 6.0]), Line([22.0, 14.0]), Move([22.0, 14.0]), Line([23.0, 16.0])]
        );
        let g = glyph(&[0, 9, 1013, 1, 2, 3, 4, 1030, 1, 2, 3, 4, 1031, 1009, 1014]);
        assert_eq!(
            g.outline.segments[1..],
            [Curve([0.0, 1.0, 2.0, 4.0, 6.0, 4.0]), Curve([7.0, 4.0, 9.0, 7.0, 9.0, 11.0])]
        );
        assert_eq!(glyph(&[3, 9, 1013, 5, 20, 30, 65, 66, 1012, 1006]).parts, Some((18.0, 30.0, 65, 66)));
        assert_eq!(glyph(&[1, 2, 90, 0, 1012, 1007, 9, 2, 1012, 1012, 1006]).outline.segments[1], Line([5.5, 2.0]));
    }

    #[test]
    fn procedures() {
        // Flex as fonts write it: subroutines 0 to 2 call the procedures.
        let subrs = [
            program(&[3, 0, 1012, 1016, 1012, 1017, 1012, 1017, 1012, 1033, 1011]),
            program(&[0, 1, 1012, 1016, 1011]),
            program(&[0, 2, 1012, 1016, 1011]),
            program(&[1011]),
            program(&[1, 3, 1012, 1016, 1012, 1017, 1010, 1011]),
        ];
        let subrs: Vec<&[u8]> = subrs.iter().map(Vec::as_slice).collect();
        let mut code = program(&[0, 99, 1013, 10, 1022, 1, 1010]);
        for point in [[30, 2], [-20, 0], [10, 3], [10, -5], [10, 0], [10, 1], [10, -1]] {
            code.extend(program(&[point[0], point[1], 1021, 2, 1010]));
        }
        code.extend(program(&[50, 70, 0, 0, 1010, 3, 4, 1010, 1, 1006, 1009, 1014]));
        let segments = run(&code, &subrs, &[]).unwrap().outline.segments;
        assert_eq!(segments.len(), 4);
        assert_eq!(segments[1], Segment::Curve([20.0, 2.0, 30.0, 5.0, 40.0, 0.0]));
        assert_eq!(segments[2], Segment::Curve([50.0, 0.0, 60.0, 1.0, 70.0, 0.0]));
        assert_eq!(segments[3], Segment::Line([71.0, 0.0]));
        // Two masters: 10 + 20 * 0.25 and 30 + 40 * 0.25.
        let code = program(&[0, 9, 1013, 10, 30, 20, 40, 4, 15, 1012, 1016, 1012, 1017, 1012, 1017, 1005, 1014]);
        let glyph = run(&code, &[], &[0.75, 0.25]).unwrap();
        assert_eq!(glyph.outline.segments[1], Segment::Line([15.0, 40.0]));
        for wrong in [
            &[1010][..],
            &[0, 1010],
            &[1011],
            &[1005],
            &[1012],
            &[1, 0, 1012, 1012],
            &[1012, 1017],
            &[0, 0, 1012, 1016],
            &[5, 3, 1012, 1016],
            &[1002],
            &[1012, 1050],
        ] {
            assert!(run(&program(wrong), &[], &[]).is_err(), "{wrong:?}");
        }
        let body = program(&[0, 1010]);
        assert!(run(&body, &[&body], &[]).is_err());
    }

    #[test]
    fn tokens_and_values() {
        let data = b"/A (x\\)(y)) def %c /B 1\n/Bx 2 /B {{1 2}} /B[1 -2.5]def /C 8#101 /FontName /N def";
        let mut t = Tokens::new(data, 0);
        assert_eq!((t.next(), t.next(), t.next()), (Some(&b"/A"[..]), Some(&b"(x\\)(y))"[..]), Some(&b"def"[..])));
        assert_eq!(t.next(), Some(&b"/Bx"[..]));
        assert_eq!(value(data, b"/B", Tokens::numbers), Some(vec![1.0, -2.5]));
        assert_eq!(value(data, b"/D", Tokens::numbers), None);
        let codes =
            b"/Encoding 256 array 0 1 255{1 index exch/.notdef put}for dup 65/A put dup 8#102 /B put readonly def";
        let map = value(codes, b"/Encoding", encoding).unwrap().unwrap();
        assert_eq!(map, BTreeMap::from([(65, "A".to_owned()), (66, "B".to_owned())]));
        assert_eq!(value(b"/Encoding StandardEncoding def", b"/Encoding", encoding), Some(None));
    }

    #[test]
    fn damaged_files() {
        for data in
            [&b"%!PS"[..], b"%!PS eexec", b"%!PS eexec abcdefgh", &[0x80, 1, 9, 0, 0, 0, 1], &[0x80, 1, 0, 0, 0, 0]]
        {
            assert!(convert(data).is_err(), "{data:?}");
        }
        assert!(is_type1(b"%!PS-AdobeFont") && is_type1(&[0x80, 1, 2]) && !is_type1(b"OTTO"));
    }

    #[test]
    fn keys_without_values_do_not_take_long() {
        let started = std::time::Instant::now();
        for (key, more) in [("/FullName (", ""), ("/Encoding x ", ""), ("/CharStrings /", " 1 x ")] {
            let text = format!("%!PS-AdobeFont-1.0: X\n{}{more} eexec 0123456789ABCDEF", key.repeat(100_000));
            assert!(convert(text.as_bytes()).is_err());
        }
        let private = "/CharStrings x ".repeat(100_000);
        assert!(PrivatePart::read(private.as_bytes()).is_err());
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    fn font_of(private: Vec<u8>) -> Vec<u8> {
        let mut key = 55665u16;
        let secret = [vec![200; 4], private].concat().into_iter().map(|b| {
            let c = b ^ (key >> 8) as u8;
            key = u16::from(c).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
            c
        });
        let mut font = b"%!PS-AdobeFont-1.0: X\n/FontName /X def currentfile eexec\n".to_vec();
        font.extend(secret);
        font
    }

    #[test]
    fn one_damaged_glyph() {
        // The width 100 and a line; 15 is no operator.
        let good = [139, 239, 13, 139, 22, 144, 6, 144, 7, 9, 14];
        let font = |glyphs: &[(&str, &[u8])]| {
            let mut private = b"/lenIV -1 def /CharStrings 9 dict dup begin ".to_vec();
            for (name, program) in glyphs {
                private.extend(format!("/{name} {} RD ", program.len()).as_bytes());
                private.extend(*program);
                private.extend(b" ND ");
            }
            private.extend(b"end");
            font_of(private)
        };
        let data = font(&[(".notdef", &good), ("A", &good), ("B", &[139, 239, 13, 15]), ("C", &good)]);
        let [a, b, c] = [1, 2, 3];
        for data in [data.clone(), convert(&data).unwrap().cff] {
            let font = crate::Font::parse(data.clone()).unwrap();
            assert_eq!([a, b, c].map(|g| font.advance(g)), [100, 0, 100]);
            assert!(font.outline(b).is_err() && font.outline(c).is_ok());
            let cff = crate::Cff::parse(font.table(b"CFF ").unwrap()).unwrap();
            assert!(cff.subset("X", 1000, &BTreeMap::from([(1, b)])).is_err());
            assert!(cff.subset("X", 1000, &BTreeMap::from([(1, c)])).is_ok());
            let outlines = crate::EmbeddedOutlines::parse(&data).unwrap().get(&[a, b, c]);
            assert_eq!(outlines.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, true]);
            let program = crate::EmbeddedProgram::parse(&data).unwrap();
            assert_eq!([a, b, c].map(|g| program.width(g).map(f64::round)), [Some(100.0), None, Some(100.0)]);
        }
        assert!(convert(&font(&[("A", &[15])])).is_err());
    }

    /// Each glyph is a small program that calls subroutines again and again.
    #[test]
    fn small_fonts_with_large_outlines() {
        let started = std::time::Instant::now();
        let call = |n: u8| [[139 + n, 10].repeat(30), vec![11]].concat();
        let lines = [[255, 0, 0, 0x7F, 0xFF, 255, 0xFF, 0xFF, 0x80, 1, 5].repeat(60), vec![11]].concat();
        let subrs = [lines, call(0), call(1)];
        let mut private = b"/lenIV -1 def /Subrs 3 array ".to_vec();
        for (i, subr) in subrs.iter().enumerate() {
            private.extend(format!("dup {i} {} RD ", subr.len()).as_bytes());
            private.extend(subr);
            private.extend(b" NP ");
        }
        private.extend(b"ND /CharStrings 300 dict dup begin ");
        for i in 0..300 {
            private.extend(format!("/g{i} 16 RD ").as_bytes());
            private.extend([139, 239, 13, 139, 22, 141, 10, 141, 10, 141, 10, 141, 10, 141, 10, 14]);
            private.extend(b" ND ");
        }
        private.extend(b"end");
        let Err(error) = convert(&font_of(private)) else { panic!("{:?}", started.elapsed()) };
        assert!(error.to_string().contains("too large"), "{error}");
        assert!(started.elapsed().as_secs() < 40, "{:?}", started.elapsed());
    }
}
