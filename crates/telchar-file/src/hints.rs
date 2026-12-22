//! Hint tables of linearized files (F.4), written and read.

use crate::linearize::Category;
use std::collections::BTreeMap;
use telchar_syntax::{Dictionary, Error, ErrorKind, Result, Stream};

/// Denominator for the positions of shared objects in page contents
/// (Table F.3 item 13). Finer steps would be meaningless (Table F.4 NOTE).
pub(crate) const DENOMINATOR: u32 = 16;

/// Writes fields of any width, high-order bit first (F.4.1).
#[derive(Debug, Default)]
struct Bits {
    out: Vec<u8>,
    used: u32,
}

impl Bits {
    fn push(&mut self, value: u32, width: u32) {
        for bit in (0..width).rev() {
            if self.used == 0 {
                self.out.push(0);
            }
            if let Some(last) = self.out.last_mut() {
                *last |= ((value >> bit & 1) as u8) << (7 - self.used);
            }
            self.used = (self.used + 1) % 8;
        }
    }

    /// One item for all entries. F.4.1 only says that tables begin at byte
    /// boundaries, but in the files of Adobe every item does, and other
    /// programs rely on it.
    fn column(&mut self, values: impl IntoIterator<Item = u32>, width: u32) {
        values.into_iter().for_each(|v| self.push(v, width));
        self.used = 0;
    }

    /// Every hint table begins at a byte boundary.
    fn finish(self) -> Vec<u8> {
        self.out
    }
}

fn width(value: u32) -> u32 {
    32 - value.leading_zeros()
}

/// The least value, and the number of bits for the difference to the
/// greatest.
fn range(values: impl Iterator<Item = u32> + Clone) -> (u32, u32) {
    let least = values.clone().min().unwrap_or(0);
    (least, width(values.max().unwrap_or(0) - least))
}

/// Adjacent objects: number and location of the first, count and length.
/// Locations ignore the hint stream (F.4.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) number: u32,
    pub(crate) location: u32,
    pub(crate) count: u32,
    pub(crate) length: u32,
}

/// The measurements of a page for Tables F.3 and F.4.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PageHint {
    pub(crate) objects: u32,
    pub(crate) length: u32,
    pub(crate) content_offset: u32,
    pub(crate) content_length: u32,
    /// Shared object identifiers and numerators.
    pub(crate) shared: Vec<(u32, u32)>,
}

/// Everything that the hint tables state.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Hints {
    /// The location of the first page's page object.
    pub(crate) first_location: u32,
    pub(crate) pages: Vec<PageHint>,
    /// The number of objects and the length of each group of the first page,
    /// and of the shared objects section.
    pub(crate) first_groups: Vec<(u32, u32)>,
    pub(crate) shared_groups: Vec<(u32, u32)>,
    /// Number and location of the first object of that section.
    pub(crate) shared: (u32, u32),
    pub(crate) categories: BTreeMap<Category, (Group, Vec<u32>)>,
    /// Number and location of the first object of the embedded file streams,
    /// and the group of each stream.
    pub(crate) file_start: (u32, u32),
    pub(crate) files: Vec<FileHint>,
    pub(crate) thumbnails: Option<ThumbnailHints>,
    /// The width of shared object identifiers (Table F.3 item 11).
    pub(crate) identifier_bits: u32,
}

/// The group of an embedded file stream (Table F.12).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileHint {
    pub(crate) stream: u32,
    pub(crate) objects: u32,
    pub(crate) length: u32,
    pub(crate) shared: Vec<u32>,
}

/// The thumbnail images (F.4.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ThumbnailHints {
    /// Number and location of the first object.
    pub(crate) start: (u32, u32),
    /// For every image the number of pages without one before it, the number
    /// of its objects, and their length.
    pub(crate) images: Vec<(u32, u32, u32)>,
    pub(crate) shared: Group,
}

/// The tables of F.4.5 and F.4.6, and whether they list shared objects.
const CATEGORIES: [(&str, Category, bool); 8] = [
    ("O", Category::Outline, false),
    ("A", Category::Threads, false),
    ("E", Category::Destinations, false),
    ("V", Category::Form, true),
    ("I", Category::Information, false),
    ("C", Category::Structure, true),
    ("L", Category::PageLabels, false),
    ("R", Category::Renditions, true),
];

impl Hints {
    /// The hint stream (F.3.6) before compression, and where the tables that
    /// do not concern pages begin.
    pub(crate) fn stream(&self) -> (Stream, usize) {
        let mut data = self.page_table();
        let mut dict = Dictionary::new();
        let shared = self.shared_table();
        let split = data.len() + shared.len();
        let mut add = |key: &'static str, table: Vec<u8>| {
            dict.set(key, data.len());
            data.extend(table);
        };
        add("S", shared);
        if let Some(thumbnails) = &self.thumbnails {
            add("T", thumbnails.table());
        }
        for (key, category, extended) in CATEGORIES {
            let Some((group, references)) = self.categories.get(&category) else { continue };
            let mut bits = Bits::default();
            bits.column([group.number, group.location, group.count, group.length], 32);
            if extended {
                bits.push(references.len() as u32, 32);
                let size = width(references.iter().copied().max().unwrap_or(0));
                bits.push(size, 16);
                bits.column(references.iter().copied(), size);
            }
            add(key, bits.finish());
        }
        if !self.files.is_empty() {
            add("B", self.file_table());
        }
        (Stream::new(dict, data), split)
    }

    /// Tables F.3 and F.4.
    fn page_table(&self) -> Vec<u8> {
        let pages = &self.pages;
        let (objects, object_bits) = range(pages.iter().map(|p| p.objects));
        let (length, length_bits) = range(pages.iter().map(|p| p.length));
        let (offset, offset_bits) = range(pages.iter().map(|p| p.content_offset));
        let (content, content_bits) = range(pages.iter().map(|p| p.content_length));
        let references = || pages.iter().flat_map(|p| &p.shared);
        let shared_bits = width(pages.iter().map(|p| p.shared.len() as u32).max().unwrap_or(0));
        let identifier_bits = width(references().map(|r| r.0).max().unwrap_or(0));
        let numerator_bits = width(references().map(|r| r.1).max().unwrap_or(0));
        let mut bits = Bits::default();
        for (value, size) in [
            (objects, 32),
            (self.first_location, 32),
            (object_bits, 16),
            (length, 32),
            (length_bits, 16),
            (offset, 32),
            (offset_bits, 16),
            (content, 32),
            (content_bits, 16),
            (shared_bits, 16),
            (identifier_bits, 16),
            (numerator_bits, 16),
            (DENOMINATOR, 16),
        ] {
            bits.push(value, size);
        }
        bits.column(pages.iter().map(|p| p.objects - objects), object_bits);
        bits.column(pages.iter().map(|p| p.length - length), length_bits);
        bits.column(pages.iter().map(|p| p.shared.len() as u32), shared_bits);
        bits.column(references().map(|r| r.0), identifier_bits);
        bits.column(references().map(|r| r.1), numerator_bits);
        bits.column(pages.iter().map(|p| p.content_offset - offset), offset_bits);
        bits.column(pages.iter().map(|p| p.content_length - content), content_bits);
        bits.finish()
    }

    /// Tables F.5 and F.6.
    fn shared_table(&self) -> Vec<u8> {
        let groups: Vec<(u32, u32)> = self.first_groups.iter().chain(&self.shared_groups).copied().collect();
        let (least, length_bits) = range(groups.iter().map(|g| g.1));
        let count_bits = width(groups.iter().map(|g| g.0).max().unwrap_or(0));
        let mut bits = Bits::default();
        let first_groups = self.first_groups.len() as u32;
        bits.column([self.shared.0, self.shared.1, first_groups, groups.len() as u32], 32);
        bits.push(count_bits, 16);
        bits.push(least, 32);
        bits.push(length_bits, 16);
        bits.column(groups.iter().map(|g| g.1 - least), length_bits);
        // No signatures.
        bits.column(groups.iter().map(|_| 0), 1);
        bits.column(groups.iter().map(|g| g.0 - 1), count_bits);
        bits.finish()
    }

    /// Tables F.11 and F.12.
    fn file_table(&self) -> Vec<u8> {
        let files = &self.files;
        let number_bits = width(files.iter().map(|f| f.stream).max().unwrap_or(0));
        let object_bits = width(files.iter().map(|f| f.objects).max().unwrap_or(0));
        let length_bits = width(files.iter().map(|f| f.length).max().unwrap_or(0));
        let shared_bits = width(files.iter().map(|f| f.shared.len() as u32).max().unwrap_or(0));
        let mut bits = Bits::default();
        bits.column([self.file_start.0, self.file_start.1, files.len() as u32], 32);
        bits.column([number_bits, object_bits, length_bits, shared_bits], 16);
        bits.column(files.iter().map(|f| f.stream), number_bits);
        bits.column(files.iter().map(|f| f.objects), object_bits);
        bits.column(files.iter().map(|f| f.length), length_bits);
        bits.column(files.iter().map(|f| f.shared.len() as u32), shared_bits);
        bits.column(files.iter().flat_map(|f| f.shared.iter().copied()), self.identifier_bits);
        bits.finish()
    }
}

impl ThumbnailHints {
    /// Tables F.7 and F.8.
    fn table(&self) -> Vec<u8> {
        let images = &self.images;
        let gap_bits = width(images.iter().map(|i| i.0).max().unwrap_or(0));
        let (objects, object_bits) = range(images.iter().map(|i| i.1));
        let (length, length_bits) = range(images.iter().map(|i| i.2));
        let mut bits = Bits::default();
        bits.column([self.start.0, self.start.1, images.len() as u32], 32);
        bits.push(gap_bits, 16);
        bits.push(length, 32);
        bits.push(length_bits, 16);
        bits.push(objects, 32);
        bits.push(object_bits, 16);
        bits.column([self.shared.number, self.shared.location, self.shared.count, self.shared.length], 32);
        bits.column(images.iter().map(|i| i.0), gap_bits);
        bits.column(images.iter().map(|i| i.1 - objects), object_bits);
        bits.column(images.iter().map(|i| i.2 - length), length_bits);
        bits.finish()
    }

    fn read(bits: &mut BitReader<'_>) -> Result<Self> {
        let start = (bits.take(32)?, bits.take(32)?);
        let count = bits.take(32)? as usize;
        let gap_bits = bits.take(16)?;
        let (length, length_bits) = (bits.take(32)?, bits.take(16)?);
        let (objects, object_bits) = (bits.take(32)?, bits.take(16)?);
        let shared = bits.group()?;
        let gaps = bits.column(count, gap_bits, 0)?;
        let objects = bits.column(count, object_bits, objects)?;
        let lengths = bits.column(count, length_bits, length)?;
        let images = gaps.into_iter().zip(objects).zip(lengths).map(|((gap, objects), length)| (gap, objects, length));
        Ok(Self { start, images: images.collect(), shared })
    }
}

/// Reads fields of any width. `None` at the end of the data.
struct BitReader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], offset: Option<i64>) -> Result<Self> {
        let offset = offset.and_then(|o| usize::try_from(o).ok()).filter(|&o| o <= data.len());
        let offset = offset.ok_or_else(|| bad("the position of a hint table is missing or outside of the stream"))?;
        Ok(Self { data: &data[offset..], at: 0 })
    }

    fn take(&mut self, width: u32) -> Result<u32> {
        if width > 32 {
            return Err(bad("a field of a hint table is wider than 32 bits"));
        }
        let mut value = 0;
        for _ in 0..width {
            let byte = self.data.get(self.at / 8).ok_or_else(|| bad("a hint table is truncated"))?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    fn group(&mut self) -> Result<Group> {
        let (number, location) = (self.take(32)?, self.take(32)?);
        Ok(Group { number, location, count: self.take(32)?, length: self.take(32)? })
    }

    /// `count` numbers, each with `least` added.
    fn column(&mut self, count: usize, width: u32, least: u32) -> Result<Vec<u32>> {
        // Fields without bits need no data, so the count needs a limit.
        if count > MAX_ENTRIES {
            return Err(bad("a hint table has too many entries"));
        }
        let sum = |v: u32| v.checked_add(least).ok_or_else(|| bad("a value of a hint table overflows"));
        let values = (0..count).map(|_| self.take(width).and_then(sum)).collect();
        self.at = self.at.next_multiple_of(8);
        values
    }
}

/// The greatest number of indirect objects (Annex C.2 of older editions).
const MAX_ENTRIES: usize = 8_388_607;

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

impl Hints {
    /// Reads the page offset and shared object hint tables. `pages` is the
    /// number of pages. [`Hints::read_others`] adds the other tables.
    pub(crate) fn read(dict: &Dictionary, data: &[u8], pages: usize) -> Result<Self> {
        let mut bits = BitReader::new(data, Some(0))?;
        let objects = bits.take(32)?;
        let first_location = bits.take(32)?;
        let object_bits = bits.take(16)?;
        let (length, length_bits) = (bits.take(32)?, bits.take(16)?);
        let (offset, offset_bits) = (bits.take(32)?, bits.take(16)?);
        let (content, content_bits) = (bits.take(32)?, bits.take(16)?);
        let (shared_bits, identifier_bits, numerator_bits) = (bits.take(16)?, bits.take(16)?, bits.take(16)?);
        let _denominator = bits.take(16)?;
        let object_counts = bits.column(pages, object_bits, objects)?;
        let lengths = bits.column(pages, length_bits, length)?;
        let counts = bits.column(pages, shared_bits, 0)?;
        let total = counts.iter().map(|&c| c as usize).sum();
        let identifiers = bits.column(total, identifier_bits, 0)?;
        let numerators = bits.column(total, numerator_bits, 0)?;
        let offsets = bits.column(pages, offset_bits, offset)?;
        let content_lengths = bits.column(pages, content_bits, content)?;
        let mut references = identifiers.into_iter().zip(numerators);
        let pages = (0..pages)
            .map(|i| PageHint {
                objects: object_counts[i],
                length: lengths[i],
                content_offset: offsets[i],
                content_length: content_lengths[i],
                shared: references.by_ref().take(counts[i] as usize).collect(),
            })
            .collect();

        let mut bits = BitReader::new(data, dict.get_integer("S"))?;
        let shared = (bits.take(32)?, bits.take(32)?);
        let (first, all) = (bits.take(32)? as usize, bits.take(32)? as usize);
        let count_bits = bits.take(16)?;
        let (length, length_bits) = (bits.take(32)?, bits.take(16)?);
        if first > all {
            return Err(bad("the shared object hint table has fewer entries than its first part"));
        }
        let lengths = bits.column(all, length_bits, length)?;
        let signatures = bits.column(all, 1, 0)?;
        for _ in signatures.iter().filter(|&&s| s == 1) {
            bits.column(4, 32, 0)?;
        }
        let counts = bits.column(all, count_bits, 1)?;
        let mut first_groups: Vec<(u32, u32)> = counts.into_iter().zip(lengths).collect();
        let shared_groups = first_groups.split_off(first);
        Ok(Self { first_location, pages, first_groups, shared_groups, shared, identifier_bits, ..Self::default() })
    }

    /// Reads the tables that concern the document.
    pub(crate) fn read_others(&mut self, dict: &Dictionary, data: &[u8]) -> Result<()> {
        for (key, category, extended) in CATEGORIES {
            if !dict.contains_key(key) {
                continue;
            }
            let mut bits = BitReader::new(data, dict.get_integer(key))?;
            let group = bits.group()?;
            let mut references = Vec::new();
            if extended {
                let (count, size) = (bits.take(32)? as usize, bits.take(16)?);
                references = bits.column(count, size, 0)?;
            }
            self.categories.insert(category, (group, references));
        }
        if dict.contains_key("T") {
            self.thumbnails = Some(ThumbnailHints::read(&mut BitReader::new(data, dict.get_integer("T"))?)?);
        }
        if dict.contains_key("B") {
            let mut bits = BitReader::new(data, dict.get_integer("B"))?;
            self.file_start = (bits.take(32)?, bits.take(32)?);
            let count = bits.take(32)? as usize;
            let (number_bits, object_bits) = (bits.take(16)?, bits.take(16)?);
            let (length_bits, shared_bits) = (bits.take(16)?, bits.take(16)?);
            let streams = bits.column(count, number_bits, 0)?;
            let objects = bits.column(count, object_bits, 0)?;
            let lengths = bits.column(count, length_bits, 0)?;
            let shared = bits.column(count, shared_bits, 0)?;
            // Without bits, the identifiers do not need data either.
            if shared.iter().map(|&n| n as usize).sum::<usize>() > MAX_ENTRIES {
                return Err(bad("a hint table has too many entries"));
            }
            for i in 0..count {
                let shared = bits.column(shared[i] as usize, self.identifier_bits, 0)?;
                self.files.push(FileHint { stream: streams[i], objects: objects[i], length: lengths[i], shared });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_fields() {
        let mut bits = Bits::default();
        bits.push(0b101, 3);
        bits.push(0x1234, 16);
        bits.push(7, 0);
        bits.push(1, 1);
        assert_eq!(bits.finish(), [0b1010_0010, 0b0100_0110, 0b1001_0000]);
        assert_eq!((width(0), width(1), width(255), width(256), width(u32::MAX)), (0, 1, 8, 9, 32));
        assert_eq!(range([7, 4, 12].into_iter()), (4, 4));
        assert_eq!(range([7, 7].into_iter()), (7, 0));
    }

    #[test]
    fn tables_round_trip() {
        let page = |objects, length, shared| PageHint {
            objects,
            length,
            content_offset: length / 3,
            content_length: length / 7,
            shared,
        };
        let hints = Hints {
            first_location: 1234,
            pages: vec![page(9, 70_000, vec![]), page(2, 300, vec![(0, 3), (5, 17)]), page(3, 301, vec![(6, 0)])],
            first_groups: vec![(4, 100), (1, 2000)],
            shared_groups: vec![(1, 7); 5],
            shared: (77, 8888),
            categories: CATEGORIES
                .iter()
                .map(|&(_, category, extended)| {
                    let group = Group { number: 5, location: 1 << 20, count: 3, length: 700 };
                    (category, (group, if extended { vec![0, 6] } else { Vec::new() }))
                })
                .collect(),
            file_start: (90, 70_000),
            files: vec![
                FileHint { stream: 90, objects: 3, length: 900, shared: vec![] },
                FileHint { stream: 4, objects: 0, length: 0, shared: vec![1, 6] },
            ],
            thumbnails: Some(ThumbnailHints {
                start: (60, 50_000),
                images: vec![(1, 2, 300), (0, 1, 90)],
                shared: Group { number: 63, location: 50_390, count: 1, length: 40 },
            }),
            identifier_bits: 3,
        };
        let (stream, split) = hints.stream();
        let read = |data: &[u8]| {
            let mut read = Hints::read(&stream.dict, data, 3)?;
            read.read_others(&stream.dict, data).map(|()| read)
        };
        assert_eq!(read(&stream.data).unwrap(), hints);
        assert!(Hints::read(&stream.dict, &stream.data[..split], 3).is_ok());
        for end in 0..stream.data.len() {
            assert!(read(&stream.data[..end]).is_err(), "{end}");
        }
        assert!(Hints::read(&Dictionary::new(), &stream.data, 3).is_err());
        assert!(Hints::read(&stream.dict, &stream.data, usize::MAX).is_err());
    }

    #[test]
    fn many_identifiers_without_data() {
        // Three files with 4 million shared objects each, whose identifiers
        // have no bits.
        let mut bits = Bits::default();
        bits.column([1, 0, 3], 32);
        bits.column([0, 0, 0, 23], 16);
        bits.column([4_000_000; 3], 23);
        let dict = Dictionary::new().with("B", 0);
        assert!(Hints::default().read_others(&dict, &bits.finish()).is_err());
    }
}
