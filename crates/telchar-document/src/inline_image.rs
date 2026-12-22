//! Inline images (ISO 32000-2 8.9.7): small images inside of a content
//! stream. Reading finds the end of the data and replaces abbreviations;
//! writing uses the abbreviations.

use crate::color::NamedColorSpace;
use crate::content::{ContentBuilder, Operation, operator_arity};
use crate::geometry::Matrix;
use crate::graphics::RenderingIntent;
use crate::image::{ImageSource, decode_array, image_streams, stencil_stream};
use crate::reader::Document;
use crate::tags::Push;
use telchar_file::Version;
use telchar_images::{ColorSpace as Samples, StencilMask};
use telchar_syntax::chars::is_whitespace;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, Item, Name, Object, Parser, ParserOptions, PdfString, Result, Stream,
};

/// Table 91. `Intent` has no abbreviation.
const KEYS: [(&str, &str); 11] = [
    ("BPC", "BitsPerComponent"),
    ("CS", "ColorSpace"),
    ("D", "Decode"),
    ("DP", "DecodeParms"),
    ("F", "Filter"),
    ("H", "Height"),
    ("IM", "ImageMask"),
    ("Intent", "Intent"),
    ("I", "Interpolate"),
    ("L", "Length"),
    ("W", "Width"),
];

/// Table 92, colour spaces.
const SPACES: [(&str, &str); 4] = [("G", "DeviceGray"), ("RGB", "DeviceRGB"), ("CMYK", "DeviceCMYK"), ("I", "Indexed")];

/// Table 92, filters.
const FILTERS: [(&str, &str); 7] = [
    ("AHx", "ASCIIHexDecode"),
    ("A85", "ASCII85Decode"),
    ("LZW", "LZWDecode"),
    ("Fl", "FlateDecode"),
    ("RL", "RunLengthDecode"),
    ("CCF", "CCITTFaxDecode"),
    ("DCT", "DCTDecode"),
];

/// The longest data that the standard recommends.
const MAX_DATA: usize = 4096;

/// How far the content after a possible end of an image is examined.
const LOOKAHEAD: usize = 512;

/// What the images before in the same content have shown: whether no operations
/// follow any `EI` in the rest of it, so that it is not searched again for each
/// image. The second one is for places where unknown operators are permitted.
#[derive(Default)]
pub(crate) struct Searched([bool; 2]);

fn err(position: usize, message: impl Into<String>) -> Error {
    Error::at(ErrorKind::InvalidContent, position, message.into())
}

/// Replaces a name, or the names in an array, by the full names.
fn expand(value: Object, table: &[(&'static str, &'static str)]) -> Object {
    match value {
        Object::Name(name) => match table.iter().find(|(short, _)| name == **short) {
            Some((_, full)) => Object::name(full),
            None => Object::Name(name),
        },
        Object::Array(items) => Object::Array(
            items.into_iter().map(|o| if matches!(o, Object::Name(_)) { expand(o, table) } else { o }).collect(),
        ),
        other => other,
    }
}

/// The entries between `BI` and `ID`, under their full names. Others are
/// ignored, as the standard says.
fn entries(operands: Vec<Object>, position: usize) -> Result<Dictionary> {
    let mut dict = Dictionary::new();
    if !operands.len().is_multiple_of(2) {
        return Err(err(position, "an inline image needs pairs of keys and values (8.9.7)"));
    }
    let mut operands = operands.into_iter();
    while let (Some(key), Some(value)) = (operands.next(), operands.next()) {
        let Object::Name(key) = key else {
            return Err(err(position, "the keys of an inline image shall be names (8.9.7)"));
        };
        let Some((_, full)) = KEYS.iter().find(|(short, full)| key == **short || key == **full) else { continue };
        if dict.contains_key(full) {
            return Err(err(position, format!("the inline image has {full} twice")));
        }
        let value = match *full {
            "ColorSpace" => expand(value, &SPACES),
            "Filter" => expand(value, &FILTERS),
            _ => value,
        };
        dict.set(full, value);
    }
    Ok(dict)
}

/// The name of the first filter that decodes the data.
fn first_filter(dict: &Dictionary) -> Option<&Name> {
    match dict.get("Filter") {
        Some(Object::Array(items)) => items.first().and_then(Object::as_name),
        other => other.and_then(Object::as_name),
    }
}

fn is_ascii_filter(dict: &Dictionary) -> bool {
    first_filter(dict).is_some_and(|n| *n == "ASCIIHexDecode" || *n == "ASCII85Decode")
}

/// The length of the data if it follows from the entries: without filters,
/// and with a colour space that does not depend on resources.
fn plain_length(dict: &Dictionary) -> Option<usize> {
    let filtered = match dict.get("Filter") {
        None | Some(Object::Null) => false,
        Some(Object::Array(items)) => !items.is_empty(),
        Some(_) => true,
    };
    if filtered {
        return None;
    }
    let number = |key: &str| dict.get_integer(key).and_then(|v| usize::try_from(v).ok());
    let bits = if dict.get("ImageMask") == Some(&Object::Boolean(true)) {
        1
    } else {
        let family = match dict.get("ColorSpace")? {
            Object::Array(items) => items.first()?.as_name()?,
            other => other.as_name()?,
        };
        let components = match family.as_bytes() {
            b"DeviceGray" | b"Indexed" => 1,
            b"DeviceRGB" => 3,
            b"DeviceCMYK" => 4,
            _ => return None,
        };
        number("BitsPerComponent").filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16))? * components
    };
    number("Width")?.checked_mul(bits)?.div_ceil(8).checked_mul(number("Height")?)
}

/// The position after `EI`, if it stands at `at`, also after white-space.
fn end_operator(input: &[u8], mut at: usize) -> Option<usize> {
    while input.get(at).is_some_and(|b| is_whitespace(*b)) {
        at += 1;
    }
    let is_end = input.get(at..at + 2) == Some(b"EI") && input.get(at + 2).is_none_or(|b| !is_regular(*b));
    is_end.then_some(at + 2)
}

fn is_regular(b: u8) -> bool {
    !is_whitespace(b) && !matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

/// Whether operations follow, so that the `EI` before them is not a part of
/// the image data. `compatible`: unknown operators are permitted.
fn operations_follow(input: &[u8], at: usize, compatible: bool) -> bool {
    let window = &input[at..input.len().min(at + LOOKAHEAD)];
    let whole = at + window.len() == input.len();
    let mut parser = Parser::with_options(window, ParserOptions { max_depth: 64, allow_references: false });
    let (mut operands, mut found) = (0, 0);
    loop {
        match parser.parse_item() {
            Ok(Some(Item::Object(_))) => operands += 1,
            Ok(Some(Item::Keyword(keyword, start))) => {
                // The window may end within an operator.
                if !whole && start + keyword.len() == window.len() {
                    return true;
                }
                let known = match operator_arity(keyword) {
                    Some(Some(n)) => n == operands,
                    Some(None) => true,
                    None => compatible && keyword.iter().all(u8::is_ascii_graphic),
                };
                if !known {
                    return false;
                }
                // Entries of another image follow. They are no operands.
                if keyword == b"BI" {
                    return true;
                }
                (operands, found) = (0, found + 1);
                if found == 5 {
                    return true;
                }
            }
            Ok(None) => return !whole || operands == 0,
            // An operand may be cut off.
            Err(_) => return !whole && found > 0,
        }
    }
}

/// Reads an inline image. The parser is behind `BI`, which is at `position`.
pub(crate) fn read(
    parser: &mut Parser<'_>,
    position: usize,
    compatible: bool,
    searched: &mut Searched,
) -> Result<Operation> {
    let input = parser.input();
    let mut operands = Vec::new();
    let (dict, mut start) = loop {
        match parser.parse_item()? {
            None => return Err(err(position, "BI without matching ID (8.9.7)")),
            Some(Item::Object(o)) => operands.push(o),
            // The data of ASCII filters may follow without a space.
            Some(Item::Keyword(keyword, at)) if keyword.starts_with(b"ID") => {
                let dict = entries(std::mem::take(&mut operands), position)?;
                if keyword.len() > 2 && !is_ascii_filter(&dict) {
                    return Err(err(at, "ID shall be followed by a white-space character (8.9.7)"));
                }
                break (dict, at + 2);
            }
            Some(Item::Keyword(keyword, at)) => {
                let keyword = String::from_utf8_lossy(keyword);
                return Err(err(at, format!("operator '{keyword}' between BI and ID (8.9.7)")));
            }
        }
    };
    // One white-space character separates the data. Some programs write the
    // two characters of a line end.
    let line_end = input.get(start..start + 2) == Some(b"\r\n");
    if input.get(start).is_some_and(|b| is_whitespace(*b)) {
        start += 1;
    }
    let starts = [start, start + usize::from(line_end)];

    // The length follows from the size of the image, or Length states it.
    let stated = dict.get_integer("Length").and_then(|v| usize::try_from(v).ok());
    let known = [plain_length(&dict), stated].into_iter().flatten().find_map(|length| {
        // For ASCII filters, Length does not count white-space after ID.
        let skipped = is_ascii_filter(&dict)
            .then(|| start + input[start.min(input.len())..].iter().take_while(|b| is_whitespace(**b)).count());
        starts.into_iter().chain(skipped).find_map(|start| {
            let end = start.checked_add(length).filter(|e| *e <= input.len())?;
            let after = end_operator(input, end)?;
            Some((start, end, after))
        })
    });
    let (start, end, after) = match known {
        Some(found) => found,
        None => search(input, starts[1], compatible, searched)
            .ok_or_else(|| err(position, "the inline image has no end EI (8.9.7)"))?,
    };
    parser.set_position(after);
    let data = PdfString::hex(input[start..end].to_vec());
    Ok(Operation { operator: b"BI".to_vec(), operands: vec![dict.into(), data.into()] })
}

/// Searches for an `EI` that operations follow. Image data can contain the
/// same characters by chance.
fn search(input: &[u8], start: usize, compatible: bool, searched: &mut Searched) -> Option<(usize, usize, usize)> {
    let is_damaged = &mut searched.0[usize::from(compatible)];
    let mut first = None;
    for at in start..input.len().saturating_sub(1) {
        if input[at..at + 2] != *b"EI" || end_operator(input, at).is_none() {
            continue;
        }
        let spaced = at > start && is_whitespace(input[at - 1]);
        // The end of ASCII data needs no space.
        if !(at == start || spaced || input[at - 1] == b'>') {
            continue;
        }
        let found = (start, if spaced { at - 1 } else { at }, at + 2);
        // The first place was perhaps no possible end for the images before.
        if (at == start || !*is_damaged) && operations_follow(input, at + 2, compatible) {
            return Some(found);
        }
        first.get_or_insert(found);
        if *is_damaged {
            return first;
        }
    }
    *is_damaged = true;
    // The content after the image is damaged.
    first
}

impl Operation {
    /// The inline image of this operation, if it is one: operator `BI` with
    /// the entries as a dictionary and the data as a string. The entries
    /// have their full names, such as `Width` and `DeviceRGB`, so that the
    /// stream can be used like an image XObject.
    ///
    /// A colour space can be the name of a resource.
    #[must_use]
    pub fn inline_image(&self) -> Option<Stream> {
        match (self.operator.as_slice(), self.operands.as_slice()) {
            (b"BI", [Object::Dictionary(dict), Object::String(data)]) => {
                Some(Stream::new(dict.clone(), data.as_bytes().to_vec()))
            }
            _ => None,
        }
    }
}

/// An image to be painted directly by a content stream (8.9.7). This suits
/// images of at most 4096 bytes that are used once; for others there is
/// [`DocumentBuilder::add_image`].
///
/// Adobe Acrobat reports an error on pages with inline images of 16 bits per
/// component, although the standard allows them: use `add_image` for these.
///
/// [`DocumentBuilder::add_image`]: crate::DocumentBuilder::add_image
#[derive(Debug, Clone, PartialEq)]
pub struct InlineImage {
    stream: Stream,
    stencil: bool,
    components: usize,
}

impl InlineImage {
    /// An image in a device colour space. Images with transparent parts, with
    /// an ICC profile or other colours of their own cannot be inline images; see
    /// [`ImageSource::without_icc_profile`] and [`InlineImage::in_space`].
    pub fn new(image: &ImageSource) -> Result<Self> {
        if image.has_stated_colors() {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                "the colour space of an inline image has to be a resource: use in_space, or without_icc_profile",
            ));
        }
        Self::build(image, None)
    }

    /// An image whose samples are colours of `space`, a resource of the
    /// content stream. Its ICC profile is not used. Images with a palette
    /// can only use device colours.
    pub fn in_space(image: &ImageSource, space: &NamedColorSpace) -> Result<Self> {
        let components = match image {
            ImageSource::Raw(i) if matches!(i.color, Samples::Indexed { .. }) => 0,
            other => other.sample_components(),
        };
        if space.image_components() != Some(components) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                "the colour space does not fit the samples of the inline image",
            ));
        }
        Self::build(image, Some(Object::Name(space.name().clone())))
    }

    /// A stencil mask, which is painted in the current colour (8.9.6.2).
    pub fn stencil(mask: &StencilMask) -> Result<Self> {
        Self::smallest(|compress| stencil_stream(mask, compress), true, 1)
    }

    /// The image with other values for the least and the greatest sample of
    /// each component (8.9.5.2). Stencil masks state what is painted instead.
    pub fn with_decode(mut self, decode: &[f64]) -> Result<Self> {
        if self.stencil {
            return Err(Error::new(ErrorKind::InvalidContent, "StencilMask::painted decides about Decode (8.9.6.2)"));
        }
        self.stream.dict.set("Decode", decode_array(decode, self.components)?);
        Ok(self)
    }

    /// Asks for smooth transitions between samples when the image is
    /// enlarged (8.9.5.3).
    #[must_use]
    pub fn interpolated(mut self) -> Self {
        self.stream.dict.set("Interpolate", true);
        self
    }

    /// The image with a rendering intent of its own. It has no effect on
    /// stencil masks.
    #[must_use]
    pub fn with_intent(mut self, intent: RenderingIntent) -> Self {
        self.stream.dict.set("Intent", Object::name(intent.name()));
        self
    }

    fn build(image: &ImageSource, space: Option<Object>) -> Result<Self> {
        if matches!(image, ImageSource::Raw(i) if i.alpha.is_some() || i.color_key.is_some()) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                "an inline image cannot have transparent parts (Table 91)",
            ));
        }
        if matches!(image, ImageSource::Jbig2(_)) {
            return Err(Error::new(ErrorKind::InvalidContent, "JBIG2 data shall not be inline images (7.4.7)"));
        }
        if matches!(image, ImageSource::Jpeg2000 { .. }) {
            return Err(Error::new(ErrorKind::InvalidContent, "JPEG 2000 data shall not be inline images (7.4.9)"));
        }
        // Without alpha there is no soft mask to be added.
        let none = telchar_syntax::ObjectId { number: 0, generation: 0 };
        let components = image.sample_components();
        Self::smallest(|compress| image_streams(image, space.clone(), compress, |_| none), false, components)
    }

    fn smallest(make: impl Fn(bool) -> Result<Stream>, stencil: bool, components: usize) -> Result<Self> {
        let (plain, packed) = (make(false)?, make(true)?);
        // The parameters of the filter count as well.
        let stream = if packed.data.len() + 60 < plain.data.len() { packed } else { plain };
        if stream.data.len() > MAX_DATA {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                format!("an inline image should not exceed {MAX_DATA} bytes (8.9.7), this has {}", stream.data.len()),
            ));
        }
        Ok(Self { stream, stencil, components })
    }
}

/// Writes `BI`, the entries, the data and `EI`.
pub(crate) fn write(content: &mut ContentBuilder, dict: &Dictionary, data: &[u8]) {
    let abbreviate = |value: &Object, table: &[(&'static str, &'static str)]| {
        let reversed: Vec<(&'static str, &'static str)> = table.iter().map(|(short, full)| (*full, *short)).collect();
        expand(value.clone(), &reversed)
    };
    content.raw(b"BI");
    for (key, value) in dict.iter() {
        let Some((short, full)) = KEYS.iter().find(|(_, full)| key == *full) else { continue };
        let value = match *full {
            "Length" => continue,
            "ColorSpace" => abbreviate(value, &SPACES),
            "Filter" => abbreviate(value, &FILTERS),
            _ => value.clone(),
        };
        content.raw(b" /");
        content.raw(short.as_bytes());
        content.raw(b" ");
        content.object(&value);
    }
    content.raw(format!(" /L {}\nID ", data.len()).as_bytes());
    content.raw(data);
    content.raw(b"\nEI\n");
}

impl ContentBuilder {
    /// Paints an inline image into the unit square (8.9.7).
    pub fn inline_image(&mut self, image: &InlineImage) -> &mut Self {
        if self.is_uncolored() && !image.stencil {
            self.fail("an uncoloured pattern shall only paint images that are stencil masks (8.7.3.3)");
        } else if self.in_text {
            self.fail("an inline image is not allowed inside a text object (8.2, Figure 9)");
        } else if self.graphics_state_op("an inline image") {
            write(self, &image.stream.dict, &image.stream.data);
        }
        self
    }

    /// Paints an inline image into the rectangle (x, y, width, height).
    pub fn draw_inline_image(&mut self, image: &InlineImage, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        self.save();
        self.transform(Matrix { a: width, b: 0.0, c: 0.0, d: height, e: x, f: y });
        self.inline_image(image);
        self.restore()
    }
}

impl Document<'_> {
    /// Checks the inline images of a page, form, pattern or glyph.
    /// `resources`: `None` if it is not known which ones apply.
    pub(crate) fn check_inline_images(
        &self,
        place: &str,
        resources: Option<&Dictionary>,
        operations: &[Operation],
        push: &mut Push<'_>,
    ) {
        for (number, image) in operations.iter().filter_map(Operation::inline_image).enumerate() {
            let mut report =
                |clause, message: String| push(clause, format!("{place}, inline image {}: {message}", number + 1));
            if let Err(e) = self.check_inline_image(&image, resources, &mut report) {
                report("8.9.7", e.to_string());
            }
        }
    }

    fn check_inline_image(&self, image: &Stream, resources: Option<&Dictionary>, push: &mut Push<'_>) -> Result<()> {
        let mut image = image.clone();
        let filters = match image.dict.get("Filter") {
            Some(Object::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
            None => Vec::new(),
        };
        for filter in filters.iter().filter_map(Object::as_name) {
            if !FILTERS.iter().any(|(_, full)| filter == *full) {
                let filter = String::from_utf8_lossy(filter.as_bytes());
                push("8.9.7", format!("the filter {filter} shall not be used with inline images"));
            }
        }
        match image.dict.get_integer("Length") {
            None if self.version() >= Version::PDF_2_0 => push("8.9.7", "Length (L) is required (Table 91)".into()),
            Some(length) if usize::try_from(length) != Ok(image.data.len()) => {
                push("8.9.7", format!("Length is {length}, the data has {} bytes", image.data.len()));
            }
            _ => {}
        }
        if image.data.len() > MAX_DATA {
            let length = image.data.len();
            push(
                "8.9.7",
                format!("the data should not exceed {MAX_DATA} bytes, but has {length}; use an image XObject"),
            );
        }
        if let Some(needed) = plain_length(&image.dict)
            && image.data.len() < needed
        {
            push("8.9.7", format!("the data has {} bytes, the image needs {needed}", image.data.len()));
        }
        let device = |o: Option<&Object>| {
            o.and_then(Object::as_name).is_some_and(|n| *n == "DeviceGray" || *n == "DeviceRGB" || *n == "DeviceCMYK")
        };
        match image.dict.get("ColorSpace").cloned() {
            None => {}
            space if device(space.as_ref()) => {}
            Some(Object::Name(name)) if resources.is_some() => {
                let spaces = resources.and_then(|r| r.get("ColorSpace"));
                let spaces = spaces.map(|s| self.file().resolve(s)).transpose()?;
                let space = spaces.as_ref().and_then(Object::as_dictionary).and_then(|s| s.get_bytes(name.as_bytes()));
                match space.map(|s| self.file().resolve(s)).transpose()? {
                    // For the checks that concern all images.
                    Some(space) => image.dict.set("ColorSpace", space),
                    None => {
                        let name = String::from_utf8_lossy(name.as_bytes());
                        push("8.9.7", format!("the colour space {name} is not in the resources"));
                    }
                }
            }
            Some(Object::Array(items))
                if matches!(items.as_slice(), [Object::Name(family), base, Object::Integer(_), Object::String(_)]
                    if *family == "Indexed" && device(Some(base))) => {}
            Some(Object::Name(_)) => {}
            Some(_) => {
                push("8.9.7", "ColorSpace shall be a device space, a palette of one, or the name of a resource".into());
            }
        }
        self.check_image(&image, push)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::parse_content;

    fn images(data: &[u8]) -> Vec<Stream> {
        parse_content(data).unwrap().iter().filter_map(Operation::inline_image).collect()
    }

    #[test]
    fn abbreviations_are_replaced() {
        let data = b"q BI /W 2 /H 1 /BPC 8 /CS [/I /RGB 1 <000000FFFFFF>] /I true /D [0 1] /F [/AHx /Fl] \
            /DP [null <</Columns 2>>] /Intent /Perceptual /IM false /Unknown 7 ID 0001>\nEI Q";
        let image = images(data).remove(0);
        for key in
            ["Width", "Height", "BitsPerComponent", "Interpolate", "Decode", "DecodeParms", "Intent", "ImageMask"]
        {
            assert!(image.dict.contains_key(key), "{key}");
        }
        assert!(!image.dict.contains_key("Unknown"));
        assert_eq!(image.dict.get_array("Filter").unwrap()[1], Object::name("FlateDecode"));
        let space = image.dict.get_array("ColorSpace").unwrap();
        assert_eq!(space[..2], [Object::name("Indexed"), Object::name("DeviceRGB")]);
        assert_eq!(image.data, b"0001>");
        let full = b"BI /Width 1 /Height 1 /ImageMask true /Filter /ASCII85Decode ID!!~>EI";
        let image = images(full).remove(0);
        assert_eq!(image.data, b"!!~>", "no space is needed");
        // The names of resources remain.
        let image = images(b"BI /W 1 /H 1 /BPC 8 /CS /Spot ID x\nEI").remove(0);
        assert_eq!(image.dict.get_name("ColorSpace").unwrap(), "Spot");
    }

    #[test]
    fn the_end_is_found() {
        // Data that looks like the end.
        let tricky = b"a EI Q\nEI b";
        let image = |entries: &str, before: &[u8], after: &[u8]| {
            [format!("q BI {entries} ID").as_bytes(), before, tricky, after].concat()
        };
        let after = b"\nEI Q 1 0 0 rg BI /W 1 /H 1 /IM true ID \x00\nEI";
        for (entries, before) in [
            ("/W 11 /H 1 /BPC 8 /CS /G", &b" "[..]),
            ("/W 11 /H 1 /BPC 8 /CS /G", b"\r\n"),
            ("/W 88 /H 1 /IM true", b"\n"),
            ("/W 9 /H 9 /BPC 8 /CS /X /F /Fl /L 11", b" "),
            // A wrong Length does not matter if the size is known.
            ("/W 11 /H 1 /BPC 8 /CS /G /L 3", b" "),
        ] {
            let found = images(&image(entries, before, after));
            assert_eq!(found.len(), 2, "{entries}");
            assert_eq!(found[0].data, tricky, "{entries} {before:?}");
            assert_eq!(found[1].data, [0]);
        }
        // Without any length, the content that follows decides.
        let data =
            b"q BI /W 9 /H 9 /BPC 8 /CS /X /F /Fl ID \x01 EI \x80\x90 EI (\xFF EI 3 re\x00 EI\nQ 0 g 1 2 3 4 re f";
        assert_eq!(images(data)[0].data, b"\x01 EI \x80\x90 EI (\xFF EI 3 re\x00");
        // Data as long as you like.
        let long = [&b"BI /W 9 /H 9 /BPC 8 /CS /X /F /Fl ID "[..], &b" EI \xFF".repeat(2000), b"\nEI\n"].concat();
        assert_eq!(images(&long)[0].data.len(), 10_000);
        // Unknown operators inside of a compatibility section.
        let data = b"BX BI /W 9 /H 9 /BPC 8 /CS /X /F /Fl ID abc\nEI 1 new EX";
        assert_eq!(images(data)[0].data, b"abc");
    }

    #[test]
    fn errors() {
        for wrong in [
            &b"BI"[..],
            b"BI /W 1",
            b"BI /W 1 /H ID x\nEI",
            b"BI 1 /W ID x\nEI",
            b"BI /W 1 /Width 1 ID x\nEI",
            b"BI /W 1 q ID x\nEI",
            b"BI /W 1 ID x",
            b"BI /W 1 ID",
            b"BI /W 1 IDx\nEI",
            b"BI /W 1 /L 99999999999999999 ID x",
            b"1 BI /W 1 ID x\nEI",
            b"ID",
            b"EI",
        ] {
            assert!(parse_content(wrong).is_err(), "{}", String::from_utf8_lossy(wrong));
        }
    }

    /// None of the ends has valid operations behind it.
    #[test]
    fn many_images_in_damaged_content() {
        let data = b"BI /F /Fl ID x\nEI bogus ".repeat(20000);
        let start = std::time::Instant::now();
        let (operations, error) = crate::content::parse_damaged_content(&data);
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
        assert_eq!((operations.len(), error.is_some()), (20000, true));
        assert_eq!(operations[7].inline_image().unwrap().data, b"x");
    }
}
