//! Prints the levels of the characters of each line of a file, and the order
//! in which they are shown, for cross-checking with other implementations of
//! the bidirectional algorithm: `text.txt`. A line has the code points of a
//! paragraph in hexadecimal digits after `L`, `R` or `A`, the direction.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_fonts::bidi::{Directions, visual_order};

fn main() {
    let path = std::env::args().nth(1).unwrap();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let mut fields = line.split(' ');
        let direction = fields.next().unwrap();
        let text: String = fields.map(|f| char::from_u32(u32::from_str_radix(f, 16).unwrap()).unwrap()).collect();
        let directions = match direction {
            "A" => Directions::new(&text),
            other => Directions::with_direction(&text, other == "R"),
        };
        let levels = directions.levels();
        let join = |numbers: Vec<String>| numbers.join(" ");
        let order = visual_order(&levels);
        println!(
            "{}|{}",
            join(levels.iter().map(ToString::to_string).collect()),
            join(order.iter().map(ToString::to_string).collect())
        );
    }
}
