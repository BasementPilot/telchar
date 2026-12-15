//! Prints glyph indices and advances for cross-checking with other font engines.
#![allow(clippy::unwrap_used, missing_docs)]
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let font = telchar_fonts::Font::parse(std::fs::read(path).unwrap()).unwrap();
    for c in "AWiz äßΩЖ€→0.,".chars() {
        let g = font.glyph_index(c).unwrap_or(0);
        println!("{} {} {}", u32::from(c), g, font.advance(g));
    }
}
