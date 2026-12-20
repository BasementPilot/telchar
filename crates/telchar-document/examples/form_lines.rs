//! Writes each line of a text as the value of a form field on a page of its
//! own, for comparing the places of glyphs with other programs: `font.ttf
//! text.txt new.pdf filled.pdf [fallback]`. The second file has the same
//! fields, but the values are filled in later, with the font that is in the
//! file. With `fallback`, the font of the fields is another one. Lines that
//! cannot be shown are printed with the reason.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{Document, DocumentBuilder, Field, FieldFont, PageBuilder, Rect, TextField, TextStyle, Widget};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let program = std::fs::read(&args[1]).unwrap();
    let text = std::fs::read_to_string(&args[2]).unwrap();
    let mut characters: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
    characters.sort_unstable();
    characters.dedup();
    let fallback = args.len() > 5;
    let write = |values: bool| {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_font(program.clone()).unwrap();
        let characters: String = if fallback && !values { String::new() } else { characters.iter().collect() };
        let font: FieldFont = doc.add_field_font_with(font, &characters).unwrap();
        for (number, line) in text.lines().enumerate() {
            let mut page = PageBuilder::new(Rect::new(0.0, 0.0, 9000.0, 900.0));
            let mut field = TextField::new(TextStyle::new(font, 100.0));
            if values {
                line.clone_into(&mut field.value);
            }
            let name = doc.add_field(Field::text(format!("line{number}"), field)).unwrap();
            page.add_widget(
                &mut doc,
                name,
                Widget { border: None, ..Widget::new(Rect::new(10.0, 300.0, 8990.0, 600.0)) },
            )
            .unwrap();
            doc.add_page(page).unwrap();
        }
        doc.finish()
    };
    let new = write(true).unwrap();
    std::fs::write(&args[3], &new).unwrap();
    assert_eq!(Document::open(&new).unwrap().check(), vec![]);
    let empty = write(false).unwrap();
    let doc = Document::open(&empty).unwrap();
    let mut form = doc.fill_form().unwrap();
    if fallback {
        form.set_fallback_font(program.clone()).unwrap();
    }
    for (number, line) in text.lines().enumerate() {
        if let Err(error) = form.set_text(&format!("line{number}"), line) {
            println!("{number} {error}");
        }
    }
    let filled = form.finish().unwrap();
    assert_eq!(Document::open(&filled).unwrap().check(), vec![]);
    std::fs::write(&args[4], &filled).unwrap();
}
