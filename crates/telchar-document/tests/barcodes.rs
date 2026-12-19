//! Drawing barcodes as areas (8.5).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_barcodes::{Barcode, DataMatrixShape, QrOptions};
use telchar_document::{ContentBuilder, Document, DocumentBuilder, PageBuilder, Rect, parse_content};
use telchar_syntax::{ErrorKind, Object};

/// The operators with their numbers.
fn operations(content: ContentBuilder) -> Vec<(String, Vec<f64>)> {
    let bytes = content.finish().unwrap();
    let operations = parse_content(&bytes).unwrap();
    let numbers = |operands: &[Object]| operands.iter().filter_map(Object::as_number).collect();
    operations.iter().map(|o| (String::from_utf8_lossy(&o.operator).into_owned(), numbers(&o.operands))).collect()
}

fn matrix(code: &Barcode, [x, y, width, height]: [f64; 4]) -> Vec<f64> {
    let mut content = ContentBuilder::new();
    content.draw_barcode(code, x, y, width, height);
    let operations = operations(content);
    let names: Vec<&str> = operations.iter().map(|o| o.0.as_str()).collect();
    assert_eq!((names[..3].join(" "), names[names.len() - 3..].join(" ")), ("q cm m".into(), "h f Q".into()));
    operations[1].1.clone()
}

#[test]
fn places() {
    // Bars fill the rectangle.
    let bars = Barcode::ean_13("400638133393").unwrap();
    assert_eq!(matrix(&bars, [10.0, 20.0, 190.0, 50.0]), [2.0, 0.0, 0.0, -50.0, 10.0, 70.0]);
    // Modules stay squares, in the middle.
    let code = Barcode::qr_code("A", &QrOptions::default()).unwrap();
    assert_eq!(matrix(&code, [10.0, 20.0, 42.0, 42.0]), [2.0, 0.0, 0.0, -2.0, 10.0, 62.0]);
    assert_eq!(matrix(&code, [10.0, 20.0, 62.0, 42.0]), [2.0, 0.0, 0.0, -2.0, 20.0, 62.0]);
    assert_eq!(matrix(&code, [10.0, 20.0, 42.0, 62.0]), [2.0, 0.0, 0.0, -2.0, 10.0, 72.0]);
    let code = Barcode::data_matrix("123456", DataMatrixShape::Rectangle).unwrap();
    assert_eq!(matrix(&code, [0.0, 0.0, 36.0, 36.0]), [2.0, 0.0, 0.0, -2.0, 0.0, 26.0]);
}

#[test]
fn wrong_sizes() {
    let code = Barcode::itf("1234").unwrap();
    for (width, height) in [(0.0, 10.0), (10.0, 0.0), (-1.0, 10.0), (f64::NAN, 10.0), (10.0, f64::INFINITY)] {
        let mut content = ContentBuilder::new();
        content.draw_barcode(&code, 0.0, 0.0, width, height);
        assert_eq!(content.finish().unwrap_err().kind, ErrorKind::InvalidContent, "{width} {height}");
    }
    // Not between the operators of a path.
    let mut content = ContentBuilder::new();
    content.move_to(0.0, 0.0).draw_barcode(&code, 0.0, 0.0, 10.0, 10.0);
    assert!(content.finish().is_err());
}

#[test]
fn nothing_to_paint() {
    let code = Barcode::itf("12").unwrap().split_finders().0;
    let mut content = ContentBuilder::new();
    content.draw_barcode(&code, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(operations(content).len(), 3);
}

#[test]
fn files_with_codes() {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    let code = Barcode::qr_code("https://example.org/", &QrOptions::default()).unwrap();
    page.content().fill_gray(0.0).draw_barcode(&code, 50.0, 50.0, 70.0, 70.0);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), []);
}
