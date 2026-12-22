//! QR codes, Micro QR, Data Matrix, Aztec and PDF417 codes, and barcodes: which modules are dark. Drawing
//! them is the work of others, for example of `ContentBuilder::draw_barcode`
//! in `telchar-document`.
//!
//! ```
//! use telchar_barcodes::{Barcode, QrOptions};
//!
//! let code = Barcode::qr_code("https://example.org/", &QrOptions::default())?;
//! assert_eq!((code.width(), code.height()), (25, 25));
//! // The corner of a finder pattern.
//! assert!(code.is_dark(0, 0) && !code.is_dark(7, 7));
//!
//! // The check digit is added.
//! assert_eq!(Barcode::ean_13("400638133393")?.text(), "4006381333931");
//! # Ok::<(), telchar_syntax::Error>(())
//! ```
#![forbid(unsafe_code)]

mod aztec;
mod data_matrix;
mod databar;
mod gs1;
mod linear;
mod micro_qr;
mod payment;
mod pdf417;
mod qr;
mod reed_solomon;

pub use aztec::AztecOptions;
pub use data_matrix::DataMatrixShape;
pub use gs1::gs1_digital_link;
pub use payment::{
    CreditTransfer, SwissCurrency, SwissParty, SwissPayment, creditor_reference, is_creditor_reference, is_iban,
    qr_reference,
};
pub use pdf417::Pdf417Options;
pub use qr::{QrLevel, QrOptions};

use telchar_syntax::{Error, ErrorKind};

/// What a code looks like, in modules. A module is the smallest square of a
/// matrix code, or the width of the thinnest bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Barcode {
    width: usize,
    /// 1 for bars, which have any height.
    height: usize,
    /// Row by row, from the top left corner.
    modules: Vec<bool>,
    quiet_zone: (usize, usize),
    text: String,
    /// The side of a finder pattern, 0 if there are none.
    finder: usize,
    logo_space: usize,
}

impl Barcode {
    /// A matrix code with the same quiet zone on all sides.
    fn matrix(width: usize, modules: Vec<bool>, quiet_zone: usize, text: String) -> Self {
        let height = modules.len() / width.max(1);
        Self { width, height, modules, quiet_zone: (quiet_zone, quiet_zone), text, finder: 0, logo_space: 0 }
    }

    fn bars(modules: Vec<bool>, quiet_zone: (usize, usize), text: String) -> Self {
        Self { width: modules.len(), height: 1, modules, quiet_zone, text, finder: 0, logo_space: 0 }
    }

    /// The number of columns, without the quiet zone.
    #[must_use]
    pub fn width(&self) -> usize {
        self.width
    }

    /// The number of rows, without the quiet zone. 1 for codes of bars, which
    /// are drawn as high as necessary.
    #[must_use]
    pub fn height(&self) -> usize {
        self.height
    }

    /// Whether the code consists of bars.
    #[must_use]
    pub fn is_linear(&self) -> bool {
        self.height == 1
    }

    /// How many light modules have to be left and right of the code. Matrix
    /// codes need as many above and below. Readers may not find a code without
    /// them.
    #[must_use]
    pub fn quiet_zone(&self) -> (usize, usize) {
        self.quiet_zone
    }

    /// The text for people, which is usually below bars: with check digits,
    /// and with the application identifiers of GS1 in parentheses.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The side of the light square in the middle that is free for a logo, in
    /// modules. 0 without [`QrOptions::logo_percent`].
    #[must_use]
    pub fn logo_space(&self) -> usize {
        self.logo_space
    }

    /// The three finder patterns in the corners of a QR code, or the only one of
    /// a Micro QR code, and everything else, to draw them at the same place in
    /// different colours. Other codes have no such patterns: the first part is
    /// without dark modules.
    #[must_use]
    pub fn split_finders(&self) -> (Self, Self) {
        let is_finder = |at: usize| {
            let (x, y) = (at % self.width, at / self.width);
            let (left, right) = (x < self.finder, x + self.finder >= self.width);
            let (top, bottom) = (y < self.finder, y + self.finder >= self.height);
            // The smallest QR code has 21 modules, the largest Micro QR code 17.
            let several = self.width >= 3 * self.finder;
            top && left || several && (top && right || bottom && left)
        };
        let part = |finders: bool| {
            let modules = self.modules.iter().enumerate().map(|(at, &dark)| dark && is_finder(at) == finders);
            Self { modules: modules.collect(), ..self.clone() }
        };
        (part(true), part(false))
    }

    /// Whether a module is dark. The row 0 is at the top. Everything outside
    /// of the code is light.
    #[must_use]
    pub fn is_dark(&self, column: usize, row: usize) -> bool {
        column < self.width && self.modules.get(row * self.width + column).copied().unwrap_or(false)
    }

    /// The outlines of the dark areas, with the corners as column and row,
    /// counted from the top left corner of the code. Those around an area go
    /// clockwise, those around holes the other way, so that both rules for
    /// filling paths give the same. There are no lines between modules, which
    /// some programs would show as thin gaps.
    #[must_use]
    pub fn outlines(&self) -> Vec<Vec<(usize, usize)>> {
        const STEPS: [(isize, isize); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        let columns = self.width + 1;
        // The edges that begin at each corner: right, down, left, up. The dark
        // side is on the right hand.
        let mut edges = vec![[false; 4]; columns * (self.height + 1)];
        let dark = |x: usize, y: usize, dx: isize, dy: isize| match (x.checked_add_signed(dx), y.checked_add_signed(dy))
        {
            (Some(x), Some(y)) => self.is_dark(x, y),
            _ => false,
        };
        for y in 0..self.height {
            for x in (0..self.width).filter(|&x| self.is_dark(x, y)) {
                for (direction, (dx, dy), corner) in [
                    (0, (0, -1), y * columns + x),
                    (1, (1, 0), y * columns + x + 1),
                    (2, (0, 1), (y + 1) * columns + x + 1),
                    (3, (-1, 0), (y + 1) * columns + x),
                ] {
                    edges[corner][direction] = !dark(x, y, dx, dy);
                }
            }
        }
        let mut outlines = Vec::new();
        // Every outline has an edge to the right.
        for start in 0..edges.len() {
            if !edges[start][0] {
                continue;
            }
            let (mut at, mut direction) = (start, 0);
            let mut outline = vec![(at % columns, at / columns)];
            while std::mem::take(&mut edges[at][direction]) {
                let (dx, dy) = STEPS[direction];
                let next = at.checked_add_signed(dx + dy * columns as isize);
                at = next.filter(|&next| next < edges.len()).unwrap_or(start);
                // Areas that only touch at a corner are separate.
                let turns = [(direction + 1) % 4, direction, (direction + 3) % 4];
                let Some(turn) = turns.into_iter().find(|&d| edges[at][d]) else { break };
                if turn != direction {
                    outline.push((at % columns, at / columns));
                }
                direction = turn;
            }
            outlines.push(outline);
        }
        outlines
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::OutOfRange, message)
}

fn too_long(code: &str) -> Error {
    Error::new(ErrorKind::LimitExceeded, format!("the text is too long for this {code}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines() {
        // A ring with a module in it, and one that touches the ring.
        let picture = "#####.\n#...#.\n#.#.#.\n#...#.\n#####.\n.....#";
        let modules: Vec<bool> = picture.lines().flat_map(|l| l.bytes().map(|b| b == b'#')).collect();
        let code = Barcode::matrix(6, modules, 1, String::new());
        let outlines = code.outlines();
        assert_eq!(outlines[0], [(0, 0), (5, 0), (5, 5), (0, 5)]);
        assert_eq!(outlines[1], [(2, 2), (3, 2), (3, 3), (2, 3)]);
        assert_eq!(outlines.len(), 4);
        assert!(outlines.contains(&vec![(5, 5), (6, 5), (6, 6), (5, 6)]));
        // The hole goes the other way round. The sum of the areas is the
        // number of dark modules.
        let area = |outline: &[(usize, usize)]| {
            let next = outline.iter().cycle().skip(1);
            let twice = outline.iter().zip(next).map(|(a, b)| (a.0 * b.1) as i64 - (b.0 * a.1) as i64).sum::<i64>();
            twice / 2
        };
        assert_eq!(outlines.iter().map(|o| area(o)).collect::<Vec<_>>().iter().sum::<i64>(), 18);
        assert!(outlines.iter().any(|o| area(o) == -9));
    }
}
