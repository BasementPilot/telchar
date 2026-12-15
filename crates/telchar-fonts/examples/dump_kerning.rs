//! Prints pair kerning for cross-checking with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let font = telchar_fonts::Font::parse(std::fs::read(path).unwrap()).unwrap();
    let chars: Vec<char> = "AVTWYLPFoaeyvw.,-Ä".chars().collect();
    for &a in &chars {
        for &b in &chars {
            let (ga, gb) = (font.glyph_index(a).unwrap(), font.glyph_index(b).unwrap());
            println!("{ga} {gb} {}", font.kerning(ga, gb));
        }
    }
}
