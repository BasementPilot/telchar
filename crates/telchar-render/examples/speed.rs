//! How fast a page is drawn again while somebody types: an A4 page of text
//! at 96 dpi, first as a whole, then with another paragraph of five lines.
//!
//! ```text
//! cargo run --release -p telchar-render --example speed
//! ```
//!
//! For browsers, build it with `--target wasm32-unknown-unknown` and run
//! `node tools/measure_speed.mjs <speed.wasm>`. There is no clock in such a
//! module, so every call of `main` carries out one step.

// Clippy reports this although the value is `const`.
#![allow(clippy::missing_const_for_thread_local)]

use telchar_document::{DocumentBuilder, FontId, PageBuilder, Rect};
use telchar_render::{PixelArea, Preview, RenderOptions};
use telchar_syntax::Result;
use std::cell::RefCell;
use std::process::ExitCode;

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const TEXT: &str =
    "Telchar bekommt eine fertig gesetzte Seite und gibt ein Bild zurück, schnell genug für das Tippen im Browser. ";
const LINES: usize = 55;
/// The lines of the paragraph that changes.
const PARAGRAPH: std::ops::Range<usize> = 20..25;

struct Editor {
    doc: DocumentBuilder,
    font: FontId,
    page: PageBuilder,
    preview: Preview,
    steps: usize,
}

thread_local! {
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

/// The page after some letters were typed.
fn page(doc: &mut DocumentBuilder, font: FontId, typed: usize) -> Result<PageBuilder> {
    let mut page = PageBuilder::new(Rect::a4());
    for line in 0..LINES {
        let moved = if PARAGRAPH.contains(&line) { typed } else { 0 };
        let text: String = TEXT.chars().cycle().skip(line * 7 + moved).take(95).collect();
        page.draw_text(doc, font, 10.0, 60.0, 780.0 - 13.5 * line as f64, &text)?;
    }
    Ok(page)
}

/// Makes a page, or draws it, in turn. The areas are those that are painted.
fn step(editor: &mut Option<Editor>) -> Result<Vec<PixelArea>> {
    let Some(editor) = editor else {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_font(FONT)?;
        let page = page(&mut doc, font, 0)?;
        *editor = Some(Editor { doc, font, page, preview: Preview::new(RenderOptions::default()), steps: 1 });
        return Ok(Vec::new());
    };
    editor.steps += 1;
    if editor.steps.is_multiple_of(2) {
        return editor.preview.draw_unwritten(&editor.doc, &editor.page);
    }
    editor.page = page(&mut editor.doc, editor.font, editor.steps / 2)?;
    Ok(Vec::new())
}

fn run() -> Result<()> {
    if cfg!(target_family = "wasm") {
        return EDITOR.with_borrow_mut(step).map(drop);
    }
    for round in 0..12 {
        let start = std::time::Instant::now();
        EDITOR.with_borrow_mut(step)?;
        let made = start.elapsed();
        let areas = EDITOR.with_borrow_mut(step)?;
        let drawn = start.elapsed() - made;
        let pixels: u64 = areas.iter().map(|a| u64::from(a.width) * u64::from(a.height)).sum();
        println!("picture {round}: page made in {made:.1?}, drawn in {drawn:.1?}, {pixels} pixels painted");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
