//! Generates pictures of a page that is in no file: a small preview, one in
//! the size of the screen and one for print, and then the file with the same
//! page. The pictures are `examples/output/render-*.png`, the file is
//! `examples/output/render.pdf`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, ImageSource, PageBox, PageBuilder, Rect, mm};
use telchar::render::{RenderOptions, Size, render_unwritten};

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(format!("{root}/fonts/Inter-Regular.ttf"))?)?;
    let image = doc.add_image(&ImageSource::from_bytes(&std::fs::read(format!("{root}/images/rgb.jpg"))?)?)?;

    // A card of 85 x 55 mm with a bleed of 3 mm.
    let mut page = PageBuilder::new(Rect::from_size(mm(91.0), mm(61.0)));
    let trim = Rect { llx: mm(3.0), lly: mm(3.0), urx: mm(88.0), ury: mm(58.0) };
    page.set_box(PageBox::Trim, trim);
    page.content().fill_rgb(0.1, 0.2, 0.35).rect(0.0, 0.0, mm(34.0), mm(61.0)).fill(FillRule::NonZero);
    page.content().fill_rgb(0.95, 0.55, 0.15).rect(mm(34.0), 0.0, mm(1.5), mm(61.0)).fill(FillRule::NonZero);
    page.draw_image(image, mm(9.0), mm(22.0), mm(19.0), mm(19.0));
    page.content().fill_gray(0.1);
    page.draw_text(&mut doc, inter, 17.0, mm(41.0), mm(42.0), "Telchar")?;
    page.draw_text(&mut doc, inter, 8.0, mm(41.0), mm(36.0), "Eine Seite, viele Größen")?;
    page.draw_text(&mut doc, inter, 6.0, mm(41.0), mm(10.0), "PDF 2.0 · ISO 32000-2")?;

    let output = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output");
    std::fs::create_dir_all(output)?;
    for (name, size) in
        [("preview", Size::Fit { width: 120, height: 120 }), ("screen", Size::Dpi(96.0)), ("print", Size::Dpi(300.0))]
    {
        // Viewers show the cut card.
        let options = RenderOptions { size, page_box: Some(PageBox::Trim), ..RenderOptions::default() };
        let picture = render_unwritten(&doc, &page, &options)?;
        assert!(picture.warnings.is_empty(), "{:?}", picture.warnings);
        std::fs::write(format!("{output}/render-{name}.png"), picture.to_png()?)?;
        println!("render-{name}.png: {} x {} pixels, {:.0} dpi", picture.width, picture.height, picture.dpi);
    }
    doc.add_page(page)?;
    let path = format!("{output}/render.pdf");
    std::fs::write(&path, doc.finish()?)?;
    println!("wrote {path}");
    Ok(())
}
