//! Where the glyphs of a run are (table GPOS of ISO/IEC 14496-22): marks on
//! their letters, on ligatures and on other marks, letters of cursive scripts
//! that meet each other, and kerning.

use super::{Buffer, Feature, Item, Lookup, Rules};
use crate::font::Font;
use crate::kerning::{value, value_record_size};
use crate::layout::{class_of, coverage_index};
use crate::reader::u16_at;
use telchar_syntax::{Error, Result};

/// How many glyphs before a mark are looked at to find its letter.
const MAX_DISTANCE: usize = 1024;

/// To which other glyph a glyph is attached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Attachment {
    /// The index of the other glyph.
    pub(super) to: usize,
    /// Whether two letters meet; then only the height depends on the other.
    pub(super) is_cursive: bool,
}

impl Rules<'_> {
    /// Applies a subtable of GPOS at a position.
    pub(super) fn position(
        &self,
        lookup: &Lookup,
        buffer: &mut Buffer,
        at: usize,
        sub: usize,
        depth: usize,
    ) -> Result<Option<usize>> {
        match lookup.kind {
            1 => self.adjust_single(buffer, at, sub),
            2 => self.adjust_pair(lookup, buffer, at, sub),
            3 => self.join_cursive(lookup, buffer, at, sub),
            4 => self.mark_on_letter(buffer, at, sub),
            5 => self.mark_on_ligature(buffer, at, sub),
            6 => self.mark_on_mark(lookup, buffer, at, sub),
            7 | 8 => self.context(lookup, buffer, at, sub, depth),
            _ => Ok(None),
        }
    }

    /// Adds a ValueRecord to the place of a glyph.
    fn adjust(&self, item: &mut Item, parent: usize, at: usize, format: u16) -> Result<()> {
        let field = |bit| value(self.table, parent, at, format, bit, &self.variations).map(i32::from);
        item.x = item.x.saturating_add(field(1)?);
        item.y = item.y.saturating_add(field(2)?);
        item.advance = item.advance.saturating_add(field(4)?);
        Ok(())
    }

    fn adjust_single(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let format = u16_at(self.table, sub + 4)?;
        let record = match u16_at(self.table, sub)? {
            1 => sub + 6,
            2 if index < usize::from(u16_at(self.table, sub + 6)?) => sub + 8 + index * value_record_size(format),
            _ => return Ok(None),
        };
        self.adjust(&mut buffer.items[at], sub, record, format)?;
        Ok(Some(at + 1))
    }

    fn adjust_pair(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let table = self.table;
        let glyph = buffer.items[at].glyph;
        let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
        let Some(next) = self.neighbour(lookup, &buffer.items, at, true) else { return Ok(None) };
        let second = buffer.items[next].glyph;
        let formats = [u16_at(table, sub + 4)?, u16_at(table, sub + 6)?];
        let sizes = formats.map(value_record_size);
        let (parent, record) = match u16_at(table, sub)? {
            1 => {
                if index >= usize::from(u16_at(table, sub + 8)?) {
                    return Ok(None);
                }
                let set = sub + usize::from(u16_at(table, sub + 10 + index * 2)?);
                let size = 2 + sizes[0] + sizes[1];
                // The pairs are in the order of their second glyphs.
                let (mut low, mut high) = (0, usize::from(u16_at(table, set)?));
                loop {
                    if low >= high {
                        return Ok(None);
                    }
                    let middle = (low + high) / 2;
                    let record = set + 2 + middle * size;
                    match u16_at(table, record)?.cmp(&second) {
                        std::cmp::Ordering::Less => low = middle + 1,
                        std::cmp::Ordering::Greater => high = middle,
                        std::cmp::Ordering::Equal => break (set, record + 2),
                    }
                }
            }
            2 => {
                let class = |at: usize, glyph| class_of(table, sub + usize::from(u16_at(table, at)?), glyph);
                let (first, second) = (class(sub + 8, glyph)?, class(sub + 10, second)?);
                let (firsts, seconds) = (u16_at(table, sub + 12)?, u16_at(table, sub + 14)?);
                if first >= firsts || second >= seconds {
                    return Ok(None);
                }
                let number = usize::from(first) * usize::from(seconds) + usize::from(second);
                (sub, sub + 16 + number * (sizes[0] + sizes[1]))
            }
            _ => return Ok(None),
        };
        self.adjust(&mut buffer.items[at], parent, record, formats[0])?;
        self.adjust(&mut buffer.items[next], parent, record + sizes[0], formats[1])?;
        Ok(Some(if formats[1] == 0 { next } else { next + 1 }))
    }

    /// The place of an anchor.
    fn anchor(&self, at: usize) -> Result<(i32, i32)> {
        let table = self.table;
        let format = u16_at(table, at)?;
        let coordinate = |index: usize| {
            let value = f64::from(u16_at(table, at + 2 + index * 2)? as i16);
            let device = if format == 3 { usize::from(u16_at(table, at + 6 + index * 2)?) } else { 0 };
            // Tables with other formats are for certain resolutions.
            if device == 0 || u16_at(table, at + device + 4)? != 0x8000 {
                return Ok::<i32, Error>(value as i32);
            }
            let item = (u16_at(table, at + device)?, u16_at(table, at + device + 2)?);
            Ok(crate::glyf::round(value + self.variations.delta(item)) as i32)
        };
        Ok((coordinate(0)?, coordinate(1)?))
    }

    /// Attaches the mark at `at` to an anchor for its class. `matrix` has a
    /// row of anchors for each glyph or part of a ligature. The result is
    /// `None` if there is no anchor for the class.
    fn attach(
        &self,
        buffer: &mut Buffer,
        (at, to): (usize, usize),
        sub: usize,
        mark: usize,
        (matrix, row): (usize, usize),
    ) -> Result<Option<usize>> {
        let table = self.table;
        let classes = usize::from(u16_at(table, sub + 6)?);
        let marks = sub + usize::from(u16_at(table, sub + 8)?);
        if mark >= usize::from(u16_at(table, marks)?) || row >= usize::from(u16_at(table, matrix)?) {
            return Ok(None);
        }
        let class = usize::from(u16_at(table, marks + 2 + mark * 4)?);
        if class >= classes {
            return Ok(None);
        }
        let offset = usize::from(u16_at(table, matrix + 2 + (row * classes + class) * 2)?);
        if offset == 0 {
            return Ok(None);
        }
        let on_mark = self.anchor(marks + usize::from(u16_at(table, marks + 4 + mark * 4)?))?;
        let on_letter = self.anchor(matrix + offset)?;
        let item = &mut buffer.items[at];
        (item.x, item.y) = (on_letter.0.saturating_sub(on_mark.0), on_letter.1.saturating_sub(on_mark.1));
        item.attachment = Some(Attachment { to, is_cursive: false });
        Ok(Some(at + 1))
    }

    /// The last glyph before a mark that is not a mark itself, and its index
    /// in a Coverage table.
    fn letter_before(&self, buffer: &Buffer, at: usize, letters: usize) -> Result<Option<(usize, Option<usize>)>> {
        for i in (at.saturating_sub(MAX_DISTANCE)..at).rev() {
            self.step(1)?;
            let item = &buffer.items[i];
            if self.definitions.is_mark(item.glyph) {
                continue;
            }
            let index = coverage_index(self.table, letters, item.glyph)?;
            // Of the glyphs that a letter was divided into, the first one
            // has the marks, unless the font says that another can.
            let is_later_part = item.is_part
                && item.component > 0
                && i.checked_sub(1).and_then(|i| buffer.items.get(i)).is_some_and(|before| {
                    !self.definitions.is_mark(before.glyph)
                        && before.is_part
                        && before.ligature == item.ligature
                        && before.component + 1 == item.component
                });
            if !is_later_part || index.is_some() {
                return Ok(Some((i, index)));
            }
        }
        Ok(None)
    }

    fn mark_on_letter(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(mark) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let letters = sub + usize::from(u16_at(self.table, sub + 4)?);
        let Some((to, Some(row))) = self.letter_before(buffer, at, letters)? else { return Ok(None) };
        let matrix = sub + usize::from(u16_at(self.table, sub + 10)?);
        self.attach(buffer, (at, to), sub, mark, (matrix, row))
    }

    fn mark_on_ligature(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(mark) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let ligatures = sub + usize::from(u16_at(self.table, sub + 4)?);
        let Some((to, Some(index))) = self.letter_before(buffer, at, ligatures)? else { return Ok(None) };
        let list = sub + usize::from(u16_at(self.table, sub + 10)?);
        if index >= usize::from(u16_at(self.table, list)?) {
            return Ok(None);
        }
        let matrix = list + usize::from(u16_at(self.table, list + 2 + index * 2)?);
        let Some(last) = usize::from(u16_at(self.table, matrix)?).checked_sub(1) else { return Ok(None) };
        // The part of the ligature that the mark followed, or the last one.
        let (item, ligature) = (&buffer.items[at], &buffer.items[to]);
        let is_inside = item.ligature != 0 && item.ligature == ligature.ligature && item.component > 0;
        let row = if is_inside { (item.component - 1).min(last) } else { last };
        self.attach(buffer, (at, to), sub, mark, (matrix, row))
    }

    fn mark_on_mark(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(mark) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        // The flags say which marks count, but letters are never skipped.
        let around = Lookup { flags: lookup.flags & !0xE, subtables: Vec::new(), ..*lookup };
        let Some(to) = self.neighbour(&around, &buffer.items, at, false) else { return Ok(None) };
        let (item, other) = (&buffer.items[at], &buffer.items[to]);
        if !self.definitions.is_mark(other.glyph) {
            return Ok(None);
        }
        // Both belong to the same letter, or to the same part of a ligature.
        // Marks can also be ligatures themselves.
        let is_same = if item.ligature == other.ligature {
            item.ligature == 0 || item.component == other.component
        } else {
            item.ligature > 0 && item.component == 0 || other.ligature > 0 && other.component == 0
        };
        if !is_same {
            return Ok(None);
        }
        let Some(row) = self.covered(sub, sub + 4, other.glyph)? else { return Ok(None) };
        let matrix = sub + usize::from(u16_at(self.table, sub + 10)?);
        self.attach(buffer, (at, to), sub, mark, (matrix, row))
    }

    /// Letters that meet: the exit of one is where the next one is entered.
    fn join_cursive(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let anchor = |glyph: u16, exit: usize| -> Result<Option<(i32, i32)>> {
            let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
            if index >= usize::from(u16_at(self.table, sub + 4)?) {
                return Ok(None);
            }
            let offset = usize::from(u16_at(self.table, sub + 6 + index * 4 + exit * 2)?);
            if offset == 0 { Ok(None) } else { self.anchor(sub + offset).map(Some) }
        };
        let Some(entry) = anchor(buffer.items[at].glyph, 0)? else { return Ok(None) };
        let Some(before) = self.neighbour(lookup, &buffer.items, at, false) else { return Ok(None) };
        let Some(exit) = anchor(buffer.items[before].glyph, 1)? else { return Ok(None) };
        let items = &mut buffer.items;
        if self.right_to_left {
            let gap = exit.0.saturating_add(items[before].x);
            items[before].advance = items[before].advance.saturating_sub(gap);
            items[before].x = items[before].x.saturating_sub(gap);
            items[at].advance = entry.0.saturating_add(items[at].x);
        } else {
            items[before].advance = exit.0.saturating_add(items[before].x);
            let gap = entry.0.saturating_add(items[at].x);
            items[at].advance = items[at].advance.saturating_sub(gap);
            items[at].x = items[at].x.saturating_sub(gap);
        }
        // The flag says which of both stays on the baseline.
        let height = entry.1.saturating_sub(exit.1);
        let (child, parent, height) =
            if lookup.flags & 1 != 0 { (before, at, height) } else { (at, before, height.saturating_neg()) };
        turn_around(items, child, parent);
        items[child].attachment = Some(Attachment { to: parent, is_cursive: true });
        items[child].y = height;
        if items[parent].attachment.is_some_and(|a| a.to == child) {
            items[parent].attachment = None;
            items[parent].y = 0;
        }
        Ok(Some(at + 1))
    }
}

/// Letters that were attached to each other through `child` are now attached
/// the other way around, because `child` gets another parent.
fn turn_around(items: &mut [Item], mut child: usize, new_parent: usize) {
    let cut = |item: &mut Item| {
        let attachment = item.attachment.filter(|a| a.is_cursive)?;
        item.attachment = None;
        Some((attachment.to, item.y))
    };
    let mut last = cut(&mut items[child]);
    while let Some((parent, height)) = last {
        if parent == new_parent {
            return;
        }
        last = cut(&mut items[parent]);
        items[parent].y = height.saturating_neg();
        items[parent].attachment = Some(Attachment { to: child, is_cursive: true });
        child = parent;
    }
}

/// The features for the places of glyphs. Kerning of vertical text has its own
/// one.
pub(super) fn features(vertical: bool) -> Vec<Feature> {
    // All of them are in the order of the lookups.
    let tags = [b"abvm", b"blwm", b"mark", b"mkmk", b"curs", b"dist", b"kern"];
    tags[..if vertical { 4 } else { tags.len() }].iter().map(|tag| Feature::new(tag, 0)).collect()
}

/// Puts the marks of vertical text on their letters. Marks for which the font
/// has no rules keep the places of their own metrics.
pub(super) fn place_vertically(font: &Font, items: &mut Vec<Item>, rules: &Rules<'_>) -> Result<()> {
    rules.apply(items, font.num_glyphs(), |_, _| Ok(()))?;
    let is_on_letter = |item: &Item| item.attachment.is_some_and(|a| !a.is_cursive);
    items.iter_mut().filter(|i| is_on_letter(i)).for_each(|i| i.advance = 0);
    // The glyph is drawn relative to this point, which is at the pen.
    let origin =
        |glyph: u16| Ok::<_, Error>((i32::from(font.advance(glyph)) / 2, i32::from(font.vertical_origin(glyph)?)));
    let mut pen = 0_i32;
    // Where the pen is at each glyph, downwards, and where the glyph is drawn.
    let mut places: Vec<(i32, i32)> = Vec::with_capacity(items.len());
    for item in items {
        let (x, y) = origin(item.glyph)?;
        let own = (x.saturating_neg(), pen.saturating_neg().saturating_sub(y));
        let place = match item.attachment.and_then(|a| places.get(a.to)) {
            Some(letter) => (letter.0.saturating_add(item.x), letter.1.saturating_add(item.y)),
            None => (own.0.saturating_add(item.x), own.1.saturating_add(item.y)),
        };
        (item.x, item.y) = (place.0.saturating_sub(own.0), place.1.saturating_sub(own.1));
        pen = pen.saturating_add(item.advance);
        places.push(place);
    }
    Ok(())
}

/// How much room marks take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkWidth {
    /// That of the glyph and of the rules.
    Own,
    /// That of the rules.
    NoneBefore,
    /// None, whatever the rules say.
    NoneAfter,
}

/// Places the glyphs of a run, with the rules of the font if it has some.
pub(super) fn place(
    font: &Font,
    items: &mut Vec<Item>,
    rules: Option<&Rules<'_>>,
    kern: bool,
    right_to_left: bool,
    width: MarkWidth,
) -> Result<()> {
    let is_mark = |glyph| rules.is_some_and(|r| r.definitions.is_mark(glyph));
    for item in items.iter_mut() {
        let has_none = width == MarkWidth::NoneBefore && is_mark(item.glyph);
        item.advance = if has_none { 0 } else { i32::from(font.advance(item.glyph)) };
    }
    if let Some(rules) = rules {
        rules.apply(items, font.num_glyphs(), |_, _| Ok(()))?;
    }
    if kern && !rules.is_some_and(|r| r.has_kerning) {
        // The pairs of GPOS are for other scripts then, but the older table can
        // have some.
        let older = font.older_kerning();
        let letters: Vec<usize> = (0..items.len()).filter(|&i| !is_mark(items[i].glyph)).collect();
        for pair in letters.windows(2) {
            let kerning = i32::from(older.pair(items[pair[0]].glyph, items[pair[1]].glyph));
            let first = &mut items[pair[0]];
            first.advance = first.advance.saturating_add(kerning);
            // The second glyph is on the left side.
            if right_to_left {
                first.x = first.x.saturating_add(kerning);
            }
        }
    }
    for item in items.iter_mut().filter(|i| width == MarkWidth::NoneAfter && is_mark(i.glyph)) {
        item.advance = 0;
    }
    // From the place relative to another glyph to that relative to the pen.
    let mut attachments: Vec<Option<Attachment>> = items.iter().map(|i| i.attachment).collect();
    for start in 0..items.len() {
        let mut path = Vec::new();
        let mut at = start;
        while let Some(attachment) = attachments[at].take() {
            path.push((at, attachment));
            at = attachment.to;
        }
        for &(child, attachment) in path.iter().rev() {
            let parent = attachment.to;
            items[child].y = items[child].y.saturating_add(items[parent].y);
            if attachment.is_cursive {
                continue;
            }
            let between = if right_to_left { parent + 1..child + 1 } else { parent..child };
            let distance = items[between].iter().fold(0_i32, |sum, i| sum.saturating_add(i.advance));
            let distance = if right_to_left { distance } else { distance.saturating_neg() };
            items[child].x = items[child].x.saturating_add(items[parent].x).saturating_add(distance);
        }
    }
    Ok(())
}
