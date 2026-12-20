#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Form fields with text whose letters join or change places, and with text
//! of both directions (ISO 32000-2 12.7.4.3).

use telchar_document::{
    Alignment, ChoiceField, ChoiceOption, Document, DocumentBuilder, Field, PageBuilder, Paragraph, ParagraphAlign,
    Rect, RichText, TextField, TextStyle, Type3Font, Type3Glyph, Widget, parse_content,
};
use telchar_fonts::Shaping;
use telchar_syntax::{ErrorKind, IndirectBody, Object, Result};

const LAYOUT: &str = "TelcharTestLayout.ttf";
const MARKS: &str = "TelcharTestMarks.ttf";
const SYLLABLES: &str = "TelcharTestSyllables.ttf";
const SCRIPTS: &str = "TelcharTestScripts.ttf";
const INTER: &str = "Inter-Regular.ttf";
/// All characters of the first font, with beh, lam and alef.
const LETTERS: &str = " ()abcfilstx\u{627}\u{628}\u{644}\u{64E}";

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A file with a field called `text` that is 200 points wide.
fn form(font: &str, characters: &str, change: impl FnOnce(&mut TextField)) -> Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data(font))?;
    let font = doc.add_field_font_with(font, characters)?;
    let mut text = TextField::new(TextStyle::new(font, 10.0));
    change(&mut text);
    let field = doc.add_field(Field::text("text", text))?;
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 220.0, 120.0)))?;
    doc.add_page(page)?;
    doc.finish()
}

fn with_value(font: &str, characters: &str, value: &str) -> Result<Vec<u8>> {
    form(font, characters, |text| text.value = value.into())
}

/// The appearance stream of the field.
fn appearance(bytes: &[u8]) -> String {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let fields = doc.form_fields().unwrap();
    let dict = doc.file().get_dictionary(fields[0].widgets[0]).unwrap();
    let Object::Dictionary(ap) = doc.file().resolve(dict.get("AP").unwrap()).unwrap() else { panic!() };
    let Some(IndirectBody::Stream(stream)) = doc.file().get(ap.get_reference("N").unwrap()).unwrap() else { panic!() };
    String::from_utf8(telchar_filters::decode_stream(&stream, &Default::default()).unwrap()).unwrap()
}

fn filled(bytes: &[u8], value: &str) -> Result<Vec<u8>> {
    let doc = Document::open(bytes)?;
    let mut form = doc.fill_form()?;
    form.set_text("text", value)?;
    form.finish()
}

/// The character codes of every operator that shows text.
fn shown(bytes: &[u8]) -> Vec<Vec<[u8; 2]>> {
    fn strings(operand: &Object) -> Vec<u8> {
        match operand {
            Object::String(string) => string.as_bytes().to_vec(),
            Object::Array(parts) => parts.iter().flat_map(strings).collect(),
            _ => Vec::new(),
        }
    }
    let operations = parse_content(appearance(bytes).as_bytes()).unwrap();
    let texts = operations.iter().filter(|op| matches!(op.operator.as_slice(), b"Tj" | b"TJ"));
    texts.map(|op| op.operands.iter().flat_map(strings).collect::<Vec<u8>>().as_chunks().0.to_vec()).collect()
}

fn counts(bytes: &[u8]) -> Vec<usize> {
    shown(bytes).iter().map(Vec::len).collect()
}

#[test]
fn letters_join() {
    // Three forms of beh, and lam with alef in one glyph.
    let bytes = with_value(LAYOUT, LETTERS, "ببب").unwrap();
    let glyphs = shown(&bytes).concat();
    assert_eq!(glyphs.len(), 3);
    assert!(glyphs[0] != glyphs[1] && glyphs[1] != glyphs[2] && glyphs[0] != glyphs[2], "{glyphs:?}");
    assert!(appearance(&bytes).contains("/ActualText"));
    assert_eq!(counts(&with_value(LAYOUT, LETTERS, "بلا").unwrap()), [2]);
    // Others fill in the same.
    let empty = with_value(LAYOUT, LETTERS, "").unwrap();
    for text in ["ببب", "بلا", "ab بلا (c)", "fi ffi"] {
        let new = appearance(&with_value(LAYOUT, LETTERS, text).unwrap());
        assert_eq!(new, appearance(&filled(&empty, text).unwrap()), "{text}");
    }
}

#[test]
fn syllables() {
    let hindi = "\u{930}\u{94D}\u{915}\u{93F}";
    let letters = "\u{915}\u{924}\u{930}\u{937}\u{93F}\u{94D} ";
    let empty = with_value(SYLLABLES, letters, "").unwrap();
    let new = with_value(SYLLABLES, letters, hindi).unwrap();
    assert_eq!(appearance(&new), appearance(&filled(&empty, hindi).unwrap()));
    // The vowel sign and the repha change places, so there are three glyphs.
    assert_eq!(shown(&new).concat().len(), 3);
}

#[test]
fn plain_text_stays_plain() {
    let bytes = with_value(LAYOUT, LETTERS, "ab (c)").unwrap();
    assert_eq!(shown(&bytes).len(), 1);
    assert!(!appearance(&bytes).contains("ActualText"));
}

#[test]
fn both_directions() {
    let bytes = with_value(LAYOUT, LETTERS, "ab (با) c").unwrap();
    let text = appearance(&bytes);
    // Latin, the Arabic word, Latin: the brackets belong to the paragraph.
    let lines = shown(&bytes);
    assert_eq!(lines.len(), 3);
    assert_eq!(text.matches("ActualText").count(), 1);
    assert_eq!(lines.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2, 3]);
    // In a paragraph from right to left, the last word is on the left side,
    // and brackets are mirrored.
    let alone = shown(&with_value(LAYOUT, LETTERS, "c").unwrap());
    let lines = shown(&with_value(LAYOUT, LETTERS, "با (c").unwrap());
    assert_eq!(lines[0], alone[0]);
    let right = shown(&with_value(LAYOUT, LETTERS, ")").unwrap());
    assert_eq!(lines[1][0], right[0][0]);
    // Direction controls are never shown.
    let marked = with_value(LAYOUT, LETTERS, "\u{200F}ab\u{200E}").unwrap();
    assert_eq!(shown(&marked), shown(&with_value(LAYOUT, LETTERS, "ab").unwrap()));
}

#[test]
fn lines_and_cells() {
    // Every line of a paragraph is ordered for itself.
    let long = "بلا ".repeat(40);
    let bytes = form(LAYOUT, LETTERS, |text| (text.value, text.multiline) = (long.trim_end().into(), true)).unwrap();
    let lines = shown(&bytes);
    assert!(lines.len() > 1);
    assert_eq!(appearance(&bytes).matches("ActualText").count(), lines.len());
    // 40 words of two glyphs, with the spaces between that are not at the end
    // of a line.
    assert_eq!(lines.concat().len(), 80 + 40 - lines.len());

    let cells = |text: &str| {
        form(LAYOUT, LETTERS, |field| {
            (field.value, field.comb, field.max_length) = (text.into(), true, Some(8));
        })
        .unwrap()
    };
    // Letters with their marks are in one cell, from right to left.
    let bytes = cells("ab\u{628}\u{64E}\u{627}");
    assert_eq!(shown(&bytes).concat().len(), 5);
    assert_eq!(appearance(&bytes).matches(" Td").count(), 4, "{}", appearance(&bytes));
    // Text that is too long shows its beginning, which is on the right.
    let start = |text: &str| {
        let bytes = with_value(LAYOUT, LETTERS, text).unwrap();
        let text = appearance(&bytes);
        let line = text.lines().find(|line| line.ends_with(" Tm")).unwrap();
        line.split(' ').nth(4).unwrap().parse::<f64>().unwrap()
    };
    assert!(start(&"ab".repeat(80)) > 0.0);
    assert!(start(&"با ".repeat(80)) < -100.0);
}

#[test]
fn lists_and_rich_text() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data(LAYOUT)).unwrap();
    let font = doc.add_field_font_with(font, LETTERS).unwrap();
    let style = TextStyle { alignment: Alignment::Right, ..TextStyle::new(font, 10.0) };
    let list = ChoiceField::list_box(style, ["ببب", "abc"].map(ChoiceOption::new).to_vec());
    let list = doc.add_field(Field::choice("list", list)).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));
    page.add_widget(&mut doc, list, Widget::new(Rect::new(20.0, 20.0, 220.0, 120.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(counts(&bytes), [3, 3]);

    // Words that are justified are shown one by one, from left to right.
    let rich = |align| {
        let paragraph = Paragraph { align: Some(align), ..Paragraph::new() }.text("ab (بلا) ".repeat(12).trim_end());
        form(LAYOUT, LETTERS, |text| {
            (text.multiline, text.rich) = (true, Some(RichText::new().with(paragraph)));
        })
        .unwrap()
    };
    let places = |bytes: &[u8]| -> Vec<f64> {
        let text = appearance(bytes);
        let places = text.lines().filter(|line| line.ends_with(" Tm"));
        places.map(|line| line.split(' ').nth(4).unwrap().parse().unwrap()).collect()
    };
    for align in [ParagraphAlign::Left, ParagraphAlign::Justify, ParagraphAlign::Right] {
        let places = places(&rich(align));
        assert!(places.len() > 12, "{align:?} {}", appearance(&rich(align)));
        let turns = places.windows(2).filter(|pair| pair[1] <= pair[0]).count();
        assert!(turns < 6, "only new lines go back: {places:?}");
    }
}

#[test]
fn fonts_without_the_rules() {
    let latin = with_value(INTER, "abc ", "").unwrap();
    assert!(filled(&latin, "با").is_err());
    let doc = Document::open(&latin).unwrap();
    let mut form = doc.fill_form().unwrap();
    form.set_fallback_font(data(LAYOUT)).unwrap();
    form.set_text("text", "abبلا").unwrap();
    // A font without the character is no help.
    let error = form.set_text("text", "ش").unwrap_err();
    assert!(error.message.contains("U+0634"), "{error}");
    let filled_in = form.finish().unwrap();
    assert!(appearance(&filled_in).contains("/ActualText"));
    // It can be changed again with the font that was added.
    let again = filled(&filled_in, "ab").unwrap();
    assert!(!appearance(&again).contains("ActualText"));

    // This font joins letters only by their places.
    let curved = "\u{646}\u{646}";
    assert!(with_value(MARKS, curved, curved).is_ok());
    // New fields need all characters.
    let error = with_value(LAYOUT, "ab", "با").unwrap_err();
    assert!(error.message.contains("U+0628"), "{error}");
}

#[test]
fn text_on_pages() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data(LAYOUT)).unwrap();
    let joined = doc.shape(font, "ببب").unwrap();
    let chosen = Shaping::default();
    assert_eq!(joined, doc.shape_with(font, "ببب", &chosen).unwrap());
    assert!((doc.measure(font, "ببب", 1000.0).unwrap() - joined.width_units()).abs() < 1e-6);
    // Several directions are the work of the caller.
    let error = doc.shape(font, "ab با").unwrap_err();
    assert!(matches!(error.kind, ErrorKind::Unsupported(_)), "{error}");
    // Latin text has no ligatures unless they are chosen.
    assert_eq!(doc.shape(font, "fi").unwrap().glyphs.len(), 2);

    // Type 3 fonts have no rules.
    let mut own = Type3Font::new("Own", 1000.0);
    own.add_glyph('a', Type3Glyph::space(500.0)).unwrap().add_glyph('ב', Type3Glyph::space(500.0)).unwrap();
    let own = doc.add_type3_font(own).unwrap();
    assert!(doc.shape(own, "aa").is_ok());
    assert!(matches!(doc.shape(own, "בב").unwrap_err().kind, ErrorKind::Unsupported("9.6.4")));
}

#[test]
fn chosen_forms_and_korean_letters() {
    let characters = "\u{263A}\u{FE0F}\u{845B}\u{E0100}\u{1100}\u{1161}\u{11A8}\u{AC00}";
    let code = |value: &str| shown(&with_value(SCRIPTS, characters, value).unwrap());
    // The selector is no glyph of its own, but chooses another one.
    assert_eq!((code("\u{263A}").concat().len(), code("\u{263A}\u{FE0F}").concat().len()), (1, 1));
    assert_ne!(code("\u{263A}"), code("\u{263A}\u{FE0F}"));
    assert_ne!(code("\u{845B}"), code("\u{845B}\u{E0100}"));
    // One syllable, and three forms of letters.
    assert_eq!(code("\u{1100}\u{1161}"), code("\u{AC00}"));
    assert_eq!(code("\u{1100}\u{1161}\u{11A8}").concat().len(), 3);
    // Others can type the same in the finished file.
    let empty = with_value(SCRIPTS, characters, "").unwrap();
    for value in ["\u{263A}\u{FE0F}\u{263A}", "\u{845B}\u{E0100}", "\u{1100}\u{1161}\u{11A8}", "\u{AC00}"] {
        let typed = filled(&empty, value).unwrap();
        assert_eq!(shown(&typed), shown(&with_value(SCRIPTS, characters, value).unwrap()), "{value:?}");
    }
    let error = filled(&empty, "x").unwrap_err();
    assert!(error.to_string().contains("U+0078"), "{error}");
}
