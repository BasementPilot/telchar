//! Streams whose data is in another file (ISO 32000-2 7.3.8.2, Table 5).
//! Telchar never opens such a file by itself, because the name comes from
//! the document: the caller decides whether to read it.

use crate::attachment::{FileEntry, FileId};
use crate::builder::DocumentBuilder;
use crate::reader::Document;
use crate::structure::err;
use telchar_filters::{DecodeLimits, decode_data, filter_pipeline};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, Stream};

impl DocumentBuilder {
    /// Moves the data of a stream, for example of a large image, out of the
    /// document. `file` is an external file from
    /// [`AttachedFile::external`](crate::AttachedFile::external). Returns the
    /// bytes that this file shall contain; storing them is up to the caller.
    ///
    /// Many readers do not open other files and then show nothing, and the
    /// data is not encrypted with the document.
    pub fn move_data_to_file(&mut self, stream: ObjectId, file: FileId) -> Result<Vec<u8>> {
        let external = self.object(file.object()).and_then(IndirectBody::dictionary);
        if external.is_none_or(|d| d.contains_key("EF")) {
            return Err(err("the data of a stream can only be moved to an external file (7.3.8.2)"));
        }
        let Some(IndirectBody::Stream(body)) = self.object_mut(stream) else {
            return Err(err(format!("object {stream} is not a stream (7.3.8.1)")));
        };
        if body.is_external() {
            return Err(err(format!("the data of stream {stream} is in another file already")));
        }
        for (key, external) in [("Filter", "FFilter"), ("DecodeParms", "FDecodeParms")] {
            if let Some(value) = body.dict.remove(key.as_bytes()) {
                body.dict.set(external, value);
            }
        }
        body.dict.set("F", file.object());
        Ok(std::mem::take(&mut body.data))
    }
}

impl Document<'_> {
    /// The file that contains the data of `stream`, or `None` if the data is
    /// in the document, as usual.
    ///
    /// The name comes from the document. Reading the file can disclose
    /// something or contact a server, so that Telchar leaves it to the
    /// caller; [`Document::decode_external`] decodes what was read.
    pub fn external_data(&self, stream: &Stream) -> Result<Option<FileEntry>> {
        match stream.dict.get("F").map(|f| self.file().resolve(f)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(_) => stream.dict.get("F").map(|f| self.file_entry(f)).transpose(),
        }
    }

    /// Decodes the content of the file that [`Document::external_data`]
    /// names, with the filters that the stream states for it (`FFilter`).
    pub fn decode_external(&self, stream: &Stream, content: &[u8]) -> Result<Vec<u8>> {
        if self.external_data(stream)?.is_none() {
            return Err(err("the data of the stream is not in another file (7.3.8.2)"));
        }
        let mut dict = Dictionary::new();
        for (external, key) in [("FFilter", "Filter"), ("FDecodeParms", "DecodeParms")] {
            if let Some(value) = stream.dict.get(external) {
                dict.set(key, self.resolved(value)?);
            }
        }
        decode_data(content, &filter_pipeline(&dict)?, &DecodeLimits::default())
    }

    /// A filter entry without references: they can be in arrays and in the
    /// parameters.
    fn resolved(&self, value: &Object) -> Result<Object> {
        let flat = |dict: Dictionary| -> Result<Object> {
            let mut out = Dictionary::new();
            for (key, value) in dict.iter() {
                out.insert(key.clone(), self.file().resolve(value)?);
            }
            Ok(out.into())
        };
        Ok(match self.file().resolve(value)? {
            Object::Dictionary(dict) => flat(dict)?,
            Object::Array(items) => {
                let items = items.iter().map(|item| match self.file().resolve(item)? {
                    Object::Dictionary(dict) => flat(dict),
                    other => Ok(other),
                });
                Object::Array(items.collect::<Result<_>>()?)
            }
            other => other,
        })
    }
}
