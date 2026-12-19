//! How long the fonts of a file take to read, and pages to draw:
//!
//! ```text
//! cargo run --release -p telchar-render --example font_times -- <file.pdf> [<pages>]
//! ```
//!
//! Every time is the shortest of some rounds. `one by one` calls `render_page`,
//! which reads fonts once for a document, and `preview` also keeps glyphs. The
//! last line changes if any picture does.
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};
use telchar_document::{Document, DrawnFont};
use telchar_render::{Preview, RenderOptions, render_page};
use telchar_syntax::{Dictionary, IndirectBody, Object};

fn shortest(rounds: usize, mut work: impl FnMut()) -> Duration {
    let time = |()| {
        let start = Instant::now();
        work();
        start.elapsed()
    };
    std::iter::repeat_n((), rounds).map(time).min().unwrap_or_default()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let pages = doc.pages().unwrap();
    let count = args.get(2).map_or(20, |n| n.parse().unwrap()).min(pages.len());
    // Pages from all parts of the file.
    let pages: Vec<_> = pages.iter().step_by((pages.len() / count).max(1)).take(count).collect();

    let mut seen = BTreeSet::new();
    let mut fonts: Vec<(Duration, String, Dictionary)> = Vec::new();
    for page in &pages {
        let Ok(Object::Dictionary(dict)) = doc.file().resolve(page.resources.get("Font").unwrap_or(&Object::Null))
        else {
            continue;
        };
        for id in dict.iter().filter_map(|(_, value)| value.as_reference()) {
            if let (true, Ok(Some(IndirectBody::Object(Object::Dictionary(font))))) =
                (seen.insert(id), doc.file().get(id))
            {
                let name = font
                    .get_name("BaseFont")
                    .map_or_else(String::new, |n| String::from_utf8_lossy(n.as_bytes()).into_owned());
                fonts.push((shortest(5, || drop(DrawnFont::read(&doc, &font))), name, font));
            }
        }
    }
    let total: Duration = fonts.iter().map(|f| f.0).sum();
    println!("{} fonts read in {total:.1?}", fonts.len());
    fonts.sort_by_key(|font| std::cmp::Reverse(font.0));
    for (time, name, _) in fonts.iter().take(5) {
        println!("  {time:.2?} {name}");
    }

    let options = RenderOptions::default();
    let mut hasher = DefaultHasher::new();
    for page in &pages {
        if let Ok(picture) = render_page(&doc, page, &options) {
            picture.pixels.hash(&mut hasher);
            picture.warnings.len().hash(&mut hasher);
        }
    }
    let single: Duration = pages.iter().map(|page| shortest(3, || drop(render_page(&doc, page, &options)))).sum();
    let preview = shortest(3, || {
        let mut preview = Preview::new(options.clone());
        for page in &pages {
            let _ = preview.draw_page(&doc, page);
        }
    });
    let per_page = |time: Duration| time / u32::try_from(pages.len()).unwrap();
    println!("{} pages, each: one by one {:.2?}, preview {:.2?}", pages.len(), per_page(single), per_page(preview));
    println!("pictures {:016x}", hasher.finish());
}
