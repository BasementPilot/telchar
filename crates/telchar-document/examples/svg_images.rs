//! Writes a page with SVG images, for `tools/verify_svg.py`.
//!
//! `svg_images <output.pdf> <fonts> <image>...`: `<fonts>` has lines with a
//! family (`*` for all others), the weight, `normal` or `italic`, and a file,
//! with tabs between them. Each image is in a cell of 200 points, five in a row,
//! as large as fits, at the top left. What cannot be drawn is named in a line of
//! the output: the number of the image and the error.

use std::collections::BTreeMap;
use std::error::Error;
use telchar_document::{DocumentBuilder, FontId, PageBuilder, Rect, SvgImage};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, output, fonts, files @ ..] = args.as_slice() else {
        return Err("usage: svg_images <output.pdf> <fonts> <image>...".into());
    };
    let mut doc = DocumentBuilder::new();
    let list = std::fs::read_to_string(fonts)?;
    let mut known: BTreeMap<&str, FontId> = BTreeMap::new();
    let height = files.len().div_ceil(5) as f64 * 200.0;
    let mut page = PageBuilder::new(Rect::from_size(1000.0, height));
    for (i, file) in files.iter().enumerate() {
        let mut draw = || -> Result<(), Box<dyn Error>> {
            let mut image = SvgImage::parse(&std::fs::read(file)?)?;
            let lines = if image.has_text() { list.lines() } else { "".lines() };
            for line in lines {
                let parts: Vec<&str> = line.split('\t').collect();
                let [family, weight, style, path] = parts[..] else { continue };
                let font = match known.get(path) {
                    Some(font) => *font,
                    None => doc.add_font(std::fs::read(path)?)?,
                };
                known.insert(path, font);
                if family == "*" {
                    image.default_font(font);
                } else {
                    image.font(family, weight.parse()?, style == "italic", font);
                }
            }
            let (width, height_of) = image.size();
            let scale = 200.0 / width.max(height_of);
            let (x, y) = ((i % 5) as f64 * 200.0, height - (i / 5) as f64 * 200.0);
            let id = doc.add_svg(&image)?;
            page.draw_image(id, x, y - height_of * scale, width * scale, height_of * scale);
            Ok(())
        };
        if let Err(error) = draw() {
            println!("{i}\t{error}");
        }
    }
    doc.add_page(page)?;
    std::fs::write(output, doc.finish()?)?;
    Ok(())
}
