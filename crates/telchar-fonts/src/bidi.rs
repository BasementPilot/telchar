//! The order in which text is shown that has letters of both directions: the
//! bidirectional algorithm of Unicode (UAX #9), and the runs of one direction
//! and one script into which [`Font::shape`](crate::Font::shape) expects text
//! to be divided.
//!
//! ```
//! use telchar_fonts::bidi::{Directions, runs};
//!
//! let text = "PDF, אבג 123";
//! let directions = Directions::new(text);
//! assert!(!directions.is_right_to_left());
//! // From left to right. The number follows the Hebrew letters, so that it
//! // is at their left.
//! let order: Vec<&str> = runs(text, &directions.levels()).into_iter().map(|run| &text[run.text]).collect();
//! assert_eq!(order, ["PDF, ", "123", "אבג "]);
//! ```

use crate::bidi_data::{Class, bracket, class};
use crate::joining::{Joining, joining};
use std::ops::Range;

/// How deep embeddings and isolates can be (BD2).
const MAX_DEPTH: u8 = 125;

/// The levels of the characters of a paragraph: even ones run from left to
/// right, odd ones from right to left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directions {
    levels: Vec<u8>,
    classes: Vec<Class>,
    /// The level of the paragraph.
    base: u8,
}

/// The level of text by its first letter, between isolates (P2, P3).
fn first_strong(classes: &[Class]) -> Option<u8> {
    let mut depth = 0usize;
    for class in classes {
        match class {
            Class::Lri | Class::Rli | Class::Fsi => depth += 1,
            Class::Pdi => depth = depth.saturating_sub(1),
            Class::L if depth == 0 => return Some(0),
            Class::R | Class::Al if depth == 0 => return Some(1),
            _ => {}
        }
    }
    None
}

impl Directions {
    /// The levels of a paragraph whose direction is that of its first letter,
    /// and from left to right without letters.
    #[must_use]
    pub fn new(paragraph: &str) -> Self {
        let classes: Vec<Class> = paragraph.chars().map(class).collect();
        let base = first_strong(&classes).unwrap_or(0);
        Self::resolve(paragraph, classes, base)
    }

    /// The levels of a paragraph with this direction.
    #[must_use]
    pub fn with_direction(paragraph: &str, right_to_left: bool) -> Self {
        Self::resolve(paragraph, paragraph.chars().map(class).collect(), u8::from(right_to_left))
    }

    /// Whether the paragraph runs from right to left.
    #[must_use]
    pub fn is_right_to_left(&self) -> bool {
        self.base == 1
    }

    /// The level of each character, if the paragraph is one line.
    #[must_use]
    pub fn levels(&self) -> Vec<u8> {
        self.line(0..self.levels.len())
    }

    /// The level of each character of a line, which is a range of characters
    /// of the paragraph. Spaces at its end have the direction of the
    /// paragraph (L1).
    #[must_use]
    pub fn line(&self, characters: Range<usize>) -> Vec<u8> {
        let mut levels = self.levels.get(characters.clone()).unwrap_or_default().to_vec();
        let classes = self.classes.get(characters).unwrap_or_default();
        let mut at_end = true;
        for (level, class) in levels.iter_mut().zip(classes).rev() {
            match class {
                Class::S | Class::B => at_end = true,
                Class::Ws | Class::Fsi | Class::Lri | Class::Rli | Class::Pdi => {}
                class if is_removed(*class) => {}
                _ => at_end = false,
            }
            if at_end {
                *level = self.base;
            }
        }
        levels
    }

    fn resolve(text: &str, classes: Vec<Class>, base: u8) -> Self {
        let only_left = |c: &Class| {
            !matches!(
                c,
                Class::R | Class::Al | Class::An | Class::Rle | Class::Rlo | Class::Rli | Class::Lre | Class::Lro
            )
        };
        if base == 0 && classes.iter().all(only_left) {
            return Self { levels: vec![0; classes.len()], classes, base };
        }
        let characters: Vec<char> = text.chars().collect();
        let mut resolved = classes.clone();
        let explicit = explicit(&mut resolved, &classes, base);
        let mut levels = explicit.clone();
        for sequence in sequences(&classes, &explicit) {
            let kinds = sequence.resolve(&characters, &classes, &resolved, &explicit, base);
            for (&i, kind) in sequence.members.iter().zip(kinds) {
                levels[i] = sequence.level
                    + match (sequence.level % 2, kind) {
                        (0, Class::R) | (1, Class::L | Class::En | Class::An) => 1,
                        (0, Class::En | Class::An) => 2,
                        _ => 0,
                    };
            }
        }
        // Characters without influence are like the one before them.
        let mut last = base;
        for (level, class) in levels.iter_mut().zip(&classes) {
            if is_removed(*class) {
                *level = last;
            }
            last = *level;
        }
        Self { levels, classes, base }
    }
}

/// Characters that the rules after X9 do not see.
fn is_removed(class: Class) -> bool {
    matches!(class, Class::Rle | Class::Lre | Class::Rlo | Class::Lro | Class::Pdf | Class::Bn)
}

/// Finds for each isolate where it ends (BD9).
fn isolate_ends(classes: &[Class]) -> Vec<Option<usize>> {
    let mut ends = vec![None; classes.len()];
    let mut open = Vec::new();
    for (i, class) in classes.iter().enumerate() {
        match class {
            Class::Lri | Class::Rli | Class::Fsi => open.push(i),
            Class::Pdi => {
                if let Some(end) = open.pop().and_then(|start: usize| ends.get_mut(start)) {
                    *end = Some(i);
                }
            }
            // Paragraphs end all isolates.
            Class::B => open.clear(),
            _ => {}
        }
    }
    ends
}

/// The levels by the characters that control them (X1 to X8). Overrides
/// change the classes.
fn explicit(resolved: &mut [Class], classes: &[Class], base: u8) -> Vec<u8> {
    struct Status {
        level: u8,
        overridden: Option<Class>,
        is_isolate: bool,
    }
    let start = || vec![Status { level: base, overridden: None, is_isolate: false }];
    let mut stack = start();
    let (mut too_many_isolates, mut too_many_embeddings, mut valid_isolates) = (0usize, 0usize, 0usize);
    let ends = isolate_ends(classes);
    let mut levels = vec![base; classes.len()];
    for (i, &class) in classes.iter().enumerate() {
        let (level, overridden) = stack.last().map_or((base, None), |s| (s.level, s.overridden));
        let next = |right: bool| if right { (level + 1) | 1 } else { (level + 2) & !1 };
        let mut own = |level: u8, overridden: Option<Class>| {
            levels[i] = level;
            if let Some(class) = overridden {
                resolved[i] = class;
            }
        };
        match class {
            Class::Rle | Class::Lre | Class::Rlo | Class::Lro => {
                let next = next(matches!(class, Class::Rle | Class::Rlo));
                if next <= MAX_DEPTH && too_many_isolates == 0 && too_many_embeddings == 0 {
                    let overridden = match class {
                        Class::Rlo => Some(Class::R),
                        Class::Lro => Some(Class::L),
                        _ => None,
                    };
                    stack.push(Status { level: next, overridden, is_isolate: false });
                } else if too_many_isolates == 0 {
                    too_many_embeddings += 1;
                }
            }
            Class::Rli | Class::Lri | Class::Fsi => {
                own(level, overridden);
                // Without space for another level, the direction does not matter.
                let has_space = too_many_isolates == 0 && too_many_embeddings == 0;
                let inner = classes.get(i + 1..ends[i].unwrap_or(classes.len())).unwrap_or_default();
                let right = class == Class::Rli || class == Class::Fsi && has_space && first_strong(inner) == Some(1);
                let next = next(right);
                if next <= MAX_DEPTH && has_space {
                    valid_isolates += 1;
                    stack.push(Status { level: next, overridden: None, is_isolate: true });
                } else {
                    too_many_isolates += 1;
                }
            }
            Class::Pdi => {
                if too_many_isolates > 0 {
                    too_many_isolates -= 1;
                } else if valid_isolates > 0 {
                    too_many_embeddings = 0;
                    while stack.pop().is_some_and(|status| !status.is_isolate) {}
                    valid_isolates -= 1;
                }
                let (level, overridden) = stack.last().map_or((base, None), |s| (s.level, s.overridden));
                own(level, overridden);
            }
            Class::Pdf => {
                if too_many_isolates > 0 {
                } else if too_many_embeddings > 0 {
                    too_many_embeddings -= 1;
                } else if stack.len() > 1 && stack.last().is_some_and(|status| !status.is_isolate) {
                    stack.pop();
                }
            }
            Class::B => {
                stack = start();
                (too_many_isolates, too_many_embeddings, valid_isolates) = (0, 0, 0);
            }
            Class::Bn => {}
            _ => own(level, overridden),
        }
    }
    levels
}

/// Characters of one level that belong together, also around isolates
/// (BD13).
struct Sequence {
    /// The characters that the rules see.
    members: Vec<usize>,
    level: u8,
}

/// The sequences of isolated runs (X10).
fn sequences(classes: &[Class], levels: &[u8]) -> Vec<Sequence> {
    let ends = isolate_ends(classes);
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for i in (0..classes.len()).filter(|&i| !is_removed(classes[i])) {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|&last| levels[last] == levels[i] && classes[last] != Class::B) => {
                run.push(i);
            }
            _ => runs.push(vec![i]),
        }
    }
    let mut out: Vec<Sequence> = Vec::new();
    // Which sequence waits for the end of which isolate.
    let mut waiting: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    for run in runs {
        let (Some(&first), Some(&last)) = (run.first(), run.last()) else { continue };
        let before = if classes[first] == Class::Pdi { waiting.remove(&first) } else { None };
        let index = match before {
            Some(index) => {
                out[index].members.extend(run);
                index
            }
            None => {
                out.push(Sequence { members: run, level: levels[first] });
                out.len() - 1
            }
        };
        if let Some(end) = ends[last] {
            waiting.insert(end, index);
        }
    }
    out
}

fn direction(level: u8) -> Class {
    if level.is_multiple_of(2) { Class::L } else { Class::R }
}

impl Sequence {
    /// The classes of its members after all rules: only letters and numbers
    /// are left.
    fn resolve(
        &self,
        characters: &[char],
        original: &[Class],
        classes: &[Class],
        levels: &[u8],
        base: u8,
    ) -> Vec<Class> {
        let (Some(&first), Some(&last)) = (self.members.first(), self.members.last()) else { return Vec::new() };
        let seen = |i: &usize| !is_removed(original[*i]);
        // The levels around the sequence (X10). Isolates without an end are
        // followed by the end of the paragraph.
        let before = (0..first).rev().find(seen).filter(|&i| original[i] != Class::B).map_or(base, |i| levels[i]);
        let is_open = matches!(original[last], Class::Lri | Class::Rli | Class::Fsi);
        let after = (last + 1..levels.len()).find(seen).filter(|_| !is_open && original[last] != Class::B);
        let after = after.map_or(base, |i| levels[i]);
        let start = direction(self.level.max(before));
        let end = direction(self.level.max(after));
        let mut kinds: Vec<Class> = self.members.iter().map(|&i| classes[i]).collect();
        weak(&mut kinds, start);
        self.brackets(characters, original, classes, &mut kinds, start);
        neutral(&mut kinds, start, end, direction(self.level));
        kinds
    }

    /// Pairs of brackets have the direction of what they enclose (N0).
    fn brackets(&self, characters: &[char], original: &[Class], resolved: &[Class], kinds: &mut [Class], start: Class) {
        let mut open: Vec<(u32, usize)> = Vec::new();
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for (at, &i) in self.members.iter().enumerate() {
            let Some((pair, opens)) = (kinds[at] == Class::On).then(|| bracket(characters[i])).flatten() else {
                continue;
            };
            if opens {
                // UAX #9 says where to stop.
                if open.len() == 63 {
                    pairs.clear();
                    break;
                }
                open.push((pair, at));
            } else if let Some(found) = open.iter().rposition(|o| o.0 == pair) {
                pairs.push((open[found].1, at));
                open.truncate(found);
            }
        }
        pairs.sort_unstable();
        let strong = |kind: Class| match kind {
            Class::L => Some(Class::L),
            Class::R | Class::En | Class::An => Some(Class::R),
            _ => None,
        };
        let embedding = direction(self.level);
        for (from, to) in pairs {
            let inside: Vec<Class> = kinds[from + 1..to].iter().filter_map(|&kind| strong(kind)).collect();
            let new = if inside.contains(&embedding) {
                embedding
            } else if inside.is_empty() {
                continue;
            } else {
                // What is around them decides between both directions.
                kinds[..from].iter().rev().find_map(|&kind| strong(kind)).unwrap_or(start)
            };
            for at in [from, to] {
                kinds[at] = new;
                // Marks follow their bracket.
                let marks = self.members[at + 1..]
                    .iter()
                    .take_while(|&&i| original[i] == Class::Nsm && resolved[i] == Class::Nsm)
                    .count();
                kinds[at + 1..=at + marks].fill(new);
            }
        }
    }
}

/// Numbers and marks (W1 to W7).
fn weak(kinds: &mut [Class], start: Class) {
    let mut last = start;
    for kind in kinds.iter_mut() {
        match *kind {
            Class::Nsm => {
                *kind = if matches!(last, Class::Lri | Class::Rli | Class::Fsi | Class::Pdi) { Class::On } else { last }
            }
            _ => last = *kind,
        }
    }
    let mut strong = start;
    for kind in kinds.iter_mut() {
        match *kind {
            Class::L | Class::R | Class::Al => strong = *kind,
            Class::En if strong == Class::Al => *kind = Class::An,
            _ => {}
        }
    }
    kinds.iter_mut().filter(|kind| **kind == Class::Al).for_each(|kind| *kind = Class::R);
    for i in 1..kinds.len().saturating_sub(1) {
        match (kinds[i - 1], kinds[i], kinds[i + 1]) {
            (Class::En, Class::Es | Class::Cs, Class::En) => kinds[i] = Class::En,
            (Class::An, Class::Cs, Class::An) => kinds[i] = Class::An,
            _ => {}
        }
    }
    let mut i = 0;
    while i < kinds.len() {
        let length = kinds[i..].iter().take_while(|kind| **kind == Class::Et).count();
        let is_number = |at: Option<usize>| at.and_then(|at| kinds.get(at)) == Some(&Class::En);
        if length > 0 && (is_number(i.checked_sub(1)) || is_number(Some(i + length))) {
            kinds[i..i + length].fill(Class::En);
        }
        i += length.max(1);
    }
    let mut strong = start;
    for kind in kinds.iter_mut() {
        match *kind {
            Class::Es | Class::Et | Class::Cs => *kind = Class::On,
            Class::L | Class::R => strong = *kind,
            Class::En if strong == Class::L => *kind = Class::L,
            _ => {}
        }
    }
}

/// Spaces, punctuation and others (N1, N2).
fn neutral(kinds: &mut [Class], start: Class, end: Class, embedding: Class) {
    let is_neutral = |kind: &Class| !matches!(kind, Class::L | Class::R | Class::En | Class::An);
    let as_strong = |kind: Class| if kind == Class::L { Class::L } else { Class::R };
    let mut i = 0;
    while i < kinds.len() {
        let length = kinds[i..].iter().take_while(|kind| is_neutral(kind)).count();
        if length > 0 {
            let before = i.checked_sub(1).map_or(start, |at| as_strong(kinds[at]));
            let after = kinds.get(i + length).map_or(end, |&kind| as_strong(kind));
            kinds[i..i + length].fill(if before == after { before } else { embedding });
        }
        i += length.max(1);
    }
}

/// Whether a character only says which direction others have. Such characters
/// are not shown, and fonts do not need glyphs for them.
#[must_use]
pub fn is_control(c: char) -> bool {
    matches!(u32::from(c), 0x61C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

/// The character that is the mirror image of another one, such as the closing
/// parenthesis of the opening one, which replaces it in text from right to
/// left. [`Font::shape`](crate::Font::shape) does that itself.
#[must_use]
pub fn mirrored(c: char) -> char {
    crate::bidi_data::mirrored(c)
}

/// The order from left to right of parts of a line with these levels, as
/// indices (L2).
#[must_use]
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    let lowest = levels.iter().copied().filter(|level| level % 2 == 1).min().unwrap_or(highest + 1);
    for level in (lowest..=highest).rev() {
        let mut at = 0;
        while at < order.len() {
            let length = order[at..].iter().take_while(|&&i| levels[i] >= level).count();
            order[at..at + length].reverse();
            at += length.max(1);
        }
    }
    order
}

/// A part of a text that has one direction and one script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The part of the text, as a range of bytes.
    pub text: Range<usize>,
    /// The level of its characters.
    pub level: u8,
}

impl Run {
    /// Whether it runs from right to left.
    #[must_use]
    pub fn is_right_to_left(&self) -> bool {
        self.level % 2 == 1
    }
}

/// Divides a line into runs of one direction and one script, in the order from
/// left to right. `levels` has the level of each character, from
/// [`Directions::line`].
#[must_use]
pub fn runs(line: &str, levels: &[u8]) -> Vec<Run> {
    let mut runs: Vec<(Run, Option<u32>)> = Vec::new();
    for ((at, c), &level) in line.char_indices().zip(levels) {
        let end = at + c.len_utf8();
        // Marks and signs that many scripts have belong to the letter before.
        let script = if joining(c) == Some(Joining::Transparent) { None } else { crate::shape::script_number(c) };
        match runs.last_mut() {
            Some((run, known)) if run.level == level && (script.is_none() || known.is_none() || *known == script) => {
                run.text.end = end;
                *known = known.or(script);
            }
            _ => runs.push((Run { text: at..end, level }, script)),
        }
    }
    let levels: Vec<u8> = runs.iter().map(|(run, _)| run.level).collect();
    visual_order(&levels).into_iter().filter_map(|i| runs.get(i)).map(|(run, _)| run.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(text: &str) -> Vec<u8> {
        Directions::new(text).levels()
    }

    #[test]
    fn numbers_and_punctuation() {
        assert_eq!(levels("abc 12"), [0; 6]);
        assert_eq!(levels("אב 12,5%"), [1, 1, 1, 2, 2, 2, 2, 2]);
        // After Arabic letters, a percent sign does not belong to the number.
        assert_eq!(levels("ب 12,5%"), [1, 1, 2, 2, 2, 2, 1]);
        assert_eq!(levels("a ב (c) ד"), [0, 0, 1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(levels("א (b) ג"), [1, 1, 1, 2, 1, 1, 1]);
        assert_eq!(levels(""), [] as [u8; 0]);
        assert_eq!(Directions::with_direction("a!", true).levels(), [2, 1]);
        assert!(Directions::new("12 א").is_right_to_left());
    }

    #[test]
    fn controls() {
        // An override, and an isolate that does not change what is around it.
        assert_eq!(levels("a\u{202E}bc\u{202C}d"), [0, 0, 1, 1, 1, 0]);
        assert_eq!(levels("a\u{2067}b\u{2069}d"), [0, 0, 2, 0, 0]);
        assert_eq!(levels("a\u{2068}ב1\u{2069}d"), [0, 0, 1, 2, 0, 0]);
        // Too many levels, and ends without a beginning.
        let deep = "\u{202B}".repeat(500) + "a" + &"\u{202C}".repeat(600) + "b\u{2069}\u{2069}";
        assert_eq!(levels(&deep)[500], 126);
        assert_eq!(levels(&deep)[1101], 0);
    }

    #[test]
    fn lines_end_with_the_direction_of_the_paragraph() {
        let directions = Directions::new("abc אבג דהו");
        assert_eq!(directions.line(0..8), [0, 0, 0, 0, 1, 1, 1, 0]);
        assert_eq!(directions.line(8..11), [1, 1, 1]);
        assert_eq!(directions.levels()[7], 1);
        assert!(directions.line(5..90).is_empty(), "outside of the paragraph");
    }

    #[test]
    fn order() {
        assert_eq!(visual_order(&[0, 1, 1, 2, 2, 1, 0]), [0, 5, 3, 4, 2, 1, 6]);
        assert_eq!(visual_order(&[2, 0]), [0, 1]);
        assert_eq!(visual_order(&[]), [] as [usize; 0]);
    }

    #[test]
    fn runs_have_one_script() {
        let parts = |text: &str| -> Vec<(String, u8)> {
            let runs = runs(text, &levels(text));
            runs.into_iter().map(|run| (text[run.text].to_owned(), run.level)).collect()
        };
        let expected = |items: &[(&str, u8)]| items.iter().map(|&(t, l)| (t.to_owned(), l)).collect::<Vec<_>>();
        assert_eq!(parts("Name: محمد"), expected(&[("Name: ", 0), ("محمد", 1)]));
        assert_eq!(parts("שלום سلام"), expected(&[("سلام", 1), ("שלום ", 1)]));
        assert_eq!(parts("हिन्दी தமிழ் abc"), expected(&[("हिन्दी ", 0), ("தமிழ் ", 0), ("abc", 0)]));
        // A danda belongs to many scripts.
        assert_eq!(parts("वह। 5"), expected(&[("वह। 5", 0)]));
        assert_eq!(parts(""), expected(&[]));
    }

    #[test]
    fn isolates_without_an_end_do_not_take_long() {
        let started = std::time::Instant::now();
        let levels = levels(&("א".to_owned() + &"\u{2068}".repeat(200_000)));
        assert_eq!((levels[1], levels.len()), (1, 200_001));
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
