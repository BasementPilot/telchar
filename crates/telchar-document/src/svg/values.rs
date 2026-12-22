//! Numbers, lengths, colours, transformations and path data of SVG images.

use super::unsupported;
use crate::geometry::{Matrix, Rect};
use std::f64::consts::PI;
use telchar_fonts::color::GlyphColor;
use telchar_syntax::Result;

pub(super) type Point = (f64, f64);

/// Reads values one after the other.
pub(super) struct Scanner<'a> {
    pub(super) rest: &'a str,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Self { rest: text.trim() }
    }

    fn skip_spaces(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\n', '\r', '\u{C}']);
    }

    /// White space, and at most one comma.
    pub(super) fn skip_separator(&mut self) {
        self.skip_spaces();
        if let Some(rest) = self.rest.strip_prefix(',') {
            self.rest = rest;
            self.skip_spaces();
        }
    }

    /// A number as in path data: it ends where no further character fits.
    pub(super) fn number(&mut self) -> Option<f64> {
        let bytes = self.rest.as_bytes();
        let digits =
            |from: usize| bytes.get(from..).unwrap_or_default().iter().take_while(|b| b.is_ascii_digit()).count();
        let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let whole = digits(end);
        end += whole;
        let mut part = 0;
        if bytes.get(end) == Some(&b'.') {
            part = digits(end + 1);
            if whole + part > 0 {
                end += 1 + part;
            }
        }
        if whole + part == 0 {
            return None;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let exponent = digits(end + 1 + sign);
            if exponent > 0 {
                end += 1 + sign + exponent;
            }
        }
        let value: f64 = self.rest[..end].parse().ok()?;
        // Nothing that can be seen is larger.
        let value = value.is_finite().then(|| value.clamp(-1e9, 1e9))?;
        self.rest = &self.rest[end..];
        Some(value)
    }

    fn word(&mut self) -> &'a str {
        let end = self.rest.find(|c: char| !c.is_ascii_alphabetic() && c != '-' && c != '%').unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    pub(super) fn length(&mut self) -> Option<Length> {
        let value = self.number()?;
        let unit = self.word().to_ascii_lowercase();
        let unit = match unit.as_str() {
            "" | "px" => Unit::Px(1.0),
            "pt" => Unit::Px(4.0 / 3.0),
            "pc" => Unit::Px(16.0),
            "in" => Unit::Px(96.0),
            "cm" => Unit::Px(96.0 / 2.54),
            "mm" => Unit::Px(96.0 / 25.4),
            "q" => Unit::Px(96.0 / 101.6),
            "em" => Unit::Em(1.0),
            "ex" | "ch" => Unit::Em(0.5),
            "rem" => Unit::Rem,
            "%" => Unit::Percent,
            _ => return None,
        };
        Some(Length { value, unit })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Unit {
    /// So many pixels.
    Px(f64),
    /// So many times the size of the font.
    Em(f64),
    Rem,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Length {
    pub(super) value: f64,
    pub(super) unit: Unit,
}

impl Length {
    pub(super) fn px(value: f64) -> Self {
        Self { value, unit: Unit::Px(1.0) }
    }

    /// Without a relation to the size of the font, as others inherit it.
    pub(super) fn inherited(self, font_size: f64) -> Self {
        match self.unit {
            Unit::Em(factor) => Self::px(self.value * factor * font_size),
            _ => self,
        }
    }

    /// In user units; a percentage is a part of `whole`.
    pub(super) fn resolve(self, font_size: f64, whole: f64) -> f64 {
        self.value
            * match self.unit {
                Unit::Px(factor) => factor,
                Unit::Em(factor) => factor * font_size,
                Unit::Rem => 16.0,
                Unit::Percent => whole / 100.0,
            }
    }
}

/// A length that is the whole text. Functions are an error, since they may be
/// right.
pub(super) fn length(text: &str) -> Result<Option<Length>> {
    if text.contains('(') {
        return Err(unsupported(&format!("the value {text}")));
    }
    let mut scanner = Scanner::new(text);
    Ok(scanner.length().filter(|_| scanner.rest.is_empty()))
}

/// Numbers with spaces or commas between them; `None` if there is something else.
pub(super) fn numbers(text: &str) -> Option<Vec<f64>> {
    let mut scanner = Scanner::new(text);
    let mut out = Vec::new();
    while !scanner.rest.is_empty() {
        out.push(scanner.number()?);
        scanner.skip_separator();
    }
    Some(out)
}

pub(super) fn lengths(text: &str) -> Result<Option<Vec<Length>>> {
    if text.contains('(') {
        return Err(unsupported(&format!("the value {text}")));
    }
    let mut scanner = Scanner::new(text);
    let mut out = Vec::new();
    while !scanner.rest.is_empty() {
        let Some(length) = scanner.length() else { return Ok(None) };
        out.push(length);
        scanner.skip_separator();
    }
    Ok(Some(out))
}

/// A number from 0 to 1, or a percentage.
pub(super) fn opacity(text: &str) -> Option<f64> {
    let mut scanner = Scanner::new(text);
    let value = scanner.number()?;
    let value = if scanner.rest == "%" { value / 100.0 } else { value };
    matches!(scanner.rest, "" | "%").then_some(value.clamp(0.0, 1.0))
}

/// `name(arguments)`
pub(super) fn function<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = text.trim().strip_suffix(')')?;
    let (found, arguments) = rest.split_once('(')?;
    found.trim().eq_ignore_ascii_case(name).then_some(arguments)
}

/// The colours with names (CSS Color 4).
const NAMES: [(&str, u32); 148] = [
    ("aliceblue", 0x00F0_F8FF),
    ("antiquewhite", 0x00FA_EBD7),
    ("aqua", 0x0000_FFFF),
    ("aquamarine", 0x007F_FFD4),
    ("azure", 0x00F0_FFFF),
    ("beige", 0x00F5_F5DC),
    ("bisque", 0x00FF_E4C4),
    ("black", 0x0000_0000),
    ("blanchedalmond", 0x00FF_EBCD),
    ("blue", 0x0000_00FF),
    ("blueviolet", 0x008A_2BE2),
    ("brown", 0x00A5_2A2A),
    ("burlywood", 0x00DE_B887),
    ("cadetblue", 0x005F_9EA0),
    ("chartreuse", 0x007F_FF00),
    ("chocolate", 0x00D2_691E),
    ("coral", 0x00FF_7F50),
    ("cornflowerblue", 0x0064_95ED),
    ("cornsilk", 0x00FF_F8DC),
    ("crimson", 0x00DC_143C),
    ("cyan", 0x0000_FFFF),
    ("darkblue", 0x0000_008B),
    ("darkcyan", 0x0000_8B8B),
    ("darkgoldenrod", 0x00B8_860B),
    ("darkgray", 0x00A9_A9A9),
    ("darkgreen", 0x0000_6400),
    ("darkgrey", 0x00A9_A9A9),
    ("darkkhaki", 0x00BD_B76B),
    ("darkmagenta", 0x008B_008B),
    ("darkolivegreen", 0x0055_6B2F),
    ("darkorange", 0x00FF_8C00),
    ("darkorchid", 0x0099_32CC),
    ("darkred", 0x008B_0000),
    ("darksalmon", 0x00E9_967A),
    ("darkseagreen", 0x008F_BC8F),
    ("darkslateblue", 0x0048_3D8B),
    ("darkslategray", 0x002F_4F4F),
    ("darkslategrey", 0x002F_4F4F),
    ("darkturquoise", 0x0000_CED1),
    ("darkviolet", 0x0094_00D3),
    ("deeppink", 0x00FF_1493),
    ("deepskyblue", 0x0000_BFFF),
    ("dimgray", 0x0069_6969),
    ("dimgrey", 0x0069_6969),
    ("dodgerblue", 0x001E_90FF),
    ("firebrick", 0x00B2_2222),
    ("floralwhite", 0x00FF_FAF0),
    ("forestgreen", 0x0022_8B22),
    ("fuchsia", 0x00FF_00FF),
    ("gainsboro", 0x00DC_DCDC),
    ("ghostwhite", 0x00F8_F8FF),
    ("gold", 0x00FF_D700),
    ("goldenrod", 0x00DA_A520),
    ("gray", 0x0080_8080),
    ("green", 0x0000_8000),
    ("greenyellow", 0x00AD_FF2F),
    ("grey", 0x0080_8080),
    ("honeydew", 0x00F0_FFF0),
    ("hotpink", 0x00FF_69B4),
    ("indianred", 0x00CD_5C5C),
    ("indigo", 0x004B_0082),
    ("ivory", 0x00FF_FFF0),
    ("khaki", 0x00F0_E68C),
    ("lavender", 0x00E6_E6FA),
    ("lavenderblush", 0x00FF_F0F5),
    ("lawngreen", 0x007C_FC00),
    ("lemonchiffon", 0x00FF_FACD),
    ("lightblue", 0x00AD_D8E6),
    ("lightcoral", 0x00F0_8080),
    ("lightcyan", 0x00E0_FFFF),
    ("lightgoldenrodyellow", 0x00FA_FAD2),
    ("lightgray", 0x00D3_D3D3),
    ("lightgreen", 0x0090_EE90),
    ("lightgrey", 0x00D3_D3D3),
    ("lightpink", 0x00FF_B6C1),
    ("lightsalmon", 0x00FF_A07A),
    ("lightseagreen", 0x0020_B2AA),
    ("lightskyblue", 0x0087_CEFA),
    ("lightslategray", 0x0077_8899),
    ("lightslategrey", 0x0077_8899),
    ("lightsteelblue", 0x00B0_C4DE),
    ("lightyellow", 0x00FF_FFE0),
    ("lime", 0x0000_FF00),
    ("limegreen", 0x0032_CD32),
    ("linen", 0x00FA_F0E6),
    ("magenta", 0x00FF_00FF),
    ("maroon", 0x0080_0000),
    ("mediumaquamarine", 0x0066_CDAA),
    ("mediumblue", 0x0000_00CD),
    ("mediumorchid", 0x00BA_55D3),
    ("mediumpurple", 0x0093_70DB),
    ("mediumseagreen", 0x003C_B371),
    ("mediumslateblue", 0x007B_68EE),
    ("mediumspringgreen", 0x0000_FA9A),
    ("mediumturquoise", 0x0048_D1CC),
    ("mediumvioletred", 0x00C7_1585),
    ("midnightblue", 0x0019_1970),
    ("mintcream", 0x00F5_FFFA),
    ("mistyrose", 0x00FF_E4E1),
    ("moccasin", 0x00FF_E4B5),
    ("navajowhite", 0x00FF_DEAD),
    ("navy", 0x0000_0080),
    ("oldlace", 0x00FD_F5E6),
    ("olive", 0x0080_8000),
    ("olivedrab", 0x006B_8E23),
    ("orange", 0x00FF_A500),
    ("orangered", 0x00FF_4500),
    ("orchid", 0x00DA_70D6),
    ("palegoldenrod", 0x00EE_E8AA),
    ("palegreen", 0x0098_FB98),
    ("paleturquoise", 0x00AF_EEEE),
    ("palevioletred", 0x00DB_7093),
    ("papayawhip", 0x00FF_EFD5),
    ("peachpuff", 0x00FF_DAB9),
    ("peru", 0x00CD_853F),
    ("pink", 0x00FF_C0CB),
    ("plum", 0x00DD_A0DD),
    ("powderblue", 0x00B0_E0E6),
    ("purple", 0x0080_0080),
    ("rebeccapurple", 0x0066_3399),
    ("red", 0x00FF_0000),
    ("rosybrown", 0x00BC_8F8F),
    ("royalblue", 0x0041_69E1),
    ("saddlebrown", 0x008B_4513),
    ("salmon", 0x00FA_8072),
    ("sandybrown", 0x00F4_A460),
    ("seagreen", 0x002E_8B57),
    ("seashell", 0x00FF_F5EE),
    ("sienna", 0x00A0_522D),
    ("silver", 0x00C0_C0C0),
    ("skyblue", 0x0087_CEEB),
    ("slateblue", 0x006A_5ACD),
    ("slategray", 0x0070_8090),
    ("slategrey", 0x0070_8090),
    ("snow", 0x00FF_FAFA),
    ("springgreen", 0x0000_FF7F),
    ("steelblue", 0x0046_82B4),
    ("tan", 0x00D2_B48C),
    ("teal", 0x0000_8080),
    ("thistle", 0x00D8_BFD8),
    ("tomato", 0x00FF_6347),
    ("turquoise", 0x0040_E0D0),
    ("violet", 0x00EE_82EE),
    ("wheat", 0x00F5_DEB3),
    ("white", 0x00FF_FFFF),
    ("whitesmoke", 0x00F5_F5F5),
    ("yellow", 0x00FF_FF00),
    ("yellowgreen", 0x009A_CD32),
];

const BLACK: GlyphColor = GlyphColor { rgb: Some([0; 3]), alpha: 1.0 };

/// A colour of CSS. `None` if it is wrong, which CSS ignores.
pub(super) fn color(text: &str) -> Result<Option<GlyphColor>> {
    let mut text = text.trim().to_ascii_lowercase();
    // The first colour is the one for light backgrounds.
    for _ in 0..8 {
        let Some(arguments) = function(&text, "light-dark") else { break };
        text = split_list(arguments).first().copied().unwrap_or_default().to_owned();
    }
    if let Some(digits) = text.strip_prefix('#') {
        return Ok(hex_color(digits));
    }
    if text == "transparent" {
        return Ok(Some(GlyphColor { alpha: 0.0, ..BLACK }));
    }
    if let Ok(found) = NAMES.binary_search_by(|(name, _)| (*name).cmp(text.as_str())) {
        let [_, r, g, b] = NAMES[found].1.to_be_bytes();
        return Ok(Some(GlyphColor { rgb: Some([r, g, b]), alpha: 1.0 }));
    }
    if let Some(arguments) = function(&text, "rgb").or_else(|| function(&text, "rgba")) {
        return Ok(rgb_color(arguments));
    }
    if let Some(arguments) = function(&text, "hsl").or_else(|| function(&text, "hsla")) {
        return Ok(hsl_color(arguments));
    }
    if text.contains('(') {
        return Err(unsupported(&format!("the colour {text}")));
    }
    Ok(None)
}

fn hex_color(digits: &str) -> Option<GlyphColor> {
    let values = digits.chars().map(|c| c.to_digit(16).map(|v| v as u8)).collect::<Option<Vec<u8>>>()?;
    let pairs: Vec<u8> = match values.len() {
        3 | 4 => values.iter().map(|v| v * 17).collect(),
        6 | 8 => values.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect(),
        _ => return None,
    };
    let alpha = pairs.get(3).map_or(1.0, |alpha| f64::from(*alpha) / 255.0);
    Some(GlyphColor { rgb: Some([pairs[0], pairs[1], pairs[2]]), alpha })
}

/// The arguments of a function for a colour: three values, and the opacity.
fn parts(arguments: &str) -> Option<([(f64, String); 3], f64)> {
    let cleaned = arguments.replace(['/', ','], " ");
    let mut values = Vec::new();
    for part in cleaned.split_whitespace() {
        let mut scanner = Scanner::new(part);
        let value = if part == "none" { 0.0 } else { scanner.number()? };
        values.push((value, if part == "none" { String::new() } else { scanner.rest.to_owned() }));
    }
    let alpha = match values.get(3) {
        None => 1.0,
        Some((value, unit)) if unit.is_empty() => *value,
        Some((value, unit)) if unit == "%" => value / 100.0,
        _ => return None,
    };
    values.truncate(4);
    values.truncate(3);
    Some((values.try_into().ok()?, alpha.clamp(0.0, 1.0)))
}

fn rgb_color(arguments: &str) -> Option<GlyphColor> {
    let (values, alpha) = parts(arguments)?;
    let mut rgb = [0; 3];
    for (out, (value, unit)) in rgb.iter_mut().zip(&values) {
        let value = match unit.as_str() {
            "" => *value,
            "%" => value * 2.55,
            _ => return None,
        };
        *out = value.round().clamp(0.0, 255.0) as u8;
    }
    Some(GlyphColor { rgb: Some(rgb), alpha })
}

fn hsl_color(arguments: &str) -> Option<GlyphColor> {
    let ([(hue, unit), (saturation, _), (lightness, _)], alpha) = parts(arguments)?;
    let hue = match unit.as_str() {
        "" | "deg" => hue,
        "rad" => hue.to_degrees(),
        "grad" => hue * 0.9,
        "turn" => hue * 360.0,
        _ => return None,
    };
    let (s, l) = ((saturation / 100.0).clamp(0.0, 1.0), (lightness / 100.0).clamp(0.0, 1.0));
    let channel = |n: f64| {
        let k = (n + hue / 30.0).rem_euclid(12.0);
        let value = l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (value * 255.0).round() as u8
    };
    Some(GlyphColor { rgb: Some([channel(0.0), channel(8.0), channel(4.0)]), alpha })
}

/// The parts of a list with commas that are not within parentheses or quotes.
pub(super) fn split_list(text: &str) -> Vec<&str> {
    split_outside(text, ',').into_iter().map(str::trim).collect()
}

pub(super) fn split_outside(text: &str, separator: char) -> Vec<&str> {
    let (mut out, mut start, mut depth, mut quote) = (Vec::new(), 0, 0i32, None);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            _ if c == separator && depth <= 0 => {
                out.push(&text[start..at]);
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

/// The words and functions of a value, with their arguments. White space
/// between them can be missing after a parenthesis.
pub(super) fn split_words(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut depth, mut quote) = (Vec::new(), 0, 0i32, None);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth <= 0 {
                    out.push(&text[start..=at]);
                    start = at + 1;
                }
            }
            _ if c.is_whitespace() && depth <= 0 => {
                out.push(&text[start..at]);
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out.into_iter().map(str::trim).filter(|word| !word.is_empty()).collect()
}

/// An angle in degrees.
pub(super) fn angle(text: &str) -> Option<f64> {
    let mut scanner = Scanner::new(text);
    let value = scanner.number()?;
    match scanner.rest.trim().to_ascii_lowercase().as_str() {
        "" | "deg" => Some(value),
        "rad" => Some(value.to_degrees()),
        "grad" => Some(value * 0.9),
        "turn" => Some(value * 360.0),
        _ => None,
    }
}

/// A list of transformations, of which the last one is applied first.
/// Percentages are parts of `size`. `None` if it is wrong.
pub(super) fn transform(text: &str, font_size: f64, size: Point) -> Result<Option<Matrix>> {
    let mut all = Matrix::IDENTITY;
    let mut rest = text.trim();
    if rest == "none" {
        return Ok(Some(all));
    }
    while !rest.is_empty() {
        let Some((call, after)) = rest.split_once(')') else { return Ok(None) };
        rest = after.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        let Some((name, arguments)) = call.split_once('(') else { return Ok(None) };
        let name = name.trim().to_ascii_lowercase();
        if name.ends_with("3d") || name.ends_with('z') || name == "perspective" {
            return Err(unsupported(&format!("the transformation {name}")));
        }
        let mut values = Vec::new();
        for (i, part) in arguments.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).enumerate()
        {
            // Numbers without a space, such as `1-2`, are several.
            let mut scanner = Scanner::new(part);
            while !scanner.rest.is_empty() {
                let before = scanner.rest;
                if name.starts_with("translate") {
                    let Some(length) = scanner.length() else { return Ok(None) };
                    values
                        .push(length.resolve(font_size, if i == 0 && name != "translatey" { size.0 } else { size.1 }));
                } else if name.starts_with("rotate") || name.starts_with("skew") {
                    let Some(value) = scanner.number() else { return Ok(None) };
                    let unit = scanner.word();
                    let Some(value) = angle(&format!("{value}{unit}")) else { return Ok(None) };
                    values.push(value);
                } else {
                    let Some(value) = scanner.number() else { return Ok(None) };
                    values.push(value);
                }
                if scanner.rest.len() == before.len() {
                    return Ok(None);
                }
            }
        }
        let matrix = |a, b, c, d, e, f| Matrix { a, b, c, d, e, f };
        let next = match (name.as_str(), values.as_slice()) {
            ("matrix", &[a, b, c, d, e, f]) => matrix(a, b, c, d, e, f),
            ("translate", &[x]) | ("translatex", &[x]) => Matrix::translate(x, 0.0),
            ("translate", &[x, y]) => Matrix::translate(x, y),
            ("translatey", &[y]) => Matrix::translate(0.0, y),
            ("scale", &[s]) => Matrix::scale(s, s),
            ("scale", &[x, y]) => Matrix::scale(x, y),
            ("scalex", &[x]) => Matrix::scale(x, 1.0),
            ("scaley", &[y]) => Matrix::scale(1.0, y),
            ("rotate", &[degrees]) => Matrix::rotate(degrees.to_radians()),
            ("rotate", &[degrees, x, y]) => {
                Matrix::translate(-x, -y).then(&Matrix::rotate(degrees.to_radians())).then(&Matrix::translate(x, y))
            }
            ("skewx", &[degrees]) => matrix(1.0, 0.0, degrees.to_radians().tan(), 1.0, 0.0, 0.0),
            ("skewy", &[degrees]) => matrix(1.0, degrees.to_radians().tan(), 0.0, 1.0, 0.0, 0.0),
            ("skew", &[x, y]) => matrix(1.0, y.to_radians().tan(), x.to_radians().tan(), 1.0, 0.0, 0.0),
            _ => return Ok(None),
        };
        all = next.then(&all);
    }
    Ok(Some(all))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    /// A curve that is not the last one of an arc.
    Arc(Point, Point, Point),
    Close,
}

impl Step {
    pub(super) fn transformed(self, m: &Matrix) -> Self {
        let map = |p: Point| m.apply(p.0, p.1);
        match self {
            Self::Move(p) => Self::Move(map(p)),
            Self::Line(p) => Self::Line(map(p)),
            Self::Curve(a, b, c) => Self::Curve(map(a), map(b), map(c)),
            Self::Arc(a, b, c) => Self::Arc(map(a), map(b), map(c)),
            Self::Close => Self::Close,
        }
    }
}

/// Path data (SVG 1.1, 8.3). After an error, what was read so far is shown.
pub(super) fn path(data: &str) -> Vec<Step> {
    let mut out = Vec::new();
    let _ = read_path(&mut Scanner::new(data), &mut out);
    out
}

fn read_path(s: &mut Scanner<'_>, out: &mut Vec<Step>) -> Option<()> {
    let (mut at, mut start) = ((0.0, 0.0), (0.0, 0.0));
    let mut command = None;
    // The last control point, for the smooth curves.
    let (mut cubic, mut quadratic) = (None::<Point>, None::<Point>);
    let mut is_closed = false;
    loop {
        s.skip_spaces();
        let first = s.rest.chars().next()?;
        let mut is_repeated = false;
        if first.is_ascii_alphabetic() {
            s.rest = &s.rest[1..];
            command = Some(first);
        } else {
            is_repeated = true;
            s.skip_separator();
        }
        let mut letter = command?;
        if is_repeated {
            letter = match letter {
                'M' => 'L',
                'm' => 'l',
                'z' | 'Z' => return None,
                _ => letter,
            };
        }
        if out.is_empty() && !matches!(letter, 'M' | 'm') {
            return None;
        }
        let relative = letter.is_ascii_lowercase();
        let base = if relative { at } else { (0.0, 0.0) };
        let mut value = || {
            s.skip_separator();
            s.number()
        };
        if is_closed && !matches!(letter, 'M' | 'm' | 'z' | 'Z') {
            out.push(Step::Move(at));
        }
        is_closed = false;
        let (mut next_cubic, mut next_quadratic) = (None, None);
        let reflected = |control: Option<Point>| control.map_or(at, |c| (2.0 * at.0 - c.0, 2.0 * at.1 - c.1));
        match letter.to_ascii_uppercase() {
            'M' => {
                at = (base.0 + value()?, base.1 + value()?);
                start = at;
                out.push(Step::Move(at));
            }
            'L' => {
                at = (base.0 + value()?, base.1 + value()?);
                out.push(Step::Line(at));
            }
            'H' => {
                at.0 = base.0 + value()?;
                out.push(Step::Line(at));
            }
            'V' => {
                at.1 = base.1 + value()?;
                out.push(Step::Line(at));
            }
            'Z' => {
                if !matches!(out.last(), Some(Step::Close)) {
                    out.push(Step::Close);
                }
                at = start;
                is_closed = true;
            }
            letter @ ('C' | 'S') => {
                let first = if letter == 'C' { (base.0 + value()?, base.1 + value()?) } else { reflected(cubic) };
                let second = (base.0 + value()?, base.1 + value()?);
                at = (base.0 + value()?, base.1 + value()?);
                next_cubic = Some(second);
                out.push(Step::Curve(first, second, at));
            }
            letter @ ('Q' | 'T') => {
                let control = if letter == 'Q' { (base.0 + value()?, base.1 + value()?) } else { reflected(quadratic) };
                let end = (base.0 + value()?, base.1 + value()?);
                next_quadratic = Some(control);
                let towards = |p: Point| (p.0 + (control.0 - p.0) * 2.0 / 3.0, p.1 + (control.1 - p.1) * 2.0 / 3.0);
                out.push(Step::Curve(towards(at), towards(end), end));
                at = end;
            }
            'A' => {
                let (rx, ry, turn) = (value()?, value()?, value()?);
                let mut flag = || {
                    s.skip_separator();
                    let flag = s.rest.chars().next().filter(|c| matches!(c, '0' | '1'))?;
                    s.rest = &s.rest[1..];
                    Some(flag == '1')
                };
                let (large, sweep) = (flag()?, flag()?);
                s.skip_separator();
                let x = base.0 + s.number()?;
                s.skip_separator();
                let end = (x, base.1 + s.number()?);
                arc(at, end, (rx.abs(), ry.abs()), turn.to_radians(), large, sweep, out);
                at = end;
            }
            _ => return None,
        }
        (cubic, quadratic) = (next_cubic, next_quadratic);
    }
}

/// An elliptical arc as curves (SVG 1.1, F.6).
fn arc(from: Point, to: Point, (mut rx, mut ry): Point, turn: f64, large: bool, sweep: bool, out: &mut Vec<Step>) {
    if from == to {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        out.push(Step::Line(to));
        return;
    }
    let (sin, cos) = turn.sin_cos();
    let (dx, dy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let (x, y) = (cos * dx + sin * dy, cos * dy - sin * dx);
    let size = (x / rx).hypot(y / ry);
    if size > 1.0 {
        (rx, ry) = (rx * size, ry * size);
    }
    if !(rx.is_finite() && ry.is_finite() && rx > 0.0 && ry > 0.0) {
        out.push(Step::Line(to));
        return;
    }
    let (a, b) = ((rx * y).powi(2), (ry * x).powi(2));
    let factor = (((rx * ry).powi(2) - a - b).max(0.0) / (a + b)).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx, cy) = (factor * rx * y / ry, -factor * ry * x / rx);
    let center = (cos * cx - sin * cy + (from.0 + to.0) / 2.0, sin * cx + cos * cy + (from.1 + to.1) / 2.0);
    let start = ((y - cy) / ry).atan2((x - cx) / rx);
    let mut extent = ((-y - cy) / ry).atan2((-x - cx) / rx) - start;
    if sweep && extent < 0.0 {
        extent += 2.0 * PI;
    } else if !sweep && extent > 0.0 {
        extent -= 2.0 * PI;
    }
    let matrix = Matrix { a: rx * cos, b: rx * sin, c: -ry * sin, d: ry * cos, e: center.0, f: center.1 };
    let count = (extent.abs() / (PI / 2.0) - 1e-9).ceil().max(1.0);
    let step = extent / count;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    for i in 0..count as usize {
        let (a0, a1) = (start + step * i as f64, start + step * (i + 1) as f64);
        let first = matrix.apply(a0.cos() - reach * a0.sin(), a0.sin() + reach * a0.cos());
        let second = matrix.apply(a1.cos() + reach * a1.sin(), a1.sin() - reach * a1.cos());
        out.push(if i + 1 == count as usize {
            Step::Curve(first, second, to)
        } else {
            Step::Arc(first, second, matrix.apply(a1.cos(), a1.sin()))
        });
    }
}

/// An ellipse as `circle` and `ellipse` draw it: clockwise from the right.
pub(super) fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<Step> {
    let mut out = vec![Step::Move((cx + rx, cy))];
    for (from, to) in [((1.0, 0.0), (-1.0, 0.0)), ((-1.0, 0.0), (1.0, 0.0))] {
        let place = |p: Point| (cx + rx * p.0, cy + ry * p.1);
        arc(place(from), place(to), (rx, ry), 0.0, false, true, &mut out);
    }
    out.push(Step::Close);
    out
}

pub(super) fn rectangle(x: f64, y: f64, width: f64, height: f64, (rx, ry): Point) -> Vec<Step> {
    let (right, bottom) = (x + width, y + height);
    if rx <= 0.0 || ry <= 0.0 {
        return vec![
            Step::Move((x, y)),
            Step::Line((right, y)),
            Step::Line((right, bottom)),
            Step::Line((x, bottom)),
            Step::Close,
        ];
    }
    let mut out = vec![Step::Move((x + rx, y))];
    let mut corner = |from: Point, to: Point| {
        out.push(Step::Line(from));
        arc(from, to, (rx, ry), 0.0, false, true, &mut out);
    };
    corner((right - rx, y), (right, y + ry));
    corner((right, bottom - ry), (right - rx, bottom));
    corner((x + rx, bottom), (x, bottom - ry));
    corner((x, y + ry), (x + rx, y));
    out.push(Step::Close);
    out
}

/// The exact rectangle around a path, with no size if it is a point.
pub(super) fn bounds(steps: &[Step]) -> Option<Rect> {
    let mut area: Option<Rect> = None;
    let mut add = |(x, y): Point| {
        area = Some(area.map_or(Rect { llx: x, lly: y, urx: x, ury: y }, |r| Rect {
            llx: r.llx.min(x),
            lly: r.lly.min(y),
            urx: r.urx.max(x),
            ury: r.ury.max(y),
        }));
    };
    let mut at = (0.0, 0.0);
    for (i, step) in steps.iter().enumerate() {
        match *step {
            // Nothing is there, but perhaps a marker.
            Step::Move(_) if matches!(steps.get(i + 1), None | Some(Step::Move(_))) => {}
            Step::Move(p) | Step::Line(p) => {
                add(p);
                at = p;
            }
            Step::Curve(p, q, end) | Step::Arc(p, q, end) => {
                add(end);
                let place = |t: f64| {
                    let u = 1.0 - t;
                    let mix = |a: f64, b: f64, c: f64, d: f64| {
                        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                    };
                    (mix(at.0, p.0, q.0, end.0), mix(at.1, p.1, q.1, end.1))
                };
                for [a, b, c, d] in [[at.0, p.0, q.0, end.0], [at.1, p.1, q.1, end.1]] {
                    // Where the derivative is 0.
                    let (k0, k1, k2) = (b - a, 2.0 * (a - 2.0 * b + c), d - a + 3.0 * (b - c));
                    let root = (k1 * k1 - 4.0 * k2 * k0).sqrt();
                    for t in [(-k1 + root) / (2.0 * k2), (-k1 - root) / (2.0 * k2), -k0 / k1] {
                        if t > 0.0 && t < 1.0 {
                            let (x, y) = place(t);
                            // Only what this derivative is about can be outside.
                            add((x, y));
                        }
                    }
                }
                at = end;
            }
            Step::Close => {}
        }
    }
    area
}

/// The length of a path, and where its places are.
pub(super) struct Track {
    /// Points of straight lines with the length until there.
    points: Vec<(Point, f64)>,
}

impl Track {
    pub(super) fn new(steps: &[Step]) -> Self {
        /// Straight lines for a curve.
        const PARTS: u32 = 48;
        let mut points: Vec<(Point, f64)> = Vec::new();
        let (mut at, mut start, mut length) = ((0.0, 0.0), (0.0, 0.0), 0.0);
        for step in steps {
            let from = at;
            let mut line = |to: Point| {
                length += (to.0 - at.0).hypot(to.1 - at.1);
                points.push((to, length));
                at = to;
            };
            match *step {
                Step::Move(p) => {
                    points.push((p, length));
                    (at, start) = (p, p);
                }
                Step::Line(p) => line(p),
                Step::Close => line(start),
                Step::Curve(p, q, end) | Step::Arc(p, q, end) => {
                    for i in 1..=PARTS {
                        let t = f64::from(i) / f64::from(PARTS);
                        let u = 1.0 - t;
                        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        line((a * from.0 + b * p.0 + c * q.0 + d * end.0, a * from.1 + b * p.1 + c * q.1 + d * end.1));
                    }
                }
            }
        }
        Self { points }
    }

    pub(super) fn length(&self) -> f64 {
        self.points.last().map_or(0.0, |point| point.1)
    }

    /// The point after a length, and the direction there in radians.
    pub(super) fn place(&self, at: f64) -> Option<(Point, f64)> {
        if at < 0.0 || at > self.length() {
            return None;
        }
        let i = self.points.partition_point(|point| point.1 < at).max(1);
        // Where a part begins elsewhere, both have the same length.
        let i = (i..self.points.len())
            .find(|i| self.points[*i].1 > self.points[i - 1].1)
            .or_else(|| (1..i.min(self.points.len())).rev().find(|i| self.points[*i].1 > self.points[i - 1].1))?;
        let ((from, before), (to, after)) = (self.points[i - 1], self.points[i]);
        let t = (at - before) / (after - before);
        let place = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        Some((place, (to.1 - from.1).atan2(to.0 - from.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_without_spaces() {
        assert_eq!(numbers("1.5.5-2e1,3 , +4."), Some(vec![1.5, 0.5, -20.0, 3.0, 4.0]));
        assert_eq!(numbers("1 a"), None);
        // An "e" without digits belongs to a unit.
        assert_eq!(length("2em").unwrap().unwrap().resolve(10.0, 0.0), 20.0);
        assert_eq!(length("1in").unwrap().unwrap().resolve(10.0, 0.0), 96.0);
        assert_eq!(length("50%").unwrap().unwrap().resolve(10.0, 300.0), 150.0);
        assert!(length("5 5").unwrap().is_none() && length("calc(1px)").is_err());
    }

    #[test]
    fn colors() {
        let of = |text: &str| color(text).unwrap().map(|c| (c.rgb.unwrap(), (c.alpha * 100.0).round()));
        assert!(NAMES.is_sorted());
        for (text, rgb, alpha) in [
            ("Red", [255, 0, 0], 100.0),
            ("rebeccapurple", [0x66, 0x33, 0x99], 100.0),
            ("#1af", [0x11, 0xAA, 0xFF], 100.0),
            ("#11223380", [0x11, 0x22, 0x33], 50.0),
            ("rgb(10%, 20%, 300%)", [26, 51, 255], 100.0),
            ("rgb(1 2 3 / 40%)", [1, 2, 3], 40.0),
            ("rgba(1,2,3,.5)", [1, 2, 3], 50.0),
            ("light-dark(light-dark(red, blue), blue)", [255, 0, 0], 100.0),
            ("hsl(120, 100%, 25%)", [0, 128, 0], 100.0),
            ("hsl(-0.5turn 100% 50%)", [0, 255, 255], 100.0),
            ("light-dark(#ffffff, rgb(0, 0, 0))", [255, 255, 255], 100.0),
            ("transparent", [0, 0, 0], 0.0),
        ] {
            assert_eq!(of(text), Some((rgb, alpha)), "{text}");
        }
        assert!(of("nothing").is_none() && of("#12345").is_none() && color("lab(1 2 3)").is_err());
    }

    #[test]
    fn transformations() {
        let of = |text: &str| transform(text, 16.0, (200.0, 100.0)).unwrap().map(|m| m.apply(1.0, 2.0));
        let near = |text: &str, (x, y): Point| {
            let found = of(text).unwrap();
            assert!((found.0 - x).abs() < 1e-9 && (found.1 - y).abs() < 1e-9, "{text}: {found:?}");
        };
        near("translate(10) scale(2,3)", (12.0, 6.0));
        near("scale(2)translate(10,-1)", (22.0, 2.0));
        near("rotate(90)", (-2.0, 1.0));
        near("rotate(90 1 1)", (0.0, 1.0));
        near("matrix(1 0 0 1 5-5)", (6.0, -3.0));
        near("skewX(45)", (3.0, 2.0));
        near("translate(50%, 1em)", (101.0, 18.0));
        near("rotate(0.25turn)", (-2.0, 1.0));
        assert!(of("scale(1,2,3)").is_none() && of("wrong").is_none());
        assert!(transform("rotate3d(1,1,1,5deg)", 1.0, (1.0, 1.0)).is_err());
    }

    #[test]
    fn path_commands() {
        use Step::{Close, Line, Move};
        assert_eq!(
            path("m1 1 2 0v3H0z"),
            [Move((1.0, 1.0)), Line((3.0, 1.0)), Line((3.0, 4.0)), Line((0.0, 4.0)), Close]
        );
        // After the end of a subpath, the next one begins where that began.
        assert_eq!(path("M1 1h2zl1 1")[3..], [Move((1.0, 1.0)), Line((2.0, 2.0))]);
        // What is before an error is shown.
        assert_eq!(path("M1 1L2 2L3"), [Move((1.0, 1.0)), Line((2.0, 2.0))]);
        assert!(path("L1 1").is_empty() && path("").is_empty());
        // The control point is reflected.
        let smooth = path("M0 0C0 1 1 1 1 0S2 -1 2 0");
        assert_eq!(smooth[2], Step::Curve((1.0, -1.0), (2.0, -1.0), (2.0, 0.0)));
        let smooth = path("M0 0Q1 3 2 0T4 0");
        let Step::Curve(first, ..) = smooth[2] else { panic!() };
        assert!((first.0 - (2.0 + 2.0 / 3.0)).abs() < 1e-9 && (first.1 + 2.0).abs() < 1e-9);
    }

    #[test]
    fn arcs() {
        // Flags need no space after them.
        let half = path("M0 0a5 5 0 0110 0");
        let area = bounds(&half).unwrap();
        assert!((area.lly + 5.0).abs() < 2e-3 && area.ury.abs() < 1e-9 && area.urx == 10.0, "{area:?}");
        // Radii that are too small grow.
        let area = bounds(&path("M0 0A1 1 0 0 0 10 0")).unwrap();
        assert!((area.ury - 5.0).abs() < 2e-3);
        assert_eq!(path("M0 0A0 5 0 0 0 10 0")[1], Step::Line((10.0, 0.0)));
    }

    #[test]
    fn places_on_a_path() {
        let track = Track::new(&path("M0 0H10M20 0V10"));
        assert_eq!(track.length(), 20.0);
        assert_eq!(track.place(5.0), Some(((5.0, 0.0), 0.0)));
        assert_eq!(track.place(15.0), Some(((20.0, 5.0), PI / 2.0)));
        assert_eq!(track.place(20.0), Some(((20.0, 10.0), PI / 2.0)));
        assert!(track.place(20.1).is_none() && Track::new(&[]).place(0.0).is_none());
        assert!((Track::new(&ellipse(0.0, 0.0, 10.0, 10.0)).length() - 20.0 * PI).abs() < 0.05);
    }

    #[test]
    fn exact_bounds() {
        let area = bounds(&path("M0 0C0 4 4 4 4 0")).unwrap();
        assert_eq!((area.llx, area.lly, area.urx, area.ury), (0.0, 0.0, 4.0, 3.0));
        let circle = bounds(&ellipse(10.0, 20.0, 3.0, 4.0)).unwrap();
        assert!((circle.width() - 6.0).abs() < 1e-3 && (circle.height() - 8.0).abs() < 3e-3);
        assert!(bounds(&[]).is_none());
    }

    #[test]
    fn arcs_with_tiny_radii() {
        // Radii that are too small become as large as necessary (SVG 1.1, F.6.6).
        let area = |radius: &str| bounds(&path(&format!("M0 0A{radius} {radius} 0 0 1 10 0"))).unwrap();
        let (tiny, small) = (area("1e-200"), area("1"));
        assert!((tiny.lly - small.lly).abs() < 1e-9 && (small.lly + 5.0).abs() < 1e-9, "{tiny:?} {small:?}");
    }

    #[test]
    fn words_and_functions() {
        assert_eq!(split_words(" a(1 (2)\n3)b('x)') \t c"), ["a(1 (2)\n3)", "b('x)')", "c"]);
    }
}
