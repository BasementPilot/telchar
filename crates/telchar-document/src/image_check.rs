//! Diagnostics for image XObjects in existing files (ISO 32000-2 8.9.5,
//! 8.9.6, 11.6.5.2), and for stream entries about their data (7.3.8.2).

use crate::decode::{limits_of, resolved_pipeline};
use crate::reader::Document;
use crate::tags::Push;
use telchar_filters::{CcittParams, DecodeLimits, Jbig2Image, decode_ccitt, decode_data, decode_jpeg};
use telchar_images::{inspect_jpeg, row_bytes};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, Result, Stream};

impl Document<'_> {
    pub(crate) fn check_images(&self, push: &mut Push<'_>) {
        for id in self.file().object_ids() {
            // Errors of the object itself are reported by the file checks.
            let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(id) else { continue };
            // Table 5. The value itself is only a hint.
            if let Ok(Some(length)) = self.entry(&stream.dict, "DL")
                && length.as_integer().is_none_or(|n| n < 0)
            {
                push("7.3.8.2", format!("stream {id}: DL shall be a non-negative integer (Table 5)"));
            }
            if stream.is_external()
                && let Err(e) = self.external_data(&stream)
            {
                push("7.3.8.2", format!("stream {id}: {}", e.message));
            }
            if !crate::image::is_image_dictionary(&stream.dict) {
                continue;
            }
            let mut report = |clause, message: String| push(clause, format!("image {id}: {message}"));
            if let Err(e) = self.check_image(&stream, &mut report) {
                report("8.9.5", e.to_string());
            }
        }
    }

    fn entry(&self, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
        let value = dict.get(key).map(|o| self.file().resolve(o)).transpose()?;
        Ok(value.filter(|v| *v != Object::Null))
    }

    /// The number of colour components, if the colour space is known.
    fn image_components(&self, space: &Object) -> Result<Option<usize>> {
        let family = match space {
            Object::Array(items) => match items.first().map(|o| self.file().resolve(o)).transpose()? {
                Some(Object::Name(family)) => family,
                _ => return Ok(None),
            },
            Object::Name(name) => name.clone(),
            _ => return Ok(None),
        };
        let parameter = match space {
            Object::Array(items) => items.get(1),
            _ => None,
        };
        Ok(match (family.as_bytes(), parameter) {
            (b"DeviceGray" | b"CalGray" | b"Indexed" | b"Separation", _) => Some(1),
            (b"DeviceRGB" | b"CalRGB" | b"Lab", _) => Some(3),
            (b"DeviceCMYK", _) => Some(4),
            (b"ICCBased", Some(Object::Reference(profile))) => {
                self.file().get_dictionary(*profile)?.get_integer("N").and_then(|n| usize::try_from(n).ok())
            }
            (b"DeviceN", Some(names)) => self.file().resolve(names)?.as_array().map(<[Object]>::len),
            _ => None,
        })
    }

    /// Checks the other versions of an image (8.9.5.4).
    fn check_alternates(&self, alternates: &Object, push: &mut Push<'_>) -> Result<()> {
        let Some(items) = alternates.as_array() else {
            push("8.9.5.4", "Alternates shall be an array (Table 87)".into());
            return Ok(());
        };
        let mut for_printing = 0;
        for item in items {
            let Object::Dictionary(alternate) = self.file().resolve(item)? else {
                push("8.9.5.4", "Alternates shall contain dictionaries (Table 89)".into());
                continue;
            };
            match self.entry(&alternate, "DefaultForPrinting")? {
                None => {}
                Some(Object::Boolean(flag)) => for_printing += usize::from(flag),
                Some(_) => push("8.9.5.4", "DefaultForPrinting shall be true or false (Table 89)".into()),
            }
            let image = alternate.get_reference("Image").map(|id| self.file().get(id)).transpose()?.flatten();
            match image {
                Some(IndirectBody::Stream(image)) if crate::image::is_image_dictionary(&image.dict) => {
                    if image.dict.contains_key("Alternates") {
                        push("8.9.5.4", "a version of an image shall not have Alternates itself (Table 87)".into());
                    }
                }
                _ => push("8.9.5.4", "Image of another version shall be an image (Table 89)".into()),
            }
        }
        if for_printing > 1 {
            push("8.9.5.4", "at most one version of an image shall be the one for printing (Table 89)".into());
        }
        Ok(())
    }

    /// Checks the colour that the samples are mixed with (11.6.5.2).
    fn check_matte(
        &self,
        image: &Dictionary,
        mask: &Dictionary,
        space: Option<&Object>,
        components: Option<usize>,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let Some(matte) = self.entry(mask, "Matte")? else { return Ok(()) };
        for key in ["Width", "Height"] {
            if self.entry(image, key)? != self.entry(mask, key)? {
                push("11.6.5.2", format!("with Matte, {key} of the soft mask shall be that of the image (Table 143)"));
            }
        }
        // For a palette, the colours of its base space count.
        let base = match space {
            Some(Object::Array(items)) if items.first().and_then(Object::as_name).is_some_and(|n| *n == "Indexed") => {
                let base = items.get(1).map(|o| self.file().resolve(o)).transpose()?;
                base.map(|b| self.image_components(&b)).transpose()?.flatten()
            }
            _ => components,
        };
        let values = match &matte {
            Object::Array(values) => {
                values.iter().map(|v| Ok(self.file().resolve(v)?.as_number())).collect::<Result<Option<Vec<_>>>>()?
            }
            _ => None,
        };
        if values.is_none_or(|v| base.is_some_and(|n| n != v.len())) {
            push("11.6.5.2", "Matte shall be a colour in the space of the image (Table 144)".into());
        }
        Ok(())
    }

    /// Checks facsimile and JBIG2 data, which are the last filter of `stream`.
    fn check_bilevel(
        &self,
        stream: &Stream,
        clause: &'static str,
        size: [Option<i64>; 2],
        push: &mut Push<'_>,
    ) -> Result<()> {
        let mut pipeline = resolved_pipeline(self, &stream.dict, ["Filter", "DecodeParms"])?;
        let limits = limits_of(self, &stream.dict, &pipeline);
        let Some(last) = pipeline.pop() else { return Ok(()) };
        let data = decode_data(&stream.data, &pipeline, &limits)?;
        let (stated, pixels) = if clause == "7.4.7" {
            match Jbig2Image::from_segments(data.clone(), last.globals.clone()) {
                Ok(image) => ([image.width, image.height].map(i64::from), decode_data(&data, &[last], &limits)),
                Err(e) => {
                    push(clause, e.message);
                    return Ok(());
                }
            }
        } else {
            let params = CcittParams::from_dict(last.params.as_ref())?;
            let pixels = decode_ccitt(&data, &params, limits.max_output);
            let rows = pixels.as_ref().map_or(0, Vec::len) / row_bytes(params.columns, 1, 1);
            ([i64::from(params.columns), rows as i64], pixels)
        };
        match pixels {
            Err(e) if matches!(e.kind, ErrorKind::Unsupported(_)) => {}
            Err(e) => push(clause, e.message),
            Ok(_) if size != stated.map(Some) => {
                let [width, height] = stated;
                push("8.9.5.1", format!("the data has {width} x {height} samples, unlike Width and Height"));
            }
            Ok(_) => {}
        }
        Ok(())
    }

    /// Checks JPEG 2000 data, if the image has them.
    fn check_jpx(
        &self,
        stream: &Stream,
        size: [Option<i64>; 2],
        components: Option<usize>,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let Some(data) = crate::jpeg2000::jpx_data(self, stream)? else { return Ok(()) };
        let mut dict = Dictionary::new();
        for key in ["ImageMask", "ColorSpace", "SMask", "SMaskInData"] {
            if let Some(value) = self.entry(&stream.dict, key)? {
                dict.set(key, value);
            }
        }
        crate::jpeg2000::check(&data, &dict, size, components, push);
        Ok(())
    }

    pub(crate) fn check_image(&self, stream: &Stream, push: &mut Push<'_>) -> Result<()> {
        let dict = &stream.dict;
        let integer = |key: &str| Ok::<_, telchar_syntax::Error>(self.entry(dict, key)?.and_then(|o| o.as_integer()));
        let size = [integer("Width")?, integer("Height")?];
        if !size.iter().all(|v| v.is_some_and(|v| v > 0)) {
            push("8.9.5.1", "Width and Height shall be positive integers (Table 87)".into());
        }
        let filter = match self.entry(dict, "Filter")? {
            Some(Object::Array(filters)) => filters.last().map(|f| self.file().resolve(f)).transpose()?,
            other => other,
        };
        let filtered = |name: &str| filter.as_ref().and_then(Object::as_name).is_some_and(|n| *n == name);
        let bits = self.entry(dict, "BitsPerComponent")?;
        let decode = match self.entry(dict, "Decode")? {
            Some(Object::Array(values)) => Some(
                values.iter().map(|v| Ok(self.file().resolve(v)?.as_number())).collect::<Result<Option<Vec<_>>>>()?,
            ),
            Some(_) => Some(None),
            None => None,
        };

        for key in ["ImageMask", "Interpolate"] {
            if self.entry(dict, key)?.is_some_and(|v| !matches!(v, Object::Boolean(_))) {
                push("8.9.5.1", format!("{key} shall be true or false (Table 87)"));
            }
        }
        if self.entry(dict, "Intent")?.is_some_and(|v| v.as_name().is_none()) {
            push("8.9.5.1", "Intent shall be a name (Table 87)".into());
        }
        if let Some(alternates) = self.entry(dict, "Alternates")? {
            self.check_alternates(&alternates, push)?;
        }
        if self.entry(dict, "ImageMask")? == Some(Object::Boolean(true)) {
            for key in ["ColorSpace", "Mask", "SMask"] {
                if self.entry(dict, key)?.is_some() {
                    push("8.9.6.2", format!("a stencil mask shall not have {key}"));
                }
            }
            if bits.is_some_and(|b| b.as_integer() != Some(1)) {
                push("8.9.6.2", "BitsPerComponent of a stencil mask shall be 1".into());
            }
            if decode.is_some_and(|d| !matches!(d.as_deref(), Some([0.0, 1.0] | [1.0, 0.0]))) {
                push("8.9.6.2", "Decode of a stencil mask shall be [0 1] or [1 0]".into());
            }
            for (name, clause) in [("CCITTFaxDecode", "7.4.6"), ("JBIG2Decode", "7.4.7")] {
                if filtered(name) && !stream.is_external() {
                    self.check_bilevel(stream, clause, size, push)?;
                }
            }
            self.check_jpx(stream, size, None, push)?;
            return Ok(());
        }

        // JPEG 2000 data describes itself.
        let self_describing = filtered("JPXDecode");
        let bits = bits.and_then(|b| b.as_integer());
        if !self_describing && !matches!(bits, Some(1 | 2 | 4 | 8 | 16)) {
            push("8.9.5.1", "BitsPerComponent shall be 1, 2, 4, 8 or 16 (Table 87)".into());
        }
        let space = self.entry(dict, "ColorSpace")?;
        if space.is_none() && !self_describing {
            push("8.9.5.1", "ColorSpace is required (Table 87)".into());
        }
        let components = space.as_ref().map(|s| self.image_components(s)).transpose()?.flatten();
        if let (Some(n), Some(decode)) = (components, &decode)
            && decode.as_ref().is_none_or(|d| d.len() != 2 * n)
        {
            push("8.9.5.2", format!("Decode shall be an array of {} numbers", 2 * n));
        }
        match self.entry(dict, "Mask")? {
            None => {}
            Some(Object::Array(key)) => {
                let key: Option<Vec<i64>> =
                    key.iter().map(|v| Ok(self.file().resolve(v)?.as_integer())).collect::<Result<_>>()?;
                let highest = bits.filter(|b| (1..=16).contains(b)).map_or(i64::from(u16::MAX), |b| (1 << b) - 1);
                let valid = key.is_some_and(|k| {
                    k.len() % 2 == 0
                        && components.is_none_or(|n| k.len() == 2 * n)
                        && k.iter().all(|v| (0..=highest).contains(v))
                });
                if !valid {
                    push("8.9.6.4", "Mask shall have two sample values for each component".into());
                }
            }
            Some(mask) => {
                let mask = match mask {
                    Object::Reference(id) => self.file().get(id)?,
                    _ => None,
                };
                if !crate::image::is_stencil(mask.as_ref()) {
                    push("8.9.6.3", "Mask shall be a stencil mask or an array".into());
                }
            }
        }
        if let Some(mask) = self.entry(dict, "SMask")? {
            let mask = match mask {
                Object::Reference(id) => self.file().get(id)?,
                _ => None,
            };
            match mask {
                Some(IndirectBody::Stream(mask)) if crate::image::is_image_dictionary(&mask.dict) => {
                    if self.entry(&mask.dict, "ColorSpace")?.is_none_or(|s| s != Object::name("DeviceGray")) {
                        push("11.6.5.2", "ColorSpace of the soft mask shall be DeviceGray (Table 143)".into());
                    }
                    for key in ["Mask", "SMask"] {
                        if self.entry(&mask.dict, key)?.is_some() {
                            push("11.6.5.2", format!("the soft mask shall not have {key} (Table 143)"));
                        }
                    }
                    if self.entry(&mask.dict, "ImageMask")? == Some(Object::Boolean(true)) {
                        push("11.6.5.2", "the soft mask shall not be a stencil mask (Table 143)".into());
                    }
                    self.check_matte(dict, &mask.dict, space.as_ref(), components, push)?;
                }
                _ => push("11.6.5.2", "SMask shall be an image".into()),
            }
        }
        for (name, clause) in [("CCITTFaxDecode", "7.4.6"), ("JBIG2Decode", "7.4.7")] {
            if filtered(name) && !stream.is_external() {
                if bits.is_some_and(|b| b != 1) {
                    push("8.9.5.1", format!("BitsPerComponent shall be 1, as {name} delivers such samples (Table 87)"));
                }
                if components.is_some_and(|n| n != 1) {
                    push("8.9.5.1", format!("{name} delivers samples with one component, unlike the ColorSpace"));
                }
                self.check_bilevel(stream, clause, size, push)?;
            }
        }
        self.check_jpx(stream, size, components, push)?;
        // The data of other filter chains would have to be decoded first.
        let only_filter = match dict.get("Filter") {
            Some(Object::Array(filters)) => filters.len() == 1,
            _ => true,
        };
        if filtered("DCTDecode") && only_filter && !stream.is_external() {
            match inspect_jpeg(&stream.data) {
                Err(e) => push("7.4.8", e.to_string()),
                Ok(jpeg) => {
                    if size != [Some(i64::from(jpeg.width)), Some(i64::from(jpeg.height))] {
                        push(
                            "8.9.5.1",
                            format!(
                                "the JPEG data has {} x {} samples, unlike Width and Height",
                                jpeg.width, jpeg.height
                            ),
                        );
                    }
                    if components.is_some_and(|n| n != usize::from(jpeg.components)) {
                        push(
                            "8.9.5.1",
                            format!("the JPEG data has {} components, unlike its ColorSpace", jpeg.components),
                        );
                    }
                    if bits.is_some_and(|b| b != 8) {
                        push("8.9.5.1", "BitsPerComponent of JPEG data shall be 8 (Table 87)".into());
                    }
                    if let Err(e) = decode_jpeg(&stream.data, None, DecodeLimits::default().max_output) {
                        push("7.4.8", e.message);
                    }
                }
            }
        }
        Ok(())
    }
}
