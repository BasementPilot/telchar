//! Stream decoding entry point (ISO 32000-2 7.4).

use crate::reader::{Document, PageInfo};
use telchar_file::PdfFile;
use telchar_filters::{DecodeLimits, FilterSpec, filter_pipeline};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream};

/// The limit for JBIG2 data of small images, in bytes.
const LEAST_JBIG2: usize = 1 << 24;

/// Returns the decoded data of `stream` using the default [`DecodeLimits`].
///
/// The stream stands alone here: filters that are indirect objects, and JBIG2
/// data with global segments need [`Document::stream_data`].
pub fn decode_stream(stream: &Stream) -> Result<Vec<u8>> {
    telchar_filters::decode_stream(stream, &DecodeLimits::default())
}

/// Access to the other objects of a file.
pub(crate) trait Objects {
    /// Follows references. Those to streams stay as they are.
    fn follow(&self, object: &Object) -> Result<Object>;

    fn body(&self, id: ObjectId) -> Result<Option<IndirectBody>>;
}

impl Objects for Document<'_> {
    fn follow(&self, object: &Object) -> Result<Object> {
        self.file().resolve(object)
    }

    fn body(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        self.file().get(id)
    }
}

impl Objects for PdfFile<'_> {
    fn follow(&self, object: &Object) -> Result<Object> {
        self.resolve(object)
    }

    fn body(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        self.get(id)
    }
}

/// The filters in two entries of a dictionary, which can have references in
/// arrays and parameters.
pub(crate) fn resolved_pipeline(
    objects: &dyn Objects,
    dict: &Dictionary,
    [filter, params]: [&str; 2],
) -> Result<Vec<FilterSpec>> {
    let flat = |dict: Dictionary| -> Result<Object> {
        let mut out = Dictionary::new();
        for (key, value) in dict.iter() {
            out.insert(key.clone(), objects.follow(value)?);
        }
        Ok(out.into())
    };
    let mut direct = Dictionary::new();
    for (from, key) in [(filter, "Filter"), (params, "DecodeParms")] {
        let value = dict.get(from).map_or(Ok(Object::Null), |o| objects.follow(o))?;
        let value = match value {
            Object::Null => continue,
            Object::Dictionary(dict) => flat(dict)?,
            Object::Array(items) => {
                let items = items.iter().map(|item| match objects.follow(item)? {
                    Object::Dictionary(dict) => flat(dict),
                    other => Ok(other),
                });
                Object::Array(items.collect::<Result<_>>()?)
            }
            other => other,
        };
        direct.set(key, value);
    }
    let mut pipeline = filter_pipeline(&direct)?;
    for spec in pipeline.iter_mut().filter(|spec| spec.name == "JBIG2Decode") {
        let globals = spec.params.as_ref().and_then(|d| d.get("JBIG2Globals"));
        let Some(globals) = globals.filter(|o| **o != Object::Null) else { continue };
        let stream = match globals {
            Object::Reference(id) => objects.body(*id)?,
            _ => None,
        };
        let Some(IndirectBody::Stream(stream)) = stream else {
            return Err(Error::new(ErrorKind::InvalidStream, "JBIG2Globals shall be a stream (Table 12)"));
        };
        // This decodes no JBIG2Globals in turn.
        spec.globals = Some(decode_stream(&direct_filters(objects, &stream)?)?);
    }
    Ok(pipeline)
}

/// A stream whose filters are direct objects.
fn direct_filters(objects: &dyn Objects, stream: &Stream) -> Result<Stream> {
    let mut direct = stream.clone();
    for key in ["Filter", "DecodeParms"] {
        if let Some(value) = stream.dict.get(key) {
            direct.dict.set(key, objects.follow(value)?);
        }
    }
    Ok(direct)
}

/// The limits for a stream. JBIG2 data say by themselves how large their page
/// is, and need much memory for it: it is not much larger than the image.
pub(crate) fn limits_of(objects: &dyn Objects, dict: &Dictionary, pipeline: &[FilterSpec]) -> DecodeLimits {
    let mut limits = DecodeLimits::default();
    let size = |key: &str| {
        let value = dict.get(key).and_then(|o| objects.follow(o).ok()?.as_integer());
        value.and_then(|v| usize::try_from(v).ok())
    };
    if pipeline.iter().any(|spec| spec.name == "JBIG2Decode")
        && let (Some(width), Some(height)) = (size("Width"), size("Height"))
    {
        let expected = width.div_ceil(8).saturating_mul(height).saturating_mul(4);
        limits.max_output = limits.max_output.min(expected.max(LEAST_JBIG2));
    }
    limits
}

/// The decoded data of a stream in a file.
pub(crate) fn decode_with(objects: &dyn Objects, stream: &Stream) -> Result<Vec<u8>> {
    if stream.is_external() {
        // An error that says so.
        return decode_stream(stream);
    }
    let pipeline = resolved_pipeline(objects, &stream.dict, ["Filter", "DecodeParms"])?;
    telchar_filters::decode_data(&stream.data, &pipeline, &limits_of(objects, &stream.dict, &pipeline))
}

/// [`decode_with`] as far as possible, and what is wrong.
pub(crate) fn decode_damaged_with(objects: &dyn Objects, stream: &Stream) -> (Vec<u8>, Option<Error>) {
    if stream.is_external() {
        return (Vec::new(), decode_stream(stream).err());
    }
    match resolved_pipeline(objects, &stream.dict, ["Filter", "DecodeParms"]) {
        Ok(pipeline) => {
            let limits = limits_of(objects, &stream.dict, &pipeline);
            telchar_filters::decode_damaged_data(&stream.data, &pipeline, &limits)
        }
        Err(error) => (Vec::new(), Some(error)),
    }
}

impl Document<'_> {
    /// [`Document::stream_data`] as far as a damaged stream can be decoded, and
    /// what is wrong with it. This is for showing files.
    #[must_use]
    pub fn damaged_stream_data(&self, stream: &Stream) -> (Vec<u8>, Option<Error>) {
        decode_damaged_with(self, stream)
    }

    /// [`Document::page_content`] as far as damaged streams can be decoded, and
    /// what is wrong with them.
    pub fn damaged_page_content(&self, page: &PageInfo) -> Result<(Vec<u8>, Vec<Error>)> {
        let mut data = Vec::new();
        let mut errors = Vec::new();
        for stream in self.content_streams(page)? {
            let (part, error) = self.damaged_stream_data(&stream);
            data.extend_from_slice(&part);
            data.push(b'\n');
            errors.extend(error);
        }
        Ok((data, errors))
    }

    /// The decoded data of a stream of this document, for example the samples
    /// of an image. The filters and their parameters can be indirect objects
    /// (7.4.1), among them the global segments of JBIG2 data (7.4.7).
    pub fn stream_data(&self, stream: &Stream) -> Result<Vec<u8>> {
        decode_with(self, stream)
    }
}
