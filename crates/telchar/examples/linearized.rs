//! Generates `examples/output/linearized.pdf` and
//! `examples/output/linearized-objstm.pdf` (with object streams; it opens
//! at page 7): files that viewers can show while they are still loading.
//! `linearized-articles.pdf` also has an article and thumbnail images, and an
//! overflow hint stream.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Article, AttachedFile, ColorSpace, Destination, DocumentBuilder, ImageSource, OutlineItem, PageBuilder, Rect,
    Target, XrefMode,
};
use telchar::images::{self, Image};

const PAGES: usize = 12;

fn book(mode: XrefMode, open_at: usize, articles: bool) -> telchar::Result<Vec<u8>> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    doc.set_linearized(true);
    doc.set_xref_mode(mode)?;
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    doc.set_hint_overflow(articles);
    let size = Rect::a5();
    let article = articles.then(|| doc.add_article(Article::new("All pictures")));
    // One picture for each page, and one that every third page shares.
    let mut picture = |seed: usize| {
        let sample = |i: usize| (i % 64 * 4) as u8 ^ (i / 64 * 2 * (seed + 1)) as u8;
        let image = Image::new(64, 64, images::ColorSpace::Gray, 8, (0..64 * 64).map(sample).collect())?;
        doc.add_image_in(&ImageSource::Raw(image), &ColorSpace::DeviceGray)
    };
    let shared = picture(40)?;
    let own = (0..PAGES).map(&mut picture).collect::<telchar::Result<Vec<_>>>()?;
    for (index, own) in own.into_iter().enumerate() {
        let mut page = PageBuilder::new(size);
        page.draw_text(&mut doc, inter, 20.0, 50.0, 500.0, &format!("Page {}", index + 1))?;
        page.draw_image(own, 50.0, 250.0, 200.0, 200.0);
        if let Some(article) = article {
            page.add_article_part(&mut doc, article, Rect::new(50.0, 250.0, 250.0, 450.0))?;
            // The picture itself is small enough. The first page has none.
            if index > 0 {
                page.set_thumbnail(if index % 3 == 1 { shared } else { own });
            }
        }
        if index % 3 == 1 {
            page.draw_image(shared, 50.0, 60.0, 150.0, 150.0);
        }
        let next = Target::Destination(Destination::page_top((index + 1) % PAGES, size.height()));
        page.draw_text(&mut doc, inter, 12.0, 320.0, 40.0, "Next page")?;
        page.add_link(Rect::new(318.0, 34.0, 390.0, 54.0), next);
        doc.add_page(page)?;
    }
    let top = |page| Target::Destination(Destination::page_top(page, size.height()));
    doc.set_outline((0..PAGES).map(|p| OutlineItem::new(format!("Page {}", p + 1), top(p))).collect());
    let file = doc.add_file(&AttachedFile::embedded("readme.txt", "An attachment.\n"))?;
    doc.attach_file("readme.txt", file)?;
    if open_at > 0 {
        doc.add_named_destination("start", Destination::page_top(open_at, size.height()));
        doc.set_open_action(Target::Named("start".into()));
    }
    doc.finish()
}

fn main() -> telchar::Result<()> {
    for (name, mode, page, articles) in [
        ("linearized", XrefMode::Table, 0, false),
        ("linearized-objstm", XrefMode::ObjectStreams, 6, false),
        ("linearized-articles", XrefMode::ObjectStreams, 0, true),
    ] {
        let bytes = book(mode, page, articles)?;
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../examples/output/{name}.pdf"));
        std::fs::write(&out, &bytes)?;
        println!("wrote {} ({} bytes)", out.display(), bytes.len());
    }
    Ok(())
}
