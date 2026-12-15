//! The inverse wavelet transformations (T.800, F.3).

/// A coefficient: whole numbers for the reversible transformation, fractions
/// for the irreversible one.
pub(super) trait Sample: Copy + Default {
    /// From a magnitude with one binary place.
    fn new(magnitude: u64, negative: bool, step: f32) -> Self;

    /// Filters interleaved coefficients (F.3.8). The first one has an odd
    /// index if `odd`. Each item has the values of some columns, which are
    /// independent of each other.
    fn filter<const N: usize>(line: &mut [[Self; N]], odd: bool);
}

/// Changes every second item, from `start`, by its neighbours. Behind the
/// ends, the line continues as in a mirror (F.3.7).
fn lift<T: Copy, const N: usize>(line: &mut [[T; N]], start: usize, change: impl Fn(T, T, T) -> T) {
    let last = line.len() - 1;
    for at in (start..=last).step_by(2) {
        let before = line[if at == 0 { 1 } else { at - 1 }];
        let after = line[if at == last { last - 1 } else { at + 1 }];
        for (value, (before, after)) in line[at].iter_mut().zip(before.into_iter().zip(after)) {
            *value = change(*value, before, after);
        }
    }
}

// Damaged data can have coefficients that are too large: hence the functions
// that wrap around.
impl Sample for i32 {
    fn new(magnitude: u64, negative: bool, _: f32) -> Self {
        let value = (magnitude >> 1) as i32;
        if negative { value.wrapping_neg() } else { value }
    }

    fn filter<const N: usize>(line: &mut [[Self; N]], odd: bool) {
        if line.len() < 2 {
            if odd {
                line.iter_mut().flatten().for_each(|v| *v /= 2);
            }
            return;
        }
        let (even, odd) = (usize::from(odd), usize::from(!odd));
        lift(line, even, |v, a, b| v.wrapping_sub(a.wrapping_add(b).wrapping_add(2) >> 2));
        lift(line, odd, |v, a, b| v.wrapping_add(a.wrapping_add(b) >> 1));
    }
}

impl Sample for f32 {
    fn new(magnitude: u64, negative: bool, step: f32) -> Self {
        let value = magnitude as f32 * 0.5 * step;
        if negative { -value } else { value }
    }

    fn filter<const N: usize>(line: &mut [[Self; N]], odd: bool) {
        // Table F.4.
        const ALPHA: f32 = -1.586_134_3;
        const BETA: f32 = -0.052_980_12;
        const GAMMA: f32 = 0.882_911_1;
        const DELTA: f32 = 0.443_506_85;
        const K: f32 = 1.230_174_1;
        if line.len() < 2 {
            if odd {
                line.iter_mut().flatten().for_each(|v| *v /= 2.0);
            }
            return;
        }
        let (even, odd) = (usize::from(odd), usize::from(!odd));
        line.iter_mut().skip(even).step_by(2).flatten().for_each(|v| *v *= K);
        line.iter_mut().skip(odd).step_by(2).flatten().for_each(|v| *v /= K);
        lift(line, even, |v, a, b| v - DELTA * (a + b));
        lift(line, odd, |v, a, b| v - GAMMA * (a + b));
        lift(line, even, |v, a, b| v - BETA * (a + b));
        lift(line, odd, |v, a, b| v - ALPHA * (a + b));
    }
}

/// How many columns are filtered at once.
const COLUMNS: usize = 16;

/// Combines four sub-bands (F.3.2). They are in the upper left `width` x
/// `height` samples of a plane with `stride` samples in each row: the low-pass
/// coefficients on the left and at the top. `odd` is for the first index across
/// and down.
pub(super) fn combine<T: Sample>(plane: &mut [T], stride: usize, (width, height): (usize, usize), odd: (bool, bool)) {
    if width == 0 || height == 0 {
        return;
    }
    let low = if odd.0 { width / 2 } else { width.div_ceil(2) };
    let mut line = vec![[T::default(); 1]; width];
    for row in plane.chunks_mut(stride).take(height) {
        let (lower, upper) = row[..width].split_at(low);
        line.iter_mut().skip(usize::from(odd.0)).step_by(2).zip(lower).for_each(|(to, from)| to[0] = *from);
        line.iter_mut().skip(usize::from(!odd.0)).step_by(2).zip(upper).for_each(|(to, from)| to[0] = *from);
        T::filter(&mut line, odd.0);
        row.iter_mut().zip(&line).for_each(|(to, from)| *to = from[0]);
    }
    let low = if odd.1 { height / 2 } else { height.div_ceil(2) };
    let mut lines = vec![[T::default(); COLUMNS]; height];
    for x in (0..width).step_by(COLUMNS) {
        let columns = COLUMNS.min(width - x);
        for (y, row) in plane.chunks(stride).take(height).enumerate() {
            let to = if y < low { 2 * y + usize::from(odd.1) } else { 2 * (y - low) + usize::from(!odd.1) };
            lines[to][..columns].copy_from_slice(&row[x..x + columns]);
        }
        T::filter(&mut lines, odd.1);
        for (row, line) in plane.chunks_mut(stride).take(height).zip(&lines) {
            row[x..x + columns].copy_from_slice(&line[..columns]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The coefficients of T.800, J.10.4, for an image with one column.
    #[test]
    fn reversible_example() {
        let mut plane = [-26, -22, -30, -32, -19, 1, 5, 1, 0];
        combine(&mut plane, 1, (1, 9), (false, false));
        assert_eq!(plane.map(|v| v + 128), [101, 103, 104, 105, 96, 97, 96, 102, 109]);
    }

    #[test]
    fn constant_signals_stay_constant() {
        for odd in [false, true] {
            for length in 2..20 {
                // The low-pass filter keeps the value, the high-pass filter gives 0.
                let mut line: Vec<[f32; 1]> =
                    (0..length).map(|i| [if (i % 2 == 1) == odd { 100.0 } else { 0.0 }]).collect();
                f32::filter(&mut line, odd);
                assert!(line.iter().all(|v| (v[0] - 100.0).abs() < 0.01), "{length} {odd} {line:?}");
            }
        }
    }
}
