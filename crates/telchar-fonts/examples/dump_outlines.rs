//! Prints the advance, the kerning with the next glyph and the outline of
//! every glyph, for cross-checking with other font engines. Values of axes
//! can follow the path: `font.ttf wght=650`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::{Font, Segment};

fn main() {
    let mut args = std::env::args().skip(1);
    let data = std::fs::read(args.next().unwrap()).unwrap();
    let mut font = Font::parse(data).unwrap();
    let values: Vec<([u8; 4], f64)> = args
        .map(|arg| {
            let (tag, value) = arg.split_once('=').unwrap();
            (tag.as_bytes().try_into().unwrap(), value.parse().unwrap())
        })
        .collect();
    if !values.is_empty() {
        font = font.instance(&values).unwrap();
    }
    let m = font.metrics();
    println!("metrics {} {} {} {} {}", m.ascent, m.descent, m.cap_height, m.x_height, m.weight);
    println!("name {}", font.postscript_name().unwrap_or("-"));
    let count = font.num_glyphs();
    for glyph in 0..count {
        print!("{glyph} {} {}", font.advance(glyph), font.kerning(glyph, (glyph + 1) % count));
        for segment in font.outline(glyph).unwrap().segments {
            let (letter, points) = match &segment {
                Segment::Move(p) => ('M', p.as_slice()),
                Segment::Line(p) => ('L', p.as_slice()),
                Segment::Curve(p) => ('C', p.as_slice()),
            };
            print!(" {letter}");
            points.iter().for_each(|v| print!(" {v:.3}"));
        }
        println!();
    }
}
