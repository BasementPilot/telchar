//! Prints the glyphs that lines of text get, from left to right, for
//! cross-checking with other shaping engines: `font.ttf text.txt`, for a font
//! collection with the number of the font at the end. Each glyph is printed with its place from the start of the line in font units:
//! `glyph,x,y`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::{Font, Shaping};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&args[1]).unwrap();
    let font = match args.get(3) {
        Some(index) => Font::from_collection(data, index.parse().unwrap()),
        None => Font::parse(data),
    };
    let font = font.unwrap();
    println!("{}", font.metrics().units_per_em);
    for line in std::fs::read_to_string(&args[2]).unwrap().lines() {
        match font.shape(line, &Shaping::default()) {
            Ok(run) => {
                let glyphs = run.left_to_right();
                let places = glyphs.iter().map(|g| format!("{},{},{}", g.glyph, g.x, g.y));
                println!("{}", places.collect::<Vec<_>>().join(" "));
            }
            Err(error) => println!("error: {error}"),
        }
    }
}
