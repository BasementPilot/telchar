//! Makes a PDF file with a page for each picture, as large as the
//! picture says or with 96 pixels per inch. All pages of TIFF files are
//! included, for example scans.
//!
//! `cargo run -p telchar --example from_images -- <new.pdf> <picture>...`
//!
//! `tools/verify_image_files.py` does it with many pictures and looks at the
//! result.
use telchar::document::{DocumentBuilder, ImageSource, PageBuilder, Rect, TiffFile};
use telchar::images::is_tiff;

fn add(doc: &mut DocumentBuilder, image: &ImageSource, (x, y): (f64, f64)) -> telchar::Result<()> {
    let (width, height) = image.size();
    let (width, height) = (f64::from(width) * 72.0 / x, f64::from(height) * 72.0 / y);
    let id = doc.add_image(image)?;
    let mut page = PageBuilder::new(Rect::from_size(width, height));
    page.draw_image(id, 0.0, 0.0, width, height);
    doc.add_page(page)?;
    Ok(())
}

fn main() -> telchar::Result<()> {
    let mut arguments = std::env::args().skip(1);
    let Some(output) = arguments.next() else {
        println!("usage: from_images <new.pdf> <picture>...");
        return Ok(());
    };
    let mut doc = DocumentBuilder::new();
    for path in arguments {
        let data = std::fs::read(&path)?;
        if is_tiff(&data) {
            let file = TiffFile::parse(&data)?;
            for page in 0..file.page_count() {
                let resolution = file.resolution(page).unwrap_or((96.0, 96.0));
                add(&mut doc, &ImageSource::tiff_page(&file, page)?, resolution)?;
            }
        } else {
            add(&mut doc, &ImageSource::from_bytes(&data)?, (96.0, 96.0))?;
        }
    }
    std::fs::write(&output, doc.finish()?)?;
    println!("wrote {output}");
    Ok(())
}
