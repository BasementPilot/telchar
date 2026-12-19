//! What two sequences have in common, in the same order.

use std::collections::HashMap;

/// The greatest number of changes for which the shortest list of them is
/// searched.
const MAX_CHANGES: usize = 2000;
/// Longer sequences are first divided at what occurs once in both.
const LONG: usize = 20_000;

/// Values that both sequences have: from where on, and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) old: usize,
    pub(crate) new: usize,
    pub(crate) length: usize,
}

/// Two parts that are still to be compared.
#[derive(Clone, Copy)]
struct Part {
    old: (usize, usize),
    new: (usize, usize),
}

/// The common values in order. For few changes, there are as many as
/// possible.
pub(crate) fn common(old: &[u32], new: &[u32]) -> Vec<Run> {
    let mut out = Vec::new();
    let mut queue = vec![Part { old: (0, old.len()), new: (0, new.len()) }];
    while let Some(part) = queue.pop() {
        let (mut a, mut b) = (&old[part.old.0..part.old.1], &new[part.new.0..part.new.1]);
        let (mut from_a, mut from_b) = (part.old.0, part.new.0);
        let start = a.iter().zip(b).take_while(|(a, b)| a == b).count();
        add(&mut out, Run { old: from_a, new: from_b, length: start });
        (a, b) = (&a[start..], &b[start..]);
        (from_a, from_b) = (from_a + start, from_b + start);
        let end = a.iter().rev().zip(b.iter().rev()).take_while(|(a, b)| a == b).count();
        (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
        add(&mut out, Run { old: from_a + a.len(), new: from_b + b.len(), length: end });
        if a.is_empty() || b.is_empty() {
            continue;
        }
        let is_long = a.len() + b.len() > LONG;
        let found = if is_long { None } else { shortest(a, b) };
        if let Some(runs) = found {
            for run in runs {
                add(&mut out, Run { old: from_a + run.old, new: from_b + run.new, length: run.length });
            }
            continue;
        }
        let anchors = anchors(a, b);
        if anchors.is_empty() {
            for run in shortest(a, b).unwrap_or_default() {
                add(&mut out, Run { old: from_a + run.old, new: from_b + run.new, length: run.length });
            }
            continue;
        }
        let mut last = (0, 0);
        for (i, j) in anchors.into_iter().chain([(a.len(), b.len())]) {
            queue.push(Part { old: (from_a + last.0, from_a + i), new: (from_b + last.1, from_b + j) });
            if i < a.len() {
                add(&mut out, Run { old: from_a + i, new: from_b + j, length: 1 });
            }
            last = (i + 1, j + 1);
        }
    }
    out.sort_unstable_by_key(|run| run.old);
    // Neighbours are one run.
    let mut joined: Vec<Run> = Vec::with_capacity(out.len());
    for run in out {
        match joined.last_mut() {
            Some(last) if (last.old + last.length, last.new + last.length) == (run.old, run.new) => {
                last.length += run.length;
            }
            _ => joined.push(run),
        }
    }
    joined
}

fn add(out: &mut Vec<Run>, run: Run) {
    if run.length > 0 {
        out.push(run);
    }
}

/// The algorithm of Myers (1986). `None` if there are too many changes.
fn shortest(a: &[u32], b: &[u32]) -> Option<Vec<Run>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let limit = (a.len() + b.len()).min(MAX_CHANGES) as isize;
    // For each diagonal from -limit on, how far `a` is used up.
    let at = |k: isize| (k + limit + 1) as usize;
    let mut reach = vec![0isize; 2 * limit as usize + 3];
    let mut history: Vec<Vec<isize>> = Vec::new();
    for changes in 0..=limit {
        history.push(reach[at(-changes) - 1..=at(changes) + 1].to_vec());
        let mut k = -changes;
        while k <= changes {
            let is_down = k == -changes || (k != changes && reach[at(k - 1)] < reach[at(k + 1)]);
            let mut x = if is_down { reach[at(k + 1)] } else { reach[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                (x, y) = (x + 1, y + 1);
            }
            reach[at(k)] = x;
            if x >= n && y >= m {
                return Some(way_back(&history, changes, (n, m)));
            }
            k += 2;
        }
    }
    None
}

/// The runs on the way that [`shortest`] found.
fn way_back(history: &[Vec<isize>], changes: isize, (mut x, mut y): (isize, isize)) -> Vec<Run> {
    let mut out = Vec::new();
    for changes in (0..=changes).rev() {
        let reach = |k: isize| history[changes as usize][(k + changes + 1) as usize];
        let k = x - y;
        let is_down = k == -changes || (k != changes && reach(k - 1) < reach(k + 1));
        let before = if is_down { k + 1 } else { k - 1 };
        let (last_x, last_y) = if changes == 0 { (0, 0) } else { (reach(before), reach(before) - before) };
        let start = match (changes, is_down) {
            (0, _) => 0,
            (_, true) => last_x,
            (_, false) => last_x + 1,
        };
        if x > start {
            out.push(Run { old: start as usize, new: (start - k) as usize, length: (x - start) as usize });
        }
        (x, y) = (last_x, last_y);
    }
    out
}

/// Values that occur exactly once in both, in the same order.
fn anchors(a: &[u32], b: &[u32]) -> Vec<(usize, usize)> {
    let mut places: HashMap<u32, [(usize, usize); 2]> = HashMap::new();
    for (side, values) in [a, b].into_iter().enumerate() {
        for (i, value) in values.iter().enumerate() {
            let place = &mut places.entry(*value).or_default()[side];
            *place = (place.0 + 1, i);
        }
    }
    let mut pairs: Vec<(usize, usize)> =
        places.values().filter(|[a, b]| a.0 == 1 && b.0 == 1).map(|[a, b]| (a.1, b.1)).collect();
    pairs.sort_unstable();
    // The longest part that also rises on the other side.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; pairs.len()];
    for (i, pair) in pairs.iter().enumerate() {
        let at = ends.partition_point(|end| pairs[*end].1 < pair.1);
        before[i] = at.checked_sub(1).map(|at| ends[at]);
        if at == ends.len() { ends.push(i) } else { ends[at] = i }
    }
    let mut out = Vec::new();
    let mut next = ends.last().copied();
    while let Some(i) = next {
        out.push(pairs[i]);
        next = before[i];
    }
    out.reverse();
    out
}

/// Pairs that rise on both sides, with the greatest sum of weights. The
/// candidates are sorted.
pub(crate) fn in_order(candidates: &[((usize, usize), usize)]) -> Vec<(usize, usize)> {
    // For each candidate the sum up to it, and the one before.
    let mut sums: Vec<(usize, Option<usize>)> = Vec::with_capacity(candidates.len());
    // The best of those so far whose second page is at most the index.
    let mut best: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    let mut at = 0;
    while at < candidates.len() {
        let row = candidates[at].0.0;
        let end = at + candidates[at..].iter().take_while(|c| c.0.0 == row).count();
        for ((_, new), weight) in &candidates[at..end] {
            let before = best.range(..*new).next_back().map(|(_, i)| *i);
            sums.push((weight + before.map_or(0, |i: usize| sums[i].0), before));
        }
        // Pages of the same row cannot follow each other.
        for i in at..end {
            let (new, sum) = (candidates[i].0.1, sums[i].0);
            if best.range(..=new).next_back().is_none_or(|(_, other)| sums[*other].0 < sum) {
                let worse: Vec<usize> =
                    best.range(new..).take_while(|(_, other)| sums[**other].0 <= sum).map(|(k, _)| *k).collect();
                for new in worse {
                    best.remove(&new);
                }
                best.insert(new, i);
            }
        }
        at = end;
    }
    let mut out = Vec::new();
    let mut next = best.last_key_value().map(|(_, i)| *i);
    while let Some(i) = next {
        out.push(candidates[i].0);
        next = sums[i].1;
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(text: &str) -> Vec<u32> {
        text.chars().map(u32::from).collect()
    }

    /// The common characters; checks that the runs are valid.
    fn shared(a: &[u32], b: &[u32]) -> usize {
        let runs = common(a, b);
        let mut end = (0, 0);
        for run in &runs {
            assert!(run.old >= end.0 && run.new >= end.1 && run.length > 0);
            assert_eq!(a[run.old..run.old + run.length], b[run.new..run.new + run.length]);
            end = (run.old + run.length, run.new + run.length);
        }
        runs.iter().map(|run| run.length).sum()
    }

    /// The length of the longest common subsequence, calculated in the plain
    /// way.
    fn longest(a: &[u32], b: &[u32]) -> usize {
        let mut row = vec![0; b.len() + 1];
        for x in a {
            let mut corner = 0;
            for (j, y) in b.iter().enumerate() {
                let above = row[j + 1];
                row[j + 1] = if x == y { corner + 1 } else { above.max(row[j]) };
                corner = above;
            }
        }
        row[b.len()]
    }

    fn random(state: &mut u32, below: u32) -> u32 {
        *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (*state >> 16) % below
    }

    #[test]
    fn finds_as_much_as_possible() {
        for (a, b, count) in
            [("", "", 0), ("abc", "", 0), ("", "abc", 0), ("abc", "abc", 3), ("abcabba", "cbabac", 4), ("ab", "xy", 0)]
        {
            assert_eq!(shared(&numbers(a), &numbers(b)), count, "{a} {b}");
        }
        let mut state = 7;
        for _ in 0..500 {
            let mut list = |values| {
                let length = random(&mut state, 40);
                (0..length).map(|_| random(&mut state, values)).collect::<Vec<_>>()
            };
            let (a, b) = (list(6), list(6));
            assert_eq!(shared(&a, &b), longest(&a, &b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn long_sequences_are_divided() {
        // Most values are rare, one is everywhere.
        let mut state = 3;
        let a: Vec<u32> = (0..60_000).map(|i| if random(&mut state, 3) == 0 { 0 } else { i / 2 + 1 }).collect();
        let mut b = a.clone();
        b.drain(10_000..12_000);
        b.splice(40_000..40_000, 100_000..105_000);
        b[50_000] = 999_999;
        assert!(shared(&a, &b) >= 57_990);
        // Nothing in common, and too many changes.
        let c: Vec<u32> = (200_000..230_000).collect();
        assert_eq!(shared(&a, &c), 0);
    }

    #[test]
    fn pairs_do_not_cross() {
        let best = in_order(&[((0, 0), 5), ((0, 1), 9), ((1, 0), 9), ((1, 1), 5), ((2, 2), 1)]);
        assert_eq!(best, [(0, 0), (1, 1), (2, 2)]);
        assert_eq!(in_order(&[((0, 1), 9), ((1, 0), 3), ((1, 1), 4)]), [(0, 1)]);
        assert_eq!(in_order(&[((0, 0), 1), ((0, 1), 1), ((0, 2), 1)]).len(), 1);
        assert!(in_order(&[]).is_empty());
    }
}
