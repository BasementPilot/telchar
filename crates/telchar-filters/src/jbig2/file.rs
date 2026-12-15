//! JBIG2 files (ITU-T T.88, Annex D), and their pages as PDF has them.

use super::segment::{END_OF_FILE, END_OF_PAGE, END_OF_STRIPE, Header, PAGE_INFORMATION, UNKNOWN, colours, no_page};
use super::{Reader, bad};
use telchar_syntax::Result;

/// A page of a JBIG2 file, in the form that PDF files contain (7.4.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jbig2Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The segments of the page.
    pub data: Vec<u8>,
    /// The segments for several pages, for the stream `JBIG2Globals`. They
    /// are the same for all pages of a file.
    pub globals: Option<Vec<u8>>,
}

/// The first bytes of JBIG2 files (D.4.1).
const FILE_ID: [u8; 8] = [0x97, 0x4A, 0x42, 0x32, 0x0D, 0x0A, 0x1A, 0x0A];

impl Jbig2Image {
    /// Whether the data begin like a JBIG2 file.
    #[must_use]
    pub fn is_file(data: &[u8]) -> bool {
        data.starts_with(&FILE_ID)
    }

    /// Takes a page, counted from 1, from a JBIG2 file (T.88, Annex D). The
    /// segments are not decoded; [`decode_jbig2`](super::decode_jbig2) finds
    /// out whether they are valid.
    pub fn from_file(file: &[u8], page: u32) -> Result<Self> {
        if !Self::is_file(file) {
            return Err(bad("this is not a JBIG2 file (T.88, D.4.1)"));
        }
        if page == 0 {
            return Err(bad("pages of JBIG2 files are counted from 1"));
        }
        let segments = read_segments(file)?;
        let (mut own, mut globals, mut size, mut rows) = (Vec::new(), Vec::new(), None, 0);
        for (header, data) in &segments {
            if matches!(header.kind, END_OF_PAGE | END_OF_FILE) {
                continue;
            }
            if header.page == 0 {
                globals.extend_from_slice(&header.bytes);
                globals.extend_from_slice(data);
                continue;
            }
            if header.page != page {
                continue;
            }
            let mut reader = Reader::new(data);
            match header.kind {
                PAGE_INFORMATION => size = Some((reader.u32()?, reader.u32()?)),
                END_OF_STRIPE => rows = reader.u32()?.saturating_add(1),
                _ => {}
            }
            // In PDF, the page always has the number 1.
            let start = own.len() + header.page_at.0;
            own.extend_from_slice(&header.bytes);
            match header.page_at.1 {
                true => own[start..start + 4].copy_from_slice(&[0, 0, 0, 1]),
                false => own[start] = 1,
            }
            own.extend_from_slice(data);
        }
        let (width, height) = size.ok_or_else(|| bad(format!("the JBIG2 file has no page {page}")))?;
        let height = if height == UNKNOWN { rows } else { height };
        if width == 0 || height == 0 {
            return Err(bad("the page of the JBIG2 file is empty"));
        }
        Ok(Self { width, height, data: own, globals: (!globals.is_empty()).then_some(globals) })
    }

    /// Takes data in the form that PDF files contain: the segments of one
    /// page, without a file header, and the global ones. As for files, the
    /// segments are not decoded.
    pub fn from_segments(data: Vec<u8>, globals: Option<Vec<u8>>) -> Result<Self> {
        let mut reader = Reader::new(globals.as_deref().unwrap_or(&[]));
        while !reader.rest().is_empty() {
            let header = Header::read(&mut reader)?;
            header.data(&mut reader)?;
            if header.page != 0 || header.kind == END_OF_FILE {
                return Err(bad("JBIG2Globals shall only have global segments (Table 12)"));
            }
        }
        let (mut size, mut rows, mut reader) = (None, 0, Reader::new(&data));
        while !reader.rest().is_empty() {
            let header = Header::read(&mut reader)?;
            let mut content = Reader::new(header.data(&mut reader)?);
            match header.kind {
                END_OF_PAGE | END_OF_FILE => {
                    return Err(bad("JBIG2 data in PDF shall not have segments for the end of a page or file (7.4.7)"));
                }
                _ if header.page != 1 => {
                    return Err(bad("the segments of JBIG2 data in PDF shall have page 1 (7.4.7)"));
                }
                PAGE_INFORMATION => size = Some((content.u32()?, content.u32()?)),
                END_OF_STRIPE => rows = content.u32()?.saturating_add(1),
                _ => {}
            }
        }
        let (width, height) = size.ok_or_else(no_page)?;
        let height = if height == UNKNOWN { rows } else { height };
        if width == 0 || height == 0 {
            return Err(bad("the page of the JBIG2 data is empty"));
        }
        Ok(Self { width, height, data, globals })
    }
}

fn read_segments(file: &[u8]) -> Result<Vec<(Header, &[u8])>> {
    let mut reader = Reader { data: file, at: FILE_ID.len() };
    let flags = reader.u8()?;
    if flags & 2 == 0 {
        // The number of pages.
        reader.u32()?;
    }
    if flags & 8 != 0 {
        return Err(colours());
    }
    let mut segments = Vec::new();
    if flags & 1 == 1 {
        while !reader.rest().is_empty() {
            let header = Header::read(&mut reader)?;
            let data = header.data(&mut reader)?;
            segments.push((header, data));
        }
        return Ok(segments);
    }
    // Random access: all headers precede the data (D.2).
    let mut headers: Vec<Header> = Vec::new();
    while headers.last().is_none_or(|header| header.kind != END_OF_FILE) {
        headers.push(Header::read(&mut reader)?);
    }
    for header in headers {
        let data = header.data(&mut reader)?;
        segments.push((header, data));
    }
    Ok(segments)
}
