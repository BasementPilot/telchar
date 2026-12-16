//! Writes the glyphs of a font with CFF outlines as an OpenType program,
//! like those that form fonts use: `font.otf out.otf`. The glyph with the
//! index 5 is named `g5`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::{Font, open_type_with_names};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let font = Font::parse(std::fs::read(&args[0]).unwrap()).unwrap();
    let names: Vec<_> = (1..font.num_glyphs()).rev().map(|g| (format!("g{g}"), g)).collect();
    std::fs::write(&args[1], open_type_with_names(&font, "ABCDEF+Test", &names).unwrap()).unwrap();
}
