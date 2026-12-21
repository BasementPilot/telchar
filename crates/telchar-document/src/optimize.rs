//! Smaller files that look the same (ADR 0043): without unused objects and
//! earlier revisions, with equal objects only once, better compressed data,
//! fonts with only the glyphs in use, and, if wanted, photos with no more pixels
//! than are useful.

use crate::content::parse_content;
use crate::decode::resolved_pipeline;
use crate::fields::fields;
use crate::font_subset::Counts;
use crate::geometry::Matrix;
use crate::reader::Document;
use crate::redact_image::{Samples, color_space};
use crate::redaction::remove_signatures;
use crate::rewrite::Rewrite;
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hasher};
use telchar_file::{Access, Encryption, Version, XrefMode};
use telchar_filters::{
    CcittParams, DecodeLimits, JpegOptions, JpegSamples, Level, PredictorParams, encode_ccitt, encode_jpeg, encode_png,
    encode_zlib, is_image_filter,
};
use telchar_images::row_bytes;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream, to_vec};

/// The nesting of form XObjects that is followed.
const MAX_DEPTH: usize = 32;
/// Form XObjects that are painted, counted each time.
const MAX_FORMS: usize = 100_000;
/// Equal objects make others equal, at most this many times.
const MAX_ROUNDS: usize = 16;
/// Only images with clearly more pixels are reduced, since each step costs
/// quality.
const TOLERANCE: f64 = 1.25;

/// How [`Document::optimize`] works.
#[derive(Debug, Clone)]
pub struct OptimizeOptions {
    resolution: Option<f64>,
    quality: u8,
    discard_private_data: bool,
    keep_fonts: bool,
    remove_signatures: bool,
    encryption: Option<Encryption>,
    decrypt: bool,
}

impl Default for OptimizeOptions {
    fn default() -> Self {
        Self {
            resolution: None,
            quality: 85,
            discard_private_data: false,
            keep_fonts: false,
            remove_signatures: false,
            encryption: None,
            decrypt: false,
        }
    }
}

impl OptimizeOptions {
    /// Changes nothing that can be seen, and fails rather than lose a
    /// signature or the encryption.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reduces images that have clearly more pixels for an inch of the page
    /// than this. 150 is enough for screens, 300 for printing. Details are
    /// lost.
    #[must_use]
    pub fn max_resolution(mut self, pixels_per_inch: f64) -> Self {
        self.resolution = Some(pixels_per_inch);
        self
    }

    /// The quality of reduced photos, from 1 to 100; 85 without this. Photos
    /// that are not reduced are not encoded again.
    #[must_use]
    pub fn jpeg_quality(mut self, quality: u8) -> Self {
        self.quality = quality;
        self
    }

    /// Leaves out what only certain programs use: their private data
    /// (`PieceInfo`, 14.5) and small pictures of the pages (`Thumb`,
    /// 12.3.4).
    #[must_use]
    pub fn discard_private_data(mut self) -> Self {
        self.discard_private_data = true;
        self
    }

    /// Leaves fonts as they are. Without this, embedded fonts only keep the
    /// glyphs that the document shows, so that other programs may not be able
    /// to change its text later. Fonts of forms always stay whole.
    #[must_use]
    pub fn keep_fonts(mut self) -> Self {
        self.keep_fonts = true;
        self
    }

    /// Permits documents that are signed. The signatures are removed, because
    /// they cannot stay valid.
    #[must_use]
    pub fn remove_signatures(mut self) -> Self {
        self.remove_signatures = true;
        self
    }

    /// Encrypts the new file, which requires PDF 2.0.
    #[must_use]
    pub fn encrypt(mut self, encryption: Encryption) -> Self {
        self.encryption = Some(encryption);
        self
    }

    /// Permits that the new file of an encrypted document is not encrypted.
    #[must_use]
    pub fn decrypt(mut self) -> Self {
        self.decrypt = true;
        self
    }
}

/// The result of [`Document::optimize`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Optimized {
    /// The new file, or the old one if it was the smaller one.
    pub pdf: Vec<u8>,
    /// Whether `pdf` is the old file, because nothing made it smaller.
    pub is_unchanged: bool,
    /// Objects that were left out because an equal one is there.
    pub merged: usize,
    /// Streams that were compressed better.
    pub compressed: usize,
    /// Font programs that only have the glyphs in use now.
    pub subset_fonts: usize,
    /// Of these, the subsets that were put into one with others of the same
    /// font.
    pub merged_fonts: usize,
    /// Images that have fewer pixels now.
    pub reduced: usize,
    /// Images with too many pixels that stay as they are, because Telchar
    /// cannot say how large they appear everywhere, or cannot reduce images
    /// of this kind.
    pub not_reduced: usize,
}

impl Document<'_> {
    /// Writes the document as a smaller file. Without
    /// [`max_resolution`](OptimizeOptions::max_resolution), everything looks
    /// exactly as before.
    ///
    /// The new file has no earlier revisions and no unused objects, and it is
    /// not linearized.
    ///
    /// ```
    /// use telchar_document::{Document, DocumentBuilder, OptimizeOptions, PageBuilder, Rect};
    ///
    /// let mut doc = DocumentBuilder::new();
    /// for _ in 0..50 {
    ///     doc.add_page(PageBuilder::new(Rect::a4()))?;
    /// }
    /// let bytes = doc.finish()?;
    /// let small = Document::open(&bytes)?.optimize(&OptimizeOptions::new())?;
    /// assert!(small.pdf.len() < bytes.len() / 2);
    /// # Ok::<(), telchar_syntax::Error>(())
    /// ```
    pub fn optimize(&self, options: &OptimizeOptions) -> Result<Optimized> {
        let is_signed = self.permit_optimizing(options)?;
        let file = self.file();
        let mut objects = Rewrite::new(file);
        let root = self.catalog_id();
        let info = file.trailer().get_reference("Info");
        if is_signed {
            let mut catalog = self.catalog().clone();
            let fields = fields(file, &catalog)?;
            remove_signatures(&mut objects, &mut catalog, &fields)?;
            objects.set(root, catalog);
        }
        let roots: Vec<(&str, ObjectId)> = std::iter::once(("", root)).chain(info.map(|id| ("", id))).collect();
        if options.discard_private_data {
            discard_private_data(&mut objects, &roots)?;
        }
        let fonts = if options.keep_fonts { Counts::default() } else { self.subset_fonts(&mut objects, &roots)? };
        let mut merged = merge(&mut objects, &roots)?;
        let (mut reduced, mut not_reduced) = (0, 0);
        if let Some(resolution) = options.resolution {
            (reduced, not_reduced) = self.reduce_images(&mut objects, &roots, resolution, options.quality)?;
        }
        let mut compressed = 0;
        let mut waiting: Vec<(ObjectId, Job)> = Vec::new();
        let mut size = 0;
        let mut ids = objects.reachable_ids(&roots)?.into_iter();
        loop {
            let next = ids.next();
            if let Some(id) = &next {
                let Some(IndirectBody::Stream(stream)) = objects.get(*id)? else { continue };
                // Damaged data stay as they are.
                if let Ok(Some(job)) = prepare(&objects, &stream) {
                    size += job.data.len();
                    waiting.push((*id, job));
                }
            }
            if size >= MAX_WAITING || next.is_none() {
                for (id, smaller) in pack_all(std::mem::take(&mut waiting)) {
                    objects.set(id, smaller);
                    compressed += 1;
                }
                size = 0;
            }
            if next.is_none() {
                break;
            }
        }
        // Data that were compressed in different ways can be equal now.
        merged += merge(&mut objects, &roots)?;

        let version = self.version();
        let mode = if version >= (Version { major: 1, minor: 5 }) { XrefMode::ObjectStreams } else { XrefMode::Table };
        let pdf = objects.write(version, mode, options.encryption.clone(), root, info)?;
        let is_unchanged = pdf.len() >= file.input().len() && !is_signed && file.encryption().is_none();
        if is_unchanged && options.encryption.is_none() {
            return Ok(Optimized {
                pdf: file.input().to_vec(),
                is_unchanged: true,
                merged: 0,
                compressed: 0,
                subset_fonts: 0,
                merged_fonts: 0,
                reduced: 0,
                not_reduced,
            });
        }
        Ok(Optimized {
            pdf,
            is_unchanged: false,
            merged,
            compressed,
            subset_fonts: fonts.subset,
            merged_fonts: fonts.merged,
            reduced,
            not_reduced,
        })
    }

    /// Whether the document is signed.
    fn permit_optimizing(&self, options: &OptimizeOptions) -> Result<bool> {
        if options.resolution.is_some_and(|r| !r.is_finite() || r < 1.0) {
            return Err(err("the greatest resolution of images shall be at least 1 pixel per inch"));
        }
        if !(1..=100).contains(&options.quality) {
            return Err(err("the quality of JPEG images is from 1 to 100"));
        }
        self.permit_rewriting(options.remove_signatures, options.decrypt || options.encryption.is_some())
    }

    /// Whether the document is signed. Fails if it does not permit to be
    /// written anew, or if it would lose something without permission.
    pub(crate) fn permit_rewriting(&self, remove_signatures: bool, decrypt: bool) -> Result<bool> {
        if let Some(encryption) = self.file().encryption() {
            if encryption.access != Access::Owner && !encryption.permissions.modify {
                return Err(Error::new(
                    ErrorKind::InvalidPassword,
                    "the file does not permit changes; open it with the owner password (Table 22)",
                ));
            }
            if !decrypt {
                return Err(Error::new(
                    ErrorKind::InvalidEncryption,
                    "the document is encrypted; choose an encryption for the new file, or permit to decrypt it",
                ));
            }
        }
        let is_signed = !self.signatures()?.is_empty()
            || self.catalog().contains_key("Perms")
            || self.catalog().contains_key("DSS");
        if is_signed && !remove_signatures {
            return Err(err("the document is signed; it can only be written anew without the signatures (12.8)"));
        }
        Ok(is_signed)
    }

    /// Reduces images to a resolution, and counts those that were reduced and
    /// those that would have been worth it.
    fn reduce_images(
        &self,
        objects: &mut Rewrite<'_, '_>,
        roots: &[(&str, ObjectId)],
        resolution: f64,
        quality: u8,
    ) -> Result<(usize, usize)> {
        let mut walk =
            Walk { objects, sizes: BTreeMap::new(), known: BTreeSet::new(), owners: BTreeMap::new(), forms: 0 };
        for page in self.pages()? {
            let unit = walk.objects.entry(&page.dict, "UserUnit")?.as_number().filter(|u| *u > 0.0).unwrap_or(1.0);
            let Ok(data) = self.page_content(&page) else { continue };
            // The resources with the changes so far.
            let Ok(resources) = walk.resources_of_page(page.id) else { continue };
            if walk.content(&data, &resources, Matrix::scale(unit, unit), 0).is_some() {
                walk.known.insert(page.id);
            }
        }
        let (sizes, known, owners) = (walk.sizes, walk.known, walk.owners);
        let Some(elsewhere) = used_elsewhere(objects, roots, &known)? else { return Ok((0, sizes.len())) };
        let (mut reduced, mut not_reduced) = (0, 0);
        for (id, (across, down)) in sizes {
            let Some(IndirectBody::Stream(stream)) = objects.get(id)? else { continue };
            let size = |key| objects.entry(&stream.dict, key).map(|o| o.as_number().unwrap_or(0.0));
            let (width, height) = (size("Width")?, size("Height")?);
            // Points are 1/72 inch (8.3.2.3).
            let wanted = (across * resolution / 72.0, down * resolution / 72.0);
            if width <= wanted.0 * TOLERANCE && height <= wanted.1 * TOLERANCE {
                continue;
            }
            let wanted = (wanted.0.min(width).ceil().max(1.0) as u32, wanted.1.min(height).ceil().max(1.0) as u32);
            if stream.dict.contains_key("Matte") {
                // Together with the image to which it belongs.
                continue;
            }
            let mask = objects.stream(stream.dict.get("SMask").unwrap_or(&Object::Null))?;
            if let Some((mask_id, mask)) = mask.filter(|(_, mask)| mask.dict.contains_key("Matte")) {
                // The colours are mixed with another one by the opacity. Both
                // averages fit together if they are of the same places.
                let is_pair = ["Width", "Height"].iter().all(|key| {
                    matches!((objects.entry(&stream.dict, key), objects.entry(&mask.dict, key)), (Ok(a), Ok(b)) if a == b)
                });
                let is_own = owners.get(&mask_id).is_some_and(|images| images.iter().eq([&id]));
                let is_elsewhere = elsewhere.contains(&id) || elsewhere.contains(&mask_id);
                let both = (is_pair && is_own && !is_elsewhere).then(|| {
                    let image = reduce(objects, &stream, wanted, quality).ok().flatten()?;
                    Some((image, reduce(objects, &mask, wanted, quality).ok().flatten()?))
                });
                match both.flatten() {
                    Some((image, small))
                        if image.data.len() + small.data.len() < stream.data.len() + mask.data.len() =>
                    {
                        objects.set(id, image);
                        objects.set(mask_id, small);
                        reduced += 2;
                    }
                    Some(_) => {}
                    None => not_reduced += 2,
                }
                continue;
            }
            match reduce(objects, &stream, wanted, quality) {
                _ if elsewhere.contains(&id) => not_reduced += 1,
                Ok(Some(smaller)) if smaller.data.len() < stream.data.len() => {
                    objects.set(id, smaller);
                    reduced += 1;
                }
                // It would not be smaller.
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => not_reduced += 1,
            }
        }
        Ok((reduced, not_reduced))
    }
}

/// Removes `PieceInfo` and `Thumb`.
fn discard_private_data(objects: &mut Rewrite<'_, '_>, roots: &[(&str, ObjectId)]) -> Result<()> {
    for id in objects.reachable_ids(roots)? {
        match objects.get(id)? {
            Some(IndirectBody::Object(Object::Dictionary(mut dict))) => {
                // Other dictionaries could use these names for something else.
                let is_page = dict.has_type("Page");
                let has_piece = (is_page || dict.has_type("Catalog")) && dict.remove(b"PieceInfo").is_some();
                if (is_page && dict.remove(b"Thumb").is_some()) || has_piece {
                    objects.set(id, dict);
                }
            }
            Some(IndirectBody::Stream(mut stream)) if stream.dict.get_name("Subtype").is_some() => {
                if stream.dict.remove(b"PieceInfo").is_some() {
                    objects.set(id, stream);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether an equal object can take the place of this one. Pages,
/// annotations, fields, layers and structure elements are something of their
/// own, even if they are equal.
fn can_be_shared(body: &IndirectBody) -> bool {
    match body {
        // The structure refers to these by their object or number (14.7.5.4).
        IndirectBody::Stream(stream) => {
            !stream.dict.contains_key("StructParent") && !stream.dict.contains_key("StructParents")
        }
        IndirectBody::Object(Object::Dictionary(dict)) => {
            ["Font", "FontDescriptor", "Encoding", "ExtGState"].iter().any(|name| dict.has_type(name))
        }
        // Colour spaces (8.6).
        IndirectBody::Object(Object::Array(items)) => items.first().and_then(Object::as_name).is_some_and(|name| {
            let families: [&[u8]; 8] =
                [b"ICCBased", b"Indexed", b"Separation", b"DeviceN", b"CalGray", b"CalRGB", b"Lab", b"Pattern"];
            families.contains(&name.as_bytes())
        }),
        IndirectBody::Object(_) => false,
    }
}

/// An object in which references lead to the objects that stay.
fn redirected(object: &Object, stays: &BTreeMap<ObjectId, ObjectId>) -> Object {
    match object {
        Object::Reference(id) => Object::Reference(*stays.get(id).unwrap_or(id)),
        Object::Array(items) => Object::Array(items.iter().map(|o| redirected(o, stays)).collect()),
        Object::Dictionary(dict) => redirected_entries(dict, stays).into(),
        other => other.clone(),
    }
}

fn redirected_entries(dict: &Dictionary, stays: &BTreeMap<ObjectId, ObjectId>) -> Dictionary {
    let mut out = dict.clone();
    for (_, value) in out.iter_mut() {
        *value = redirected(value, stays);
    }
    out
}

fn redirected_body(body: IndirectBody, stays: &BTreeMap<ObjectId, ObjectId>) -> IndirectBody {
    match body {
        IndirectBody::Object(object) => IndirectBody::Object(redirected(&object, stays)),
        IndirectBody::Stream(stream) => {
            IndirectBody::Stream(Stream { dict: redirected_entries(&stream.dict, stays), ..stream })
        }
    }
}

/// Lets references to equal objects lead to one of them, and counts the
/// others.
fn merge(objects: &mut Rewrite<'_, '_>, roots: &[(&str, ObjectId)]) -> Result<usize> {
    let mut total = 0;
    for _ in 0..MAX_ROUNDS {
        let reachable = objects.reachable_ids(roots)?;
        let mut groups: HashMap<u64, Vec<ObjectId>> = HashMap::new();
        let mut stays: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        for id in &reachable {
            let Some(body) = objects.get(*id)? else { continue };
            if !can_be_shared(&body) {
                continue;
            }
            let mut hasher = DefaultHasher::new();
            match &body {
                IndirectBody::Object(object) => hasher.write(&to_vec(object)?),
                IndirectBody::Stream(stream) => {
                    hasher.write(&to_vec(&stream.dict.clone().into())?);
                    hasher.write(&stream.data);
                }
            }
            let group = groups.entry(hasher.finish()).or_default();
            let mut equal = None;
            for other in group.iter() {
                if objects.get(*other)?.as_ref() == Some(&body) {
                    equal = Some(*other);
                    break;
                }
            }
            match equal {
                Some(other) => {
                    stays.insert(*id, other);
                }
                None => group.push(*id),
            }
        }
        if stays.is_empty() {
            break;
        }
        total += stays.len();
        for id in reachable.iter().filter(|id| !stays.contains_key(id)) {
            let Some(body) = objects.get(*id)? else { continue };
            let new = redirected_body(body.clone(), &stays);
            if new != body {
                objects.set(*id, new);
            }
        }
    }
    Ok(total)
}

/// Filters that can be replaced by a better one without any loss.
fn is_general(name: &[u8]) -> bool {
    matches!(name, b"FlateDecode" | b"LZWDecode" | b"ASCII85Decode" | b"ASCIIHexDecode" | b"RunLengthDecode")
}

/// Decoded data that wait to be compressed at the same time, in bytes. A
/// single larger stream is compressed on its own.
const MAX_WAITING: usize = 256 << 20;

/// What is needed for compressing a stream, without the file.
struct Job {
    dict: Dictionary,
    data: Vec<u8>,
    old: usize,
    /// Only the general filters are removed: the parameters of the rest.
    image: Option<(Object, Option<Object>)>,
    /// Components, bits, width and height of an image.
    form: Option<(usize, u8, u32, u32)>,
}

/// Decodes the data of a stream that may get smaller. `None` for data that
/// stay as they are, such as metadata and filters that are not understood.
fn prepare(objects: &Rewrite<'_, '_>, stream: &Stream) -> Result<Option<Job>> {
    let dict = &stream.dict;
    // Programs that know nothing about PDF look for metadata (14.3.2).
    if stream.is_external() || dict.has_type("Metadata") || stream.data.is_empty() {
        return Ok(None);
    }
    let pipeline = resolved_pipeline(objects, dict, ["Filter", "DecodeParms"])?;
    let general = pipeline.iter().take_while(|spec| is_general(spec.name.as_bytes())).count();
    if pipeline.len() > general + 1 || (general == 0 && !pipeline.is_empty()) {
        return Ok(None);
    }
    let data = telchar_filters::decode_data(&stream.data, &pipeline[..general], &DecodeLimits::default())?;
    let mut job = Job { dict: dict.clone(), data, old: stream.data.len(), image: None, form: None };
    if let [last] = &pipeline[general..] {
        if !is_image_filter(&last.name) || job.data.len() >= stream.data.len() {
            return Ok(None);
        }
        let params = match objects.entry(dict, "DecodeParms")? {
            Object::Array(items) => items.get(general).cloned(),
            _ => None,
        };
        job.image = Some((Object::Name(last.name.clone()), params.filter(|p| *p != Object::Null)));
    } else if dict.get_name("Subtype").is_some_and(|s| *s == "Image") {
        job.form = image_form(objects, dict, &job.data);
    }
    Ok(Some(job))
}

/// The stream with less data, if there is a way.
fn compress(objects: &Rewrite<'_, '_>, stream: &Stream) -> Result<Option<Stream>> {
    Ok(prepare(objects, stream)?.and_then(pack))
}

/// The smallest form of the data, if it is smaller than before.
fn pack(job: Job) -> Option<Stream> {
    let Job { dict, data, old, image, form } = job;
    let with = |filter: Option<Object>, params: Option<Object>, data: Vec<u8>| {
        let mut dict = dict.clone();
        for key in ["Filter", "DecodeParms", "DL", "Length"] {
            dict.remove(key.as_bytes());
        }
        if let Some(filter) = filter {
            dict.set("Filter", filter);
        }
        if let Some(params) = params {
            dict.set("DecodeParms", params);
        }
        Stream::new(dict, data)
    };
    if let Some((filter, params)) = image {
        return Some(with(Some(filter), params, data));
    }
    let mut best = with(Some(Object::name("FlateDecode")), None, encode_zlib(&data, Level::Best));
    if data.len() <= best.data.len() {
        best = with(None, None, data.clone());
    }
    for other in form.map(|form| image_forms(form, &data, &with)).unwrap_or_default() {
        if other.data.len() + 60 < best.data.len() {
            best = other;
        }
    }
    (best.data.len() < old).then_some(best)
}

/// Compresses with all processors, and returns what got smaller. With one
/// processor, or where there are no threads, such as in browsers, this thread
/// does everything.
fn pack_all(jobs: Vec<(ObjectId, Job)>) -> Vec<(ObjectId, Stream)> {
    let mut jobs = jobs;
    // The largest ones first, so that no thread is left alone with one.
    jobs.sort_by_key(|(_, job)| job.data.len());
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(jobs.len());
    if threads < 2 {
        return jobs.into_iter().filter_map(|(id, job)| Some((id, pack(job)?))).collect();
    }
    let queue = std::sync::Mutex::new(jobs);
    let done = std::sync::Mutex::new(Vec::new());
    let work = || {
        loop {
            let next = queue.lock().ok().and_then(|mut queue| queue.pop());
            let Some((id, job)) = next else { break };
            if let (Some(stream), Ok(mut done)) = (pack(job), done.lock()) {
                done.push((id, stream));
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // If a thread cannot start, the others do its work.
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
    done.into_inner().unwrap_or_default()
}

/// Components, bits, width and height of an image whose samples are all
/// there, so that other forms of them can be tried.
fn image_form(objects: &Rewrite<'_, '_>, dict: &Dictionary, data: &[u8]) -> Option<(usize, u8, u32, u32)> {
    let is_mask = objects.entry(dict, "ImageMask").is_ok_and(|o| o == Object::Boolean(true));
    let integer = |key| objects.entry(dict, key).ok().and_then(|o| o.as_integer());
    let colors =
        if is_mask { 1 } else { color_space(objects, dict.get("ColorSpace").unwrap_or(&Object::Null)).ok()?.0 };
    let depth = if is_mask { 1 } else { u8::try_from(integer("BitsPerComponent")?).ok()? };
    let columns = u32::try_from(integer("Width")?).ok()?;
    let rows = u32::try_from(integer("Height")?).ok()?;
    let is_whole = matches!(depth, 1 | 2 | 4 | 8 | 16)
        && row_bytes(columns, colors, depth).checked_mul(rows as usize) == Some(data.len());
    is_whole.then_some((colors, depth, columns, rows))
}

/// Forms of the samples of an image that are often smaller: what differs from
/// the neighbours, and the codes of fax machines.
fn image_forms(
    (colors, depth, columns, rows): (usize, u8, u32, u32),
    data: &[u8],
    with: &dyn Fn(Option<Object>, Option<Object>, Vec<u8>) -> Stream,
) -> Vec<Stream> {
    let mut out = Vec::new();
    let params = PredictorParams { predictor: 15, colors, bits_per_component: depth.into(), columns: columns as usize };
    if let Ok(differences) = encode_png(data, &params) {
        let entries = Dictionary::new()
            .with("Predictor", 15)
            .with("Colors", colors as i64)
            .with("BitsPerComponent", i64::from(depth))
            .with("Columns", i64::from(columns));
        out.push(with(Some(Object::name("FlateDecode")), Some(entries.into()), encode_zlib(&differences, Level::Best)));
    }
    if (colors, depth) == (1, 1) {
        let params = CcittParams::group4(columns, rows);
        if let Ok(codes) = encode_ccitt(data, &params) {
            out.push(with(Some(Object::name("CCITTFaxDecode")), Some(params.to_dict().into()), codes));
        }
    }
    out
}

/// How large images appear on pages.
struct Walk<'w, 'f, 'a> {
    objects: &'w Rewrite<'f, 'a>,
    /// The greatest width and height of images, in points.
    sizes: BTreeMap<ObjectId, (f64, f64)>,
    /// Pages and forms whose content was understood.
    known: BTreeSet<ObjectId>,
    /// The images to which each soft mask belongs. A mask that is an image
    /// by itself as well is among its own.
    owners: BTreeMap<ObjectId, BTreeSet<ObjectId>>,
    forms: usize,
}

impl Walk<'_, '_, '_> {
    fn resources_of_page(&self, page: ObjectId) -> Result<Dictionary> {
        let mut node = match self.objects.get(page)? {
            Some(IndirectBody::Object(Object::Dictionary(page))) => page,
            _ => return Err(err("a page shall be a dictionary (7.7.3.3)")),
        };
        for _ in 0..64 {
            if let Object::Dictionary(resources) = self.objects.entry(&node, "Resources")? {
                return Ok(resources);
            }
            match self.objects.entry(&node, "Parent")? {
                Object::Dictionary(parent) => node = parent,
                _ => break,
            }
        }
        Ok(Dictionary::new())
    }

    /// `None` if something is not understood. The sizes that were found until
    /// then stay, which does no harm, because the images are then in use by
    /// content that is not known.
    fn content(&mut self, data: &[u8], resources: &Dictionary, outer: Matrix, depth: usize) -> Option<()> {
        let operations = parse_content(data).ok()?;
        let named = self.objects.dictionary(resources, "XObject").ok()?;
        let mut matrix = outer;
        let mut saved = Vec::new();
        for operation in &operations {
            match operation.operator.as_slice() {
                b"q" => saved.push(matrix),
                b"Q" => matrix = saved.pop().unwrap_or(matrix),
                b"cm" => {
                    let v: Vec<f64> = operation.operands.iter().filter_map(Object::as_number).collect();
                    let &[a, b, c, d, e, f] = v.as_slice() else { return None };
                    matrix = Matrix { a, b, c, d, e, f }.then(&matrix);
                }
                b"Do" => {
                    let name = operation.operands.first().and_then(Object::as_name)?;
                    let Some(object) = named.get_bytes(name.as_bytes()) else { continue };
                    let Some((id, stream)) = self.objects.stream(object).ok()? else { continue };
                    match stream.dict.get_name("Subtype").map(|s| s.as_bytes()) {
                        Some(b"Image") => self.image(id, &stream, &matrix),
                        Some(b"Form") => self.form(id, &stream, resources, &matrix, depth)?,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Some(())
    }

    fn image(&mut self, id: ObjectId, stream: &Stream, matrix: &Matrix) {
        let (across, down) = (matrix.a.hypot(matrix.b), matrix.c.hypot(matrix.d));
        let mask = self.objects.stream(stream.dict.get("SMask").unwrap_or(&Object::Null)).ok().flatten();
        for part in std::iter::once(id).chain(mask.map(|(id, _)| id)) {
            self.owners.entry(part).or_default().insert(id);
            let size = self.sizes.entry(part).or_insert((0.0, 0.0));
            *size = (size.0.max(across), size.1.max(down));
        }
    }

    fn form(
        &mut self,
        id: ObjectId,
        stream: &Stream,
        around: &Dictionary,
        matrix: &Matrix,
        depth: usize,
    ) -> Option<()> {
        self.forms += 1;
        if depth >= MAX_DEPTH || self.forms > MAX_FORMS {
            return None;
        }
        let own = match self.objects.numbers(&stream.dict, "Matrix").ok()?.as_deref() {
            Some(&[a, b, c, d, e, f]) => Matrix { a, b, c, d, e, f },
            _ => Matrix::IDENTITY,
        };
        let resources = match self.objects.entry(&stream.dict, "Resources").ok()? {
            Object::Dictionary(resources) => resources,
            _ => around.clone(),
        };
        let data = self.objects.decode(stream).ok()?;
        self.content(&data, &resources, own.then(matrix), depth + 1)?;
        self.known.insert(id);
        Some(())
    }
}

/// Everything that content uses whose images have no known size: patterns,
/// glyphs, soft masks, appearances of annotations, templates, and pages that
/// cannot be read. `None` if that could be any image.
fn used_elsewhere(
    objects: &Rewrite<'_, '_>,
    roots: &[(&str, ObjectId)],
    known: &BTreeSet<ObjectId>,
) -> Result<Option<BTreeSet<ObjectId>>> {
    let mut seen = BTreeSet::new();
    let mut queue = Vec::new();
    let is = |dict: &Dictionary, name: &str| dict.get_name("Subtype").is_some_and(|s| *s == name);
    for id in objects.reachable_ids(roots)? {
        let Some(body) = objects.get(id)? else { continue };
        let Some(dict) = body.dictionary() else { continue };
        let paints = match &body {
            IndirectBody::Stream(_) => is(dict, "Form") || dict.contains_key("PatternType"),
            IndirectBody::Object(_) => is(dict, "Type3") || dict.has_type("Page") || dict.has_type("Template"),
        };
        if !paints || known.contains(&id) {
            continue;
        }
        if !dict.contains_key("Resources") {
            // It can use the resources of what is around it.
            let uses_objects = match &body {
                IndirectBody::Stream(stream) => {
                    objects.decode(stream).map_or(true, |data| data.windows(2).any(|w| w == b"Do"))
                }
                IndirectBody::Object(_) => true,
            };
            if uses_objects {
                return Ok(None);
            }
        }
        queue.push(id);
    }
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(body) = objects.get(id)? else { continue };
        let mut found = Vec::new();
        match &body {
            IndirectBody::Object(object) => references(object, &mut found),
            IndirectBody::Stream(stream) => stream.dict.iter().for_each(|(_, o)| references(o, &mut found)),
        }
        for other in found {
            // Not back to the pages, for example from `P` or `Parent`.
            let is_page = match objects.get(other)? {
                Some(IndirectBody::Object(Object::Dictionary(dict))) => {
                    ["Page", "Pages", "Catalog", "StructElem", "StructTreeRoot"].iter().any(|name| dict.has_type(name))
                }
                _ => false,
            };
            if !is_page {
                queue.push(other);
            }
        }
    }
    Ok(Some(seen))
}

fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(dict) => dict.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}

/// An image with fewer samples. `None` if this kind of image has to stay as
/// it is: samples that are no amounts, such as indices, and those that stand for
/// transparent places.
fn reduce(
    objects: &Rewrite<'_, '_>,
    stream: &Stream,
    (width, height): (u32, u32),
    quality: u8,
) -> Result<Option<Stream>> {
    let dict = &stream.dict;
    let has_color_key = matches!(objects.entry(dict, "Mask")?, Object::Array(_));
    if has_color_key
        || stream.is_external()
        || objects.entry(dict, "ImageMask")? == Object::Boolean(true)
        || objects.entry(dict, "BitsPerComponent")?.as_integer().is_some_and(|b| b != 8)
    {
        return Ok(None);
    }
    let pipeline = resolved_pipeline(objects, dict, ["Filter", "DecodeParms"])?;
    let is_photo = match pipeline.last().map(|spec| spec.name.as_bytes()) {
        Some(b"DCTDecode") => true,
        Some(name) if !is_general(name) => return Ok(None),
        _ => false,
    };
    let space = objects.resolve(dict.get("ColorSpace").unwrap_or(&Object::Null))?;
    let family = match &space {
        Object::Array(items) => items.first().map(|o| objects.resolve(o)).transpose()?,
        other => Some(other.clone()),
    };
    if family.as_ref().and_then(Object::as_name).is_none_or(|name| *name == "Indexed") {
        return Ok(None);
    }
    let components = color_space(objects, &space)?.0;
    let samples = Samples::read(objects, stream, components, Some(8))?;
    let data = average(&samples, width, height);

    let mut dict = dict.clone();
    for key in ["Filter", "DecodeParms", "DL", "Length"] {
        dict.remove(key.as_bytes());
    }
    dict.set("Width", width);
    dict.set("Height", height);
    dict.set("BitsPerComponent", 8);
    if is_photo && matches!(components, 1 | 3 | 4) {
        // Colour differences only make sense for three colours of light.
        let is_rgb = family
            .as_ref()
            .and_then(Object::as_name)
            .is_some_and(|name| *name == "ICCBased" || *name == "DeviceRGB" || *name == "CalRGB");
        let options = JpegOptions { quality, rgb: is_rgb, subsample: is_rgb };
        let data = encode_jpeg(&JpegSamples { width, height, components, samples: data }, &options)?;
        dict.set("Filter", Object::name("DCTDecode"));
        return Ok(Some(Stream::new(dict, data)));
    }
    let plain = Stream::new(dict, data);
    Ok(Some(compress(objects, &plain)?.unwrap_or(plain)))
}

/// For each new sample, the old ones that it covers, with their shares.
fn shares(old: u32, new: u32) -> Vec<Vec<(usize, f64)>> {
    let step = f64::from(old) / f64::from(new);
    (0..new)
        .map(|i| {
            let (from, to) = (f64::from(i) * step, (f64::from(i + 1) * step).min(f64::from(old)));
            let covered = from.floor() as u32..(to.ceil() as u32).min(old);
            let share = |at: u32| (f64::from(at + 1).min(to) - f64::from(at).max(from)) / (to - from);
            covered.map(|at| (at as usize, share(at))).collect()
        })
        .collect()
}

/// Samples with 8 bits, each the average of those in its place.
fn average(samples: &Samples, width: u32, height: u32) -> Vec<u8> {
    let count = samples.components;
    let old_row = samples.width as usize * count;
    let row = width as usize * count;
    let across = shares(samples.width, width);
    let mut out = Vec::with_capacity(row * height as usize);
    for lines in shares(samples.height, height) {
        let mut sums = vec![0.0; row];
        for (y, part) in lines {
            let line = &samples.data[y * old_row..(y + 1) * old_row];
            for (pixel, columns) in sums.chunks_exact_mut(count).zip(&across) {
                for (x, share) in columns {
                    for (sum, value) in pixel.iter_mut().zip(&line[x * count..]) {
                        *sum += f64::from(*value) * share * part;
                    }
                }
            }
        }
        out.extend(sums.iter().map(|sum| sum.round().clamp(0.0, 255.0) as u8));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_keep_the_brightness() {
        let data = vec![0, 100, 200, 100, 50, 50, 50, 50, 0, 0, 0, 0];
        let samples = Samples { data, width: 4, height: 3, components: 1, bits: 8 };
        assert_eq!(average(&samples, 2, 3), [50, 150, 50, 50, 0, 0]);
        assert_eq!(average(&samples, 4, 3), samples.data);
        // 600 / 12 samples.
        assert_eq!(average(&samples, 1, 1), [50]);
        let flat = Samples { data: vec![77; 7 * 5 * 3], width: 7, height: 5, components: 3, bits: 8 };
        assert!(average(&flat, 3, 2).iter().all(|v| *v == 77));
    }

    #[test]
    fn shares_are_complete() {
        for (old, new) in [(10, 3), (7, 7), (1000, 999), (5, 1)] {
            for columns in shares(old, new) {
                let sum: f64 = columns.iter().map(|c| c.1).sum();
                assert!((sum - 1.0).abs() < 1e-9);
            }
        }
    }
}
