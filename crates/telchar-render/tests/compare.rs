//! Differences between two documents (ADR 0044).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{Document, DocumentBuilder, Encryption, FillRule, PageBuilder, Rect};
use telchar_render::{CompareOptions, Comparison, RenderOptions, Size, compare_documents, draw_comparison};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// Pages of 300 by 200 points with these lines of text.
fn text_file(pages: &[&[&str]]) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    for lines in pages {
        let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
        for (i, line) in lines.iter().enumerate() {
            page.draw_text(&mut doc, font, 10.0, 20.0, 170.0 - 20.0 * i as f64, line).unwrap();
        }
        doc.add_page(page).unwrap();
    }
    doc.finish().unwrap()
}

/// Pages without text, each with a rectangle: from the left, width, and how
/// dark it is.
fn scans(pages: &[(f64, f64, f64)]) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    for &(left, width, gray) in pages {
        let mut page = PageBuilder::new(Rect::from_size(72.0, 72.0));
        page.content().fill_gray(gray).rect(left, 0.0, width, 72.0).fill(FillRule::NonZero);
        doc.add_page(page).unwrap();
    }
    doc.finish().unwrap()
}

fn options() -> CompareOptions {
    let render = RenderOptions { size: Size::Dpi(72.0), ..RenderOptions::default() };
    CompareOptions { render, ..CompareOptions::default() }
}

fn compare(old: &[u8], new: &[u8], options: &CompareOptions) -> Comparison {
    let (old, new) = (Document::open(old).unwrap(), Document::open(new).unwrap());
    let result = compare_documents(&old, &new, options).unwrap();
    assert!(result.faults.is_empty() && result.not_compared == 0, "{:?}", result.faults);
    result
}

fn pairs(result: &Comparison) -> Vec<(Option<usize>, Option<usize>)> {
    result.pages.iter().map(|p| (p.old, p.new)).collect()
}

fn texts(result: &Comparison) -> Vec<(String, String)> {
    result.text.iter().map(|t| (t.old_text(), t.new_text())).collect()
}

fn change(old: &str, new: &str) -> (String, String) {
    (old.into(), new.into())
}

const FIRST: &[&str] = &["The bridge has a length of twelve metres.", "It carries two lanes and a footpath."];
const SECOND: &[&str] = &["Costs are paid by the town.", "Work begins in March."];

#[test]
fn the_same_document_has_no_differences() {
    let file = text_file(&[FIRST, SECOND]);
    let result = compare(&file, &file, &options());
    assert!(result.is_equal() && pairs(&result) == [(Some(0), Some(0)), (Some(1), Some(1))]);
    // Documents without text and without anything.
    let empty = text_file(&[&[]]);
    assert!(compare(&empty, &empty, &options()).is_equal());
}

#[test]
fn words_that_change() {
    let old = text_file(&[FIRST, SECOND]);
    let new = text_file(&[
        &["The bridge has a length of fifteen long metres.", "It carries two lanes and a footpath."],
        &["Costs are paid by the town.", "Work begins March."],
    ]);
    let result = compare(&old, &new, &options());
    assert_eq!(texts(&result), [change("twelve", "fifteen long"), change("in", "")]);
    let word = &result.text[0].removed[0];
    assert!(word.page == 0 && word.quad.bounds().llx > 100.0);
    assert_eq!(result.text[1].removed[0].page, 1);
    // The change is in the first line, which is at 30 pixels from the top.
    let [area] = result.pages[0].areas.as_slice() else { panic!("{:?}", result.pages[0].areas) };
    assert!(area.x > 100 && area.y > 15 && area.y + area.height < 40, "{area:?}");
    assert!(!result.is_equal() && result.pages.iter().all(|p| p.has_changed() && !p.is_resized));

    // Without pictures, only the text counts.
    let only_text = CompareOptions { pictures: false, ..options() };
    let result = compare(&old, &new, &only_text);
    assert!(result.text.len() == 2 && !result.pages.iter().any(|p| p.has_changed()));
}

#[test]
fn text_that_moves_to_another_page_is_the_same() {
    let old = text_file(&[&[FIRST[0], FIRST[1], SECOND[0]], &[SECOND[1]]]);
    let new = text_file(&[&["New:", FIRST[0], FIRST[1]], &[SECOND[0], SECOND[1]]]);
    let result = compare(&old, &new, &options());
    assert_eq!(texts(&result), [change("", "New:")]);
    assert_eq!(pairs(&result), [(Some(0), Some(0)), (Some(1), Some(1))]);
    assert!(result.pages.iter().all(|p| p.has_changed()));
}

#[test]
fn pages_that_were_added_or_removed() {
    let (a, b, c): (&[&str], _, &[&str]) = (FIRST, SECOND, &["Signed by both sides."]);
    let (short, long) = (text_file(&[a, c]), text_file(&[a, b, c]));
    let result = compare(&short, &long, &options());
    assert_eq!(pairs(&result), [(Some(0), Some(0)), (None, Some(1)), (Some(1), Some(2))]);
    assert_eq!(texts(&result), [change("", &b.join(" "))]);
    assert_eq!(result.pages.iter().map(|p| p.has_changed()).collect::<Vec<_>>(), [false, true, false]);
    let result = compare(&long, &short, &options());
    assert_eq!(pairs(&result), [(Some(0), Some(0)), (Some(1), None), (Some(2), Some(1))]);
    // A page with other text in the same place belongs to the old one.
    let result = compare(&long, &text_file(&[a, &["Something else"], c]), &options());
    assert_eq!(pairs(&result), [(Some(0), Some(0)), (Some(1), Some(1)), (Some(2), Some(2))]);
}

#[test]
fn pages_without_text_are_paired_by_their_looks() {
    let (a, b, c, d) = ((0.0, 20.0, 0.0), (20.0, 20.0, 0.3), (40.0, 30.0, 0.0), (5.0, 60.0, 0.5));
    let result = compare(&scans(&[a, b, c, d]), &scans(&[a, c, d]), &options());
    assert_eq!(pairs(&result), [(Some(0), Some(0)), (Some(1), None), (Some(2), Some(1)), (Some(3), Some(2))]);
    let result = compare(&scans(&[b, d]), &scans(&[a, b, c, d]), &options());
    assert_eq!(pairs(&result), [(None, Some(0)), (Some(0), Some(1)), (None, Some(2)), (Some(1), Some(3))]);
    assert_eq!(result.pages.iter().filter(|p| p.has_changed()).count(), 2);
}

#[test]
fn small_differences_of_colour_do_not_count() {
    let (old, new) = (scans(&[(10.0, 20.0, 0.5)]), scans(&[(10.0, 20.0, 0.52)]));
    assert!(compare(&old, &new, &options()).is_equal());
    let result = compare(&old, &new, &CompareOptions { tolerance: 0, ..options() });
    let area = result.pages[0].areas[0];
    assert_eq!((area.x, area.y, area.width, area.height), (10, 0, 20, 72));

    // Two changes that are far from each other are two areas.
    let (old, new) = (scans(&[(10.0, 50.0, 0.0)]), scans(&[(11.0, 48.0, 0.0)]));
    let areas = &compare(&old, &new, &options()).pages[0].areas;
    assert_eq!(areas.iter().map(|a| (a.x, a.width)).collect::<Vec<_>>(), [(10, 1), (59, 1)]);
}

#[test]
fn pages_of_another_size() {
    let file = |width: f64| {
        let mut doc = DocumentBuilder::new();
        doc.add_page(PageBuilder::new(Rect::from_size(width, 50.0))).unwrap();
        doc.finish().unwrap()
    };
    let result = compare(&file(50.0), &file(60.0), &options());
    assert!(result.pages[0].is_resized && result.pages[0].areas.is_empty() && !result.is_equal());
}

#[test]
fn both_pages_side_by_side() {
    let old = text_file(&[FIRST]);
    let new = text_file(&[&[FIRST[0], "It carries three lanes and a footpath."], SECOND]);
    let (old, new) = (Document::open(&old).unwrap(), Document::open(&new).unwrap());
    let result = compare_documents(&old, &new, &options()).unwrap();
    let picture = draw_comparison(&old, &new, &result, 0, &options()).unwrap();
    assert_eq!((picture.width, picture.height), (616, 200));
    let has = |color: [u8; 4], from: u32| (0..200).any(|y| (from..from + 300).any(|x| picture.pixel(x, y) == color));
    let (red, green, orange) = ([255, 150, 150, 255], [150, 240, 150, 255], [240, 130, 0, 255]);
    assert!(has(red, 0) && !has(red, 316) && has(green, 316) && !has(green, 0));
    assert!(has(orange, 0) && has(orange, 316));

    // Also on pages without white paper, whose empty pixels are black.
    let mut clear = options();
    clear.render.background = [0; 4];
    let tinted = draw_comparison(&old, &new, &result, 0, &clear).unwrap();
    let at = (0..200 * 616).map(|i| (i % 616, i / 616)).find(|&(x, y)| picture.pixel(x, y) == red).unwrap();
    assert_eq!(tinted.pixel(at.0, at.1), red);

    // The added page has nothing on its left.
    let picture = draw_comparison(&old, &new, &result, 1, &options()).unwrap();
    assert_eq!(picture.pixel(100, 100), [225, 225, 225, 255]);
    assert_eq!(picture.pixel(600, 190), [255; 4]);
    assert!(draw_comparison(&old, &new, &result, 2, &options()).is_err());
    // A result for other documents.
    assert!(draw_comparison(&old, &old, &result, 1, &options()).is_err());
}

#[test]
fn what_cannot_be_read_is_reported() {
    let file = scans(&[(0.0, 20.0, 0.0)]);
    let doc = Document::open(&file).unwrap();
    let mut wrong = options();
    wrong.render.rotate = 45;
    let result = compare_documents(&doc, &doc, &wrong).unwrap();
    assert_eq!(result.not_compared, 2);
    assert!(result.faults.len() == 2 && result.faults[0].starts_with("old page 1: no picture"), "{:?}", result.faults);
}

/// Many pages, so that several threads draw them; the old one can be
/// encrypted.
fn many_pages(changed: Option<usize>, encryption: Option<Encryption>) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    for number in 0..70u32 {
        let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
        let word = if changed == Some(number as usize) { "changed" } else { "page" };
        page.draw_text(&mut doc, font, 10.0, 20.0, 60.0, &format!("This is {word} {number}")).unwrap();
        page.content()
            .fill_gray(f64::from(number % 7) / 7.0)
            .rect(20.0, 20.0, 5.0 + f64::from(number), 10.0)
            .fill(FillRule::NonZero);
        doc.add_page(page).unwrap();
    }
    if let Some(encryption) = encryption {
        doc.set_encryption(encryption).unwrap();
    }
    doc.finish().unwrap()
}

#[test]
fn many_pages_in_order_also_encrypted() {
    let options = options();
    let new = many_pages(Some(41), None);
    let plain = compare(&many_pages(None, None), &new, &options);
    assert_eq!(plain.pages.len(), 70);
    let changed: Vec<_> = plain.pages.iter().filter(|p| p.has_changed()).map(|p| (p.old, p.new)).collect();
    assert_eq!(changed, [(Some(41), Some(41))]);
    assert_eq!(texts(&plain), [("page".to_owned(), "changed".to_owned())]);
    assert_eq!(plain.text[0].removed[0].page, 41);

    // The threads need neither the password nor the file again.
    let bytes = many_pages(None, Some(Encryption::new("user", "owner")));
    assert!(Document::open(&bytes).is_err());
    let old = Document::open_with_password(&bytes, "user").unwrap();
    let new = Document::open(&new).unwrap();
    let encrypted = compare_documents(&old, &new, &options).unwrap();
    assert_eq!(encrypted, plain);
}

#[test]
fn copies_for_threads_of_encrypted_documents() {
    let bytes = many_pages(None, Some(Encryption::new("user", "owner")));
    let doc = Document::open_with_password(&bytes, "user").unwrap();
    let copy = doc.for_thread();
    let texts: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = [3, 69]
            .map(|number| {
                let copy = &copy;
                scope.spawn(move || {
                    let doc = copy.document();
                    let pages = doc.pages().unwrap();
                    let mut reader = doc.text_reader(&telchar_document::TextOptions::default()).unwrap();
                    reader.page(&pages[number]).unwrap().lines().into_iter().map(|line| line.text).collect()
                })
            })
            .into();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert_eq!(texts, ["This is page 3", "This is page 69"]);
}
