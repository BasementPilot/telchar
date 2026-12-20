//! Writes fonts as font files, so web fonts unpacked:
//! `unpack_fonts <font> <out> [<font> <out>...]`. Of a collection, the font with
//! the number n is written to `<out>.n`. An error is printed.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::Font;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for [from, to] in args.as_chunks().0 {
        let data = std::fs::read(from).unwrap();
        if Font::is_collection(&data) {
            for index in 0.. {
                let Ok(font) = Font::from_collection(data.clone(), index) else { break };
                std::fs::write(format!("{to}.{index}"), font.data()).unwrap();
            }
            continue;
        }
        match Font::parse(data) {
            Ok(font) => std::fs::write(to, font.data()).unwrap(),
            Err(error) => println!("{from}: {error}"),
        }
    }
}
