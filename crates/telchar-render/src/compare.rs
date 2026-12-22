//! What is different between two documents (ADR 0044): words, and the pictures
//! of the pages that belong together.

use crate::difference::{Run, common, in_order};
use crate::{Frame, PixelArea, Preview, RenderOptions, Rendering, Size};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use telchar_document::{Document, PageInfo, Quad, TextOptions};
use telchar_syntax::{Error, ErrorKind, Result};

/// Pixels in a row of a cell. Changes in neighbouring cells are one area.
const CELL: usize = 8;
/// Width and height of the small pictures that tell similar pages.
const SMALL: u32 = 48;
/// Pages without common text are paired in order if there are more pairs.
const MAX_PAIRS: usize = 10_000;
/// Between the two pages of a picture, in pixels.
const GAP: usize = 16;
/// The stack of other threads, which is smaller than that of the main one by
/// default.
const STACK: usize = 8 << 20;

/// How [`compare_documents`] works.
#[derive(Debug, Clone)]
pub struct CompareOptions {
    /// How the pages are drawn. A higher resolution finds smaller
    /// differences.
    pub render: RenderOptions,
    /// Whether pages are drawn and compared: yes by default. Without it, only
    /// the text counts.
    pub pictures: bool,
    /// How much red, green or blue of a pixel may differ, from 0 to 255: 8 by
    /// default, which nobody sees.
    pub tolerance: u8,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self { render: RenderOptions::default(), pictures: true, tolerance: 8 }
    }
}

/// What is different between two documents.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Comparison {
    /// The pages of both documents in order.
    pub pages: Vec<PagePair>,
    /// Words that are only in one of the documents.
    pub text: Vec<TextChange>,
    /// What could not be read or drawn exactly, so that differences can be
    /// missing.
    pub faults: Vec<String>,
    /// Pages whose text could not be read or that could not be drawn at all.
    /// They were not compared, and `faults` has the reasons.
    pub not_compared: usize,
}

impl Comparison {
    /// Whether no difference was found. See also
    /// [`Comparison::not_compared`].
    #[must_use]
    pub fn is_equal(&self) -> bool {
        self.text.is_empty() && !self.pages.iter().any(PagePair::has_changed)
    }
}

/// Two pages that belong together, or one that the other document does not
/// have. Pages are counted from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PagePair {
    /// The page of the old document. `None` if the page was added.
    pub old: Option<usize>,
    /// The page of the new document. `None` if the page was removed.
    pub new: Option<usize>,
    /// Where the pictures differ, in pixels of the pictures with
    /// [`CompareOptions::render`].
    pub areas: Vec<PixelArea>,
    /// Whether the pictures have different sizes. `areas` are then in the part
    /// that both have, from the upper left corner.
    pub is_resized: bool,
}

impl PagePair {
    /// Whether the page was added or removed, or looks different.
    #[must_use]
    pub fn has_changed(&self) -> bool {
        self.old.is_none() || self.new.is_none() || self.is_resized || !self.areas.is_empty()
    }
}

/// A word that is only in one of the documents.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangedWord {
    /// The page, from 0.
    pub page: usize,
    /// The characters.
    pub text: String,
    /// Where it is, in the user space of the page.
    pub quad: Quad,
}

/// Words of the old document and what is in their place in the new one. One of
/// the lists can be empty.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextChange {
    /// Words of the old document.
    pub removed: Vec<ChangedWord>,
    /// Words of the new document.
    pub added: Vec<ChangedWord>,
}

impl TextChange {
    /// The removed words, with spaces between them.
    #[must_use]
    pub fn old_text(&self) -> String {
        joined(&self.removed)
    }

    /// The added words, with spaces between them.
    #[must_use]
    pub fn new_text(&self) -> String {
        joined(&self.added)
    }
}

fn joined(words: &[ChangedWord]) -> String {
    words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// A document and what was read of it.
struct Side<'s, 'a> {
    name: &'static str,
    doc: &'s Document<'a>,
    pages: Vec<PageInfo>,
    words: Vec<ChangedWord>,
    /// The words of each page.
    ranges: Vec<Range<usize>>,
    /// Pages whose text cannot be read.
    unread: usize,
}

impl<'s, 'a> Side<'s, 'a> {
    fn read(name: &'static str, doc: &'s Document<'a>, annotations: bool, faults: &mut Vec<String>) -> Result<Self> {
        let pages = doc.pages()?;
        let options = TextOptions { annotations, layers: None };
        doc.text_reader(&options)?;
        let copy = doc.for_thread();
        let parts = in_parts(pages.len(), |range| {
            let doc = copy.document();
            let mut reader = doc.text_reader(&options);
            let mut read = |number: usize| {
                let text = reader.as_mut().map_err(|error| error.clone())?.page(&pages[number])?;
                let lines = text.lines().into_iter().flat_map(|line| line.words);
                let words = lines.map(|w| ChangedWord { page: number, text: w.text, quad: w.quad }).collect();
                Ok((words, text.faults.iter().map(ToString::to_string).collect()))
            };
            range.map(&mut read).collect::<Vec<Result<(Vec<ChangedWord>, Vec<String>)>>>()
        });
        let (mut words, mut ranges, mut unread) = (Vec::new(), Vec::new(), 0);
        for (number, part) in parts.into_iter().enumerate() {
            let start = words.len();
            match part {
                Ok((found, problems)) => {
                    faults.extend(problems.iter().map(|fault| format!("{name} page {}: {fault}", number + 1)));
                    words.extend(found);
                }
                Err(error) => {
                    unread += 1;
                    faults.push(format!("{name} page {}: no text: {error}", number + 1));
                }
            }
            ranges.push(start..words.len());
        }
        Ok(Self { name, doc, pages, words, ranges, unread })
    }
}

/// Finds the differences between an old and a new document.
///
/// The words of both are compared in the order of the content, over the whole
/// document, so that text which moves to the next page is no difference. Then
/// pages with common text belong together, and their pictures are compared.
/// Everything that moved looks different.
///
/// ```
/// use telchar_document::{Document, DocumentBuilder, FillRule, PageBuilder, Rect};
/// use telchar_render::{CompareOptions, compare_documents};
///
/// let file = |width: f64| {
///     let mut doc = DocumentBuilder::new();
///     let mut page = PageBuilder::new(Rect::from_size(72.0, 72.0));
///     page.content().rect(0.0, 0.0, width, 36.0).fill(FillRule::NonZero);
///     doc.add_page(page)?;
///     doc.finish()
/// };
/// let (old, new) = (file(36.0)?, file(45.0)?);
/// let (old, new) = (Document::open(&old)?, Document::open(&new)?);
/// let result = compare_documents(&old, &new, &CompareOptions::default())?;
/// // At 96 pixels per inch.
/// let area = result.pages[0].areas[0];
/// assert_eq!((area.x, area.y, area.width, area.height), (48, 48, 12, 48));
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
pub fn compare_documents(old: &Document<'_>, new: &Document<'_>, options: &CompareOptions) -> Result<Comparison> {
    let mut faults = Vec::new();
    let annotations = options.render.annotations;
    let old = Side::read("old", old, annotations, &mut faults)?;
    let new = Side::read("new", new, annotations, &mut faults)?;

    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let mut sequences = [Vec::new(), Vec::new()];
    for (side, sequence) in [&old, &new].into_iter().zip(&mut sequences) {
        for word in &side.words {
            let next = numbers.len() as u32;
            sequence.push(*numbers.entry(&word.text).or_insert(next));
        }
    }
    let runs = common(&sequences[0], &sequences[1]);
    let mut pages = pair(&old, &new, &runs, &options.render)?;
    let mut not_compared = old.unread + new.unread;
    if options.pictures {
        not_compared += compare_pictures(&old, &new, &mut pages, options, &mut faults);
    }
    Ok(Comparison { pages, text: changes(&old, &new, &runs), faults, not_compared })
}

/// The words between those that both have.
fn changes(old: &Side<'_, '_>, new: &Side<'_, '_>, runs: &[Run]) -> Vec<TextChange> {
    let mut out = Vec::new();
    let (mut a, mut b) = (0, 0);
    let end = Run { old: old.words.len(), new: new.words.len(), length: 0 };
    for run in runs.iter().chain([&end]) {
        if run.old > a || run.new > b {
            out.push(TextChange { removed: old.words[a..run.old].to_vec(), added: new.words[b..run.new].to_vec() });
        }
        (a, b) = (run.old + run.length, run.new + run.length);
    }
    out
}

/// Pages that belong together, and between them those that have no partner.
fn pair(old: &Side<'_, '_>, new: &Side<'_, '_>, runs: &[Run], options: &RenderOptions) -> Result<Vec<PagePair>> {
    // How many words two pages have in common.
    let mut shared: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for run in runs {
        for i in 0..run.length {
            *shared.entry((old.words[run.old + i].page, new.words[run.new + i].page)).or_default() += 1;
        }
    }
    let is_similar =
        |&(&(a, b), &count): &(&(usize, usize), &usize)| count * 5 >= old.ranges[a].len().min(new.ranges[b].len());
    let candidates: Vec<((usize, usize), usize)> =
        shared.iter().filter(is_similar).map(|(pages, count)| (*pages, *count)).collect();
    let mut out = Vec::new();
    let (mut a, mut b) = (0, 0);
    let mut small = [Preview::new(small_options(options)), Preview::new(small_options(options))];
    let end = (old.pages.len(), new.pages.len());
    for (next_old, next_new) in in_order(&candidates).into_iter().chain([end]) {
        let rest = (a..next_old, b..next_new);
        for (old_page, new_page) in pair_rest(old, new, rest, &mut small) {
            out.push(PagePair { old: old_page, new: new_page, areas: Vec::new(), is_resized: false });
        }
        if (next_old, next_new) != end {
            out.push(PagePair { old: Some(next_old), new: Some(next_new), areas: Vec::new(), is_resized: false });
        }
        (a, b) = (next_old + 1, next_new + 1);
    }
    Ok(out)
}

fn small_options(options: &RenderOptions) -> RenderOptions {
    RenderOptions {
        size: Size::Fit { width: SMALL, height: SMALL },
        proof: false,
        guidelines: false,
        ..options.clone()
    }
}

/// Pairs pages that have no common text, such as scans. As many as possible
/// get a partner, so that the pictures are as similar as possible.
fn pair_rest(
    old: &Side<'_, '_>,
    new: &Side<'_, '_>,
    (a, b): (Range<usize>, Range<usize>),
    small: &mut [Preview; 2],
) -> Vec<(Option<usize>, Option<usize>)> {
    let (n, m) = (a.len(), b.len());
    let is_in_order = n == 0 || m == 0 || n == m || n.saturating_mul(m) > MAX_PAIRS;
    if is_in_order {
        return (0..n.max(m)).map(|i| (a.clone().nth(i), b.clone().nth(i))).collect();
    }
    let mut pictures = |side: &Side<'_, '_>, range: &Range<usize>, preview: usize| -> Vec<Option<Rendering>> {
        let preview = &mut small[preview];
        let mut draw = |page: usize| -> Option<Rendering> {
            preview.draw_page(side.doc, &side.pages[page]).ok()?;
            Some(preview.picture().clone())
        };
        range.clone().map(&mut draw).collect()
    };
    let (left, right) = (pictures(old, &a, 0), pictures(new, &b, 1));
    // The greatest sum of similarities for the rest from (i, j) on, where a
    // page of the shorter side is never left out.
    let mut best = vec![vec![0.0f64; m + 1]; n + 1];
    let (is_old_shorter, skip) = (n < m, f64::NEG_INFINITY);
    for (i, row) in best.iter_mut().enumerate() {
        row[m] = if i < n && is_old_shorter { skip } else { 0.0 };
    }
    best[n][..m].fill(if is_old_shorter { 0.0 } else { skip });
    let likeness = |i: usize, j: usize| match (&left[i], &right[j]) {
        (Some(a), Some(b)) => similarity(a, b),
        _ => 0.0,
    };
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let without = if is_old_shorter { best[i][j + 1] } else { best[i + 1][j] };
            best[i][j] = without.max(likeness(i, j) + best[i + 1][j + 1]);
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        let is_pair = i < n && j < m && {
            let without = if is_old_shorter { best[i][j + 1] } else { best[i + 1][j] };
            likeness(i, j) + best[i + 1][j + 1] >= without
        };
        if is_pair {
            out.push((Some(a.start + i), Some(b.start + j)));
            (i, j) = (i + 1, j + 1);
        } else if j < m && (is_old_shorter || i >= n) {
            out.push((None, Some(b.start + j)));
            j += 1;
        } else {
            out.push((Some(a.start + i), None));
            i += 1;
        }
    }
    out
}

/// From 0 to 1.
fn similarity(a: &Rendering, b: &Rendering) -> f64 {
    let (width, height) = (a.width.max(b.width), a.height.max(b.height));
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let difference: u64 = pixels.map(|(x, y)| u64::from(distance(a.pixel(x, y), b.pixel(x, y)))).sum();
    1.0 - difference as f64 / (255.0 * f64::from(width) * f64::from(height)).max(1.0)
}

fn distance(a: [u8; 4], b: [u8; 4]) -> u8 {
    a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// Calls `work` for parts of `0..count` on all processors, and puts the
/// results in order. With one processor, or where there are no threads, such
/// as in browsers, this thread does everything.
fn in_parts<T: Send>(count: usize, work: impl Fn(Range<usize>) -> Vec<T> + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(count);
    if threads < 2 {
        return work(0..count);
    }
    // Several parts for each thread, because pages take different times.
    let length = count.div_ceil(threads * 4).max(1);
    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    let run = || {
        loop {
            let start = next.fetch_add(length, Ordering::Relaxed);
            if start >= count {
                break;
            }
            let results = work(start..(start + length).min(count));
            if let Ok(mut done) = done.lock() {
                done.insert(start, results);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // If a thread cannot start, the others do its work.
            let _ = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, run);
        }
        run();
    });
    done.into_inner().unwrap_or_default().into_values().flatten().collect()
}

/// Returns the number of pages that cannot be drawn.
fn compare_pictures(
    old: &Side<'_, '_>,
    new: &Side<'_, '_>,
    pages: &mut [PagePair],
    options: &CompareOptions,
    faults: &mut Vec<String>,
) -> usize {
    let copies = [old.doc.for_thread(), new.doc.for_thread()];
    let (names, infos) = ([old.name, new.name], [&old.pages, &new.pages]);
    let pairs: Vec<_> = pages.iter().map(|p| (p.old, p.new)).collect();
    let results = in_parts(pairs.len(), |range| {
        let docs = copies.each_ref().map(|copy| copy.document());
        let mut previews = [Preview::new(options.render.clone()), Preview::new(options.render.clone())];
        let mut compare = |at: usize| {
            let mut found = Drawn::default();
            let (Some(a), Some(b)) = pairs[at] else { return found };
            for (side, page) in [(0, a), (1, b)] {
                let mut fault =
                    |message: String| found.faults.push(format!("{} page {}: {message}", names[side], page + 1));
                match previews[side].draw_page(&docs[side], &infos[side][page]) {
                    Ok(_) => previews[side].picture().warnings.iter().for_each(|w| fault(w.to_string())),
                    Err(error) => {
                        found.not_drawn += 1;
                        fault(format!("no picture: {error}"));
                    }
                }
            }
            if found.not_drawn == 0 {
                let (a, b) = (previews[0].picture(), previews[1].picture());
                found.is_resized = (a.width, a.height) != (b.width, b.height);
                found.areas = different_areas(a, b, options.tolerance);
            }
            found
        };
        range.map(&mut compare).collect()
    });
    let mut not_drawn = 0;
    for (pair, found) in pages.iter_mut().zip(results) {
        faults.extend(found.faults);
        not_drawn += found.not_drawn;
        (pair.is_resized, pair.areas) = (found.is_resized, found.areas);
    }
    not_drawn
}

/// What was found for a pair of pages.
#[derive(Default)]
struct Drawn {
    faults: Vec<String>,
    /// Pages that cannot be drawn.
    not_drawn: usize,
    is_resized: bool,
    areas: Vec<PixelArea>,
}

/// The areas in which two pictures differ.
fn different_areas(a: &Rendering, b: &Rendering, tolerance: u8) -> Vec<PixelArea> {
    let (width, height) = (a.width.min(b.width) as usize, a.height.min(b.height) as usize);
    let (across, down) = (width.div_ceil(CELL), height.div_ceil(CELL));
    // For each cell, the smallest area with all its changes: left, top,
    // right, bottom.
    let mut cells: Vec<Option<[usize; 4]>> = vec![None; across * down];
    let rows = |picture: &Rendering| picture.width.max(1) as usize * 4;
    for y in 0..height {
        let from = |p: &Rendering| y * rows(p)..y * rows(p) + width * 4;
        let (Some(left), Some(right)) = (a.pixels.get(from(a)), b.pixels.get(from(b))) else { continue };
        if left == right {
            continue;
        }
        for (x, (a, b)) in left.as_chunks::<4>().0.iter().zip(right.as_chunks::<4>().0).enumerate() {
            if distance(*a, *b) > tolerance {
                let cell = &mut cells[y / CELL * across + x / CELL];
                *cell = Some(around(cell.unwrap_or([x, y, x + 1, y + 1]), [x, y, x + 1, y + 1]));
            }
        }
    }
    let mut areas: Vec<[usize; 4]> = Vec::new();
    for start in 0..cells.len() {
        let Some(mut area) = cells[start].take() else { continue };
        let mut queue = vec![start];
        while let Some(at) = queue.pop() {
            let (x, y) = (at % across, at / across);
            for near_y in y.saturating_sub(1)..(y + 2).min(down) {
                for near_x in x.saturating_sub(1)..(x + 2).min(across) {
                    let near = near_y * across + near_x;
                    if let Some(other) = cells[near].take() {
                        area = around(area, other);
                        queue.push(near);
                    }
                }
            }
        }
        // Areas within others say nothing new.
        while let Some(at) = areas.iter().position(|other| overlap(&area, other)) {
            area = around(area, areas.swap_remove(at));
        }
        areas.push(area);
    }
    areas.sort_unstable_by_key(|a| (a[1], a[0]));
    let area = |[left, top, right, bottom]: [usize; 4]| PixelArea {
        x: left as u32,
        y: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    };
    areas.into_iter().map(area).collect()
}

fn around(a: [usize; 4], b: [usize; 4]) -> [usize; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn overlap(a: &[usize; 4], b: &[usize; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Draws both pages of a pair side by side, the old one on the left. Removed
/// words are red, added ones green, and areas that look different have an
/// orange frame. A page that is missing is gray.
///
/// `comparison` is the result for the same documents, and `options` those with
/// which it was made.
pub fn draw_comparison(
    old: &Document<'_>,
    new: &Document<'_>,
    comparison: &Comparison,
    pair: usize,
    options: &CompareOptions,
) -> Result<Rendering> {
    let pair = comparison.pages.get(pair);
    let pair = pair.ok_or_else(|| Error::new(ErrorKind::OutOfRange, "the comparison has no such pair of pages"))?;
    let mut sides = [None, None];
    for (number, (doc, page)) in [(old, pair.old), (new, pair.new)].into_iter().enumerate() {
        let Some(page) = page else { continue };
        let pages = doc.pages()?;
        let info = pages.get(page).ok_or_else(|| Error::new(ErrorKind::OutOfRange, "the document has no such page"))?;
        let frame = Frame::new(doc, info, &options.render)?;
        let mut picture = crate::render_page(doc, info, &options.render)?;
        let words = comparison.text.iter().flat_map(|c| if number == 0 { &c.removed } else { &c.added });
        let color = if number == 0 { [255, 150, 150] } else { [150, 240, 150] };
        for word in words.filter(|w| w.page == page) {
            let corners = word.quad.0.map(|(x, y)| frame.view.apply(x, y));
            let low = corners.iter().fold((f64::MAX, f64::MAX), |l, c| (l.0.min(c.0), l.1.min(c.1)));
            let high = corners.iter().fold((f64::MIN, f64::MIN), |h, c| (h.0.max(c.0), h.1.max(c.1)));
            let [left, top, right, bottom] = [low.0.floor(), low.1.floor(), high.0.ceil(), high.1.ceil()];
            tint(&mut picture, [left as i64, top as i64, right as i64, bottom as i64], color);
        }
        for area in &pair.areas {
            border(&mut picture, area);
        }
        sides[number] = Some(picture);
    }
    let [left, right] = sides;
    let any = left.as_ref().or(right.as_ref());
    let any = any.ok_or_else(|| Error::new(ErrorKind::OutOfRange, "the pair has no page"))?;
    let missing = Rendering { pixels: [225, 225, 225, 255].repeat(any.pixels.len() / 4), ..any.clone() };
    let dpi = any.dpi;
    let (left, right) = (left.unwrap_or_else(|| missing.clone()), right.unwrap_or_else(|| missing.clone()));
    let (width, height) = (left.width as usize + GAP + right.width as usize, left.height.max(right.height));
    let mut pixels = [90, 90, 90, 255].repeat(width * height as usize);
    for (picture, from) in [(&left, 0), (&right, left.width as usize + GAP)] {
        let length = picture.width as usize * 4;
        for (line, row) in picture.pixels.chunks_exact(length.max(1)).zip(pixels.chunks_exact_mut(width * 4)) {
            row[from * 4..from * 4 + length].copy_from_slice(line);
        }
    }
    let warnings = left.warnings.into_iter().chain(right.warnings).collect();
    Ok(Rendering { width: width as u32, height, pixels, dpi, warnings })
}

/// Colours an area so that what is below can still be seen.
fn tint(picture: &mut Rendering, [left, top, right, bottom]: [i64; 4], color: [u8; 3]) {
    let (width, height) = (i64::from(picture.width), i64::from(picture.height));
    for y in top.max(0)..bottom.min(height) {
        for x in left.max(0)..right.min(width) {
            let at = (y * width + x) as usize * 4;
            let alpha = u16::from(picture.pixels[at + 3]);
            for (value, color) in picture.pixels[at..at + 3].iter_mut().zip(color) {
                // Pages without paper get white below the colour.
                let on_white = (u16::from(*value) * alpha + 255 * (255 - alpha)) / 255;
                *value = (on_white * u16::from(color) / 255) as u8;
            }
            picture.pixels[at + 3] = 255;
        }
    }
}

/// A frame of two pixels around an area.
fn border(picture: &mut Rendering, area: &PixelArea) {
    let (width, height) = (i64::from(picture.width), i64::from(picture.height));
    let [left, top] = [area.x, area.y].map(|v| i64::from(v) - 3);
    let (right, bottom) =
        (i64::from(area.x) + i64::from(area.width) + 3, i64::from(area.y) + i64::from(area.height) + 3);
    let is_edge = |v: i64, low: i64, high: i64| v < low + 2 || v >= high - 2;
    for y in top.max(0)..bottom.min(height) {
        for x in left.max(0)..right.min(width) {
            if is_edge(x, left, right) || is_edge(y, top, bottom) {
                let at = (y * width + x) as usize * 4;
                picture.pixels[at..at + 4].copy_from_slice(&[240, 130, 0, 255]);
            }
        }
    }
}
