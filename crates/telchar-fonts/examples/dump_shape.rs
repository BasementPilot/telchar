//! Prints the glyphs that lines of text get, from left to right, for
//! cross-checking with other shaping engines: `font.ttf text.txt`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::{Font, Shaping};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let font = Font::parse(std::fs::read(&args[1]).unwrap()).unwrap();
    for line in std::fs::read_to_string(&args[2]).unwrap().lines() {
        match font.shape(line, &Shaping::default()) {
            Ok(run) => {
                let mut glyphs: Vec<u16> = run.clusters.iter().flat_map(|c| c.glyphs.iter().copied()).collect();
                if run.right_to_left {
                    glyphs.reverse();
                }
                println!("{}", glyphs.iter().map(u16::to_string).collect::<Vec<_>>().join(" "));
            }
            Err(error) => println!("error: {error}"),
        }
    }
}
