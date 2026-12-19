//! DCTEncode: baseline JPEG images (ISO 32000-2 7.4.8, ITU-T T.81), with
//! Huffman tables made for the image.

use crate::dct::{JpegSamples, ZIGZAG};
use telchar_syntax::{Error, ErrorKind, Result};

/// The quantization tables of Annex K.1, in rows.
const LUMINANCE: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51,
    87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMINANCE: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99,
];

/// How [`encode_jpeg`] stores an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegOptions {
    /// From 1 (small) to 100 (nearly as the original), as in other programs.
    pub quality: u8,
    /// Whether three components are RGB. They are then stored as brightness
    /// and colour differences, which takes far less data.
    pub rgb: bool,
    /// Whether the colour differences of RGB images get half the resolution in
    /// both directions, which is hardly visible in photos.
    pub subsample: bool,
}

impl Default for JpegOptions {
    fn default() -> Self {
        Self { quality: 85, rgb: true, subsample: true }
    }
}

/// One component in whole blocks.
struct Plane {
    /// Blocks in a row, and rows of blocks, with those that fill up the last
    /// unit.
    across: usize,
    down: usize,
    /// Blocks of a unit in each direction (`H` and `V`).
    factor: usize,
    /// 0 for brightness and everything that is no colour difference.
    table: usize,
    blocks: Vec<[i16; 64]>,
}

/// Counts or codes of symbols: the first table is for the mean values, the
/// second one for the others.
type Counts = [[u32; 256]; 2];

struct Code {
    /// The number of codes of each length, from 1 to 16.
    counts: [u8; 16],
    values: Vec<u8>,
    codes: [(u16, u8); 256],
}

impl Code {
    /// The procedure of Annex K.2, which leaves out the code of only ones.
    fn new(frequencies: &[u32; 256]) -> Self {
        let mut frequency = [0u64; 257];
        for (to, from) in frequency.iter_mut().zip(frequencies) {
            *to = u64::from(*from);
        }
        frequency[256] = 1;
        let mut sizes = [0usize; 257];
        let mut next: [Option<usize>; 257] = [None; 257];
        loop {
            // The two rarest; of equal ones those with the highest number.
            let rarest = |without: Option<usize>| {
                let used = (0..257).rev().filter(|&i| frequency[i] > 0 && Some(i) != without);
                used.min_by_key(|&i| frequency[i])
            };
            let Some(first) = rarest(None) else { break };
            let Some(second) = rarest(Some(first)) else { break };
            frequency[second] += frequency[first];
            frequency[first] = 0;
            let mut at = second;
            loop {
                sizes[at] += 1;
                match next[at] {
                    Some(other) => at = other,
                    None => break,
                }
            }
            next[at] = Some(first);
            let mut at = first;
            loop {
                sizes[at] += 1;
                match next[at] {
                    Some(other) => at = other,
                    None => break,
                }
            }
        }
        let mut bits = [0i32; 258];
        for size in sizes.iter().filter(|s| **s > 0) {
            bits[*size] += 1;
        }
        // Codes have at most 16 bits (Figure K.3).
        for length in (17..258).rev() {
            while bits[length] > 0 {
                let mut shorter = length - 2;
                while bits[shorter] == 0 {
                    shorter -= 1;
                }
                bits[length] -= 2;
                bits[length - 1] += 1;
                bits[shorter + 1] += 2;
                bits[shorter] -= 1;
            }
        }
        // The longest code is the one of the additional symbol.
        if let Some(longest) = (1..=16).rev().find(|&l| bits[l] > 0) {
            bits[longest] -= 1;
        }
        let mut values: Vec<usize> = (0..256).filter(|&i| sizes[i] > 0).collect();
        values.sort_by_key(|&i| (sizes[i], i));

        let mut counts = [0; 16];
        let mut codes = [(0, 0); 256];
        let (mut code, mut index) = (0u32, 0);
        for length in 1..=16 {
            counts[length - 1] = bits[length] as u8;
            for _ in 0..bits[length] {
                codes[values[index]] = (code as u16, length as u8);
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        Self { counts, values: values.into_iter().map(|v| v as u8).collect(), codes }
    }
}

struct Writer {
    out: Vec<u8>,
    bits: u64,
    count: u32,
}

impl Writer {
    fn put(&mut self, value: u32, count: u32) {
        self.bits = (self.bits << count) | u64::from(value);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.bits >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
        self.bits &= (1 << self.count) - 1;
    }

    fn segment(&mut self, marker: u8, data: &[u8]) {
        self.out.extend([0xFF, marker]);
        self.out.extend((data.len() as u16 + 2).to_be_bytes());
        self.out.extend(data);
    }
}

/// The table of a quality, in rows, by the formula that is usual.
fn quantization(table: &[u8; 64], quality: u8) -> [u8; 64] {
    let quality = i32::from(quality.clamp(1, 100));
    let scale = if quality < 50 { 5000 / quality } else { 200 - 2 * quality };
    table.map(|v| ((i32::from(v) * scale + 50) / 100).clamp(1, 255) as u8)
}

/// Cosines of A.3.3: `[u][x]`, with the factors for u = 0.
fn cosines() -> [[f64; 8]; 8] {
    // cos(k * pi / 16), written out, so that all systems make the same files.
    const C: [f64; 9] = [
        1.0,
        0.980_785_280_403_230_4,
        0.923_879_532_511_286_7,
        0.831_469_612_302_545_2,
        std::f64::consts::FRAC_1_SQRT_2,
        0.555_570_233_019_602_2,
        0.382_683_432_365_089_8,
        0.195_090_322_016_128_27,
        0.0,
    ];
    let cosine = |k: usize| match k % 32 {
        k @ 0..=8 => C[k],
        k @ 9..=16 => -C[16 - k],
        k @ 17..=24 => -C[k - 16],
        k => C[32 - k],
    };
    let mut out = [[0.0; 8]; 8];
    for (u, row) in out.iter_mut().enumerate() {
        for (x, value) in row.iter_mut().enumerate() {
            *value = 0.5 * cosine((2 * x + 1) * u) * if u == 0 { C[4] } else { 1.0 };
        }
    }
    out
}

/// The quantized coefficients of a block, in zigzag order.
fn transform(samples: &[f64; 64], table: &[u8; 64], cosines: &[[f64; 8]; 8]) -> [i16; 64] {
    let mut rows = [0.0; 64];
    for y in 0..8 {
        for u in 0..8 {
            rows[y * 8 + u] = (0..8).map(|x| samples[y * 8 + x] * cosines[u][x]).sum();
        }
    }
    let mut out = [0; 64];
    for (value, &place) in out.iter_mut().zip(&ZIGZAG) {
        let (v, u) = (usize::from(place) / 8, usize::from(place) % 8);
        let sum: f64 = (0..8).map(|y| rows[y * 8 + u] * cosines[v][y]).sum();
        let limit = if place == 0 { 1024.0 } else { 1023.0 };
        *value = (sum / f64::from(table[usize::from(place)])).round().clamp(-limit, limit) as i16;
    }
    out
}

/// The number of bits that a value needs, and these bits (F.1.2.1).
fn category(value: i32) -> (u8, u32) {
    let size = 32 - value.unsigned_abs().leading_zeros();
    let bits = if value < 0 { value - 1 } else { value };
    (size as u8, bits as u32 & ((1 << size) - 1))
}

/// Shows the symbols of a block, with the bits that follow each of them:
/// whether it is the mean value, the symbol, and the bits.
fn symbols(block: &[i16; 64], previous: i16, show: &mut dyn FnMut(usize, u8, u8, u32)) {
    let (size, bits) = category(i32::from(block[0]) - i32::from(previous));
    show(0, size, size, bits);
    let mut zeros = 0;
    for value in &block[1..] {
        if *value == 0 {
            zeros += 1;
            continue;
        }
        while zeros > 15 {
            show(1, 0xF0, 0, 0);
            zeros -= 16;
        }
        let (size, bits) = category(i32::from(*value));
        show(1, zeros << 4 | size, size, bits);
        zeros = 0;
    }
    if zeros > 0 {
        show(1, 0, 0, 0);
    }
}

/// Shows all blocks in the order of the scan (A.2), with the mean value of
/// the one before in the same component.
fn scan(planes: &[Plane], show: &mut dyn FnMut(&Plane, &[i16; 64], i16)) {
    let units = (planes[0].across / planes[0].factor, planes[0].down / planes[0].factor);
    let mut previous = [0; 4];
    for unit_y in 0..units.1 {
        for unit_x in 0..units.0 {
            for (plane, previous) in planes.iter().zip(&mut previous) {
                for y in 0..plane.factor {
                    for x in 0..plane.factor {
                        let at = (unit_y * plane.factor + y) * plane.across + unit_x * plane.factor + x;
                        let block = &plane.blocks[at];
                        show(plane, block, *previous);
                        *previous = block[0];
                    }
                }
            }
        }
    }
}

/// Encodes an image with 1, 3 or 4 components as a baseline JPEG image.
///
/// The marker of Adobe says whether the colours were converted, so that
/// [`decode_jpeg`](crate::decode_jpeg) and other programs need no
/// `ColorTransform`. CMYK values are stored as they are.
///
/// ```
/// use telchar_filters::{JpegOptions, JpegSamples, decode_jpeg, encode_jpeg};
///
/// let image = JpegSamples { width: 16, height: 16, components: 1, samples: vec![200; 256] };
/// let data = encode_jpeg(&image, &JpegOptions::default()).unwrap();
/// assert_eq!(decode_jpeg(&data, None, 1 << 20).unwrap(), image);
/// ```
pub fn encode_jpeg(image: &JpegSamples, options: &JpegOptions) -> Result<Vec<u8>> {
    let fail = |message: &str| Err(Error::new(ErrorKind::InvalidStream, message));
    let (width, height, components) = (image.width as usize, image.height as usize, image.components);
    if width == 0 || height == 0 || width > 65_535 || height > 65_535 {
        return fail("a JPEG image has from 1 to 65535 pixels in each direction");
    }
    if !matches!(components, 1 | 3 | 4) {
        return fail("JPEG images are written with 1, 3 or 4 components");
    }
    if image.samples.len() != width * height * components {
        return fail("the number of samples does not fit the size of the image");
    }
    if !(1..=100).contains(&options.quality) {
        return fail("the quality of a JPEG image is from 1 to 100");
    }
    let converted = components == 3 && options.rgb;
    let largest = if converted && options.subsample { 2 } else { 1 };
    let tables = [quantization(&LUMINANCE, options.quality), quantization(&CHROMINANCE, options.quality)];
    let cosines = cosines();
    let (units_x, units_y) = (width.div_ceil(8 * largest), height.div_ceil(8 * largest));

    let value = |x: usize, y: usize, component: usize| -> f64 {
        // Beyond the image, the last row and column go on.
        let at = (y.min(height - 1) * width + x.min(width - 1)) * components;
        let pixel = &image.samples[at..at + components];
        if !converted {
            return f64::from(pixel[component]);
        }
        let [r, g, b] = [0, 1, 2].map(|i| f64::from(pixel[i]));
        match component {
            0 => 0.299 * r + 0.587 * g + 0.114 * b,
            1 => -0.168_735_892 * r - 0.331_264_108 * g + 0.5 * b + 128.0,
            _ => 0.5 * r - 0.418_687_589 * g - 0.081_312_411 * b + 128.0,
        }
    };
    let planes: Vec<Plane> = (0..components)
        .map(|component| {
            let factor = if component == 0 { largest } else { 1 };
            let table = usize::from(converted && component > 0);
            let (across, down) = (units_x * factor, units_y * factor);
            let step = largest / factor;
            let mut blocks = Vec::with_capacity(across * down);
            for block_y in 0..down {
                for block_x in 0..across {
                    let mut samples = [0.0; 64];
                    for (i, sample) in samples.iter_mut().enumerate() {
                        let (x, y) = ((block_x * 8 + i % 8) * step, (block_y * 8 + i / 8) * step);
                        let mut sum = 0.0;
                        for (dy, dx) in (0..step).flat_map(|dy| (0..step).map(move |dx| (dy, dx))) {
                            sum += value(x + dx, y + dy, component);
                        }
                        *sample = sum / (step * step) as f64 - 128.0;
                    }
                    blocks.push(transform(&samples, &tables[table], &cosines));
                }
            }
            Plane { across, down, factor, table, blocks }
        })
        .collect();

    let used = 1 + usize::from(converted);
    let mut counts: Vec<Counts> = vec![[[0; 256]; 2]; used];
    scan(&planes, &mut |plane, block, previous| {
        symbols(block, previous, &mut |kind, symbol, _, _| counts[plane.table][kind][usize::from(symbol)] += 1);
    });
    let codes: Vec<[Code; 2]> = counts.iter().map(|c| [Code::new(&c[0]), Code::new(&c[1])]).collect();

    let mut writer = Writer { out: vec![0xFF, 0xD8], bits: 0, count: 0 };
    writer.segment(0xEE, &[b'A', b'd', b'o', b'b', b'e', 0, 100, 0, 0, 0, 0, u8::from(converted)]);
    for (number, table) in tables.iter().enumerate().take(used) {
        let mut data = vec![number as u8];
        data.extend(ZIGZAG.iter().map(|&place| table[usize::from(place)]));
        writer.segment(0xDB, &data);
    }
    let mut frame = vec![8];
    frame.extend((height as u16).to_be_bytes());
    frame.extend((width as u16).to_be_bytes());
    frame.push(components as u8);
    for (number, plane) in (1..).zip(&planes) {
        frame.extend([number, (plane.factor << 4 | plane.factor) as u8, plane.table as u8]);
    }
    writer.segment(0xC0, &frame);
    for (number, pair) in codes.iter().enumerate() {
        for (class, code) in pair.iter().enumerate() {
            let mut data = vec![(class << 4 | number) as u8];
            data.extend(code.counts);
            data.extend(&code.values);
            writer.segment(0xC4, &data);
        }
    }
    let mut header = vec![components as u8];
    for (number, plane) in (1..).zip(&planes) {
        header.extend([number, (plane.table << 4 | plane.table) as u8]);
    }
    header.extend([0, 63, 0]);
    writer.segment(0xDA, &header);
    scan(&planes, &mut |plane, block, previous| {
        symbols(block, previous, &mut |kind, symbol, size, bits| {
            let (code, length) = codes[plane.table][kind].codes[usize::from(symbol)];
            writer.put(u32::from(code), u32::from(length));
            writer.put(bits, u32::from(size));
        });
    });
    // The last byte is filled up with ones (F.1.2.3).
    let rest = (8 - writer.count % 8) % 8;
    writer.put((1 << rest) - 1, rest);
    writer.out.extend([0xFF, 0xD9]);
    Ok(writer.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_jpeg;

    fn picture(width: u32, height: u32, components: usize) -> JpegSamples {
        let value = |x: u32, y: u32, c: usize| match c {
            0 => x * 255 / width.max(2),
            1 => y * 255 / height.max(2),
            2 => (x + y) * 255 / (width + height),
            _ => 40 + (x / 4 % 2) * 60,
        };
        let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let samples = pixels.flat_map(|(x, y)| (0..components).map(move |c| value(x, y, c) as u8)).collect();
        JpegSamples { width, height, components, samples }
    }

    fn greatest_difference(a: &JpegSamples, b: &JpegSamples) -> u8 {
        assert_eq!((a.width, a.height, a.components), (b.width, b.height, b.components));
        a.samples.iter().zip(&b.samples).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
    }

    #[test]
    fn images_come_back() {
        for (width, height) in [(1, 1), (8, 8), (17, 9), (64, 48), (33, 100)] {
            for components in [1, 3, 4] {
                for (rgb, subsample) in [(true, false), (true, true), (false, false)] {
                    let image = picture(width, height, components);
                    let options = JpegOptions { quality: 100, rgb, subsample };
                    let data = encode_jpeg(&image, &options).unwrap();
                    let back = decode_jpeg(&data, None, 1 << 24).unwrap();
                    // Halved colour differences cannot follow steep gradients.
                    let limit = if rgb && subsample && components == 3 { 40 } else { 4 };
                    let difference = greatest_difference(&image, &back);
                    assert!(difference <= limit, "{width}x{height}x{components}: {difference}");
                }
            }
        }
    }

    #[test]
    fn quality_decides_the_size() {
        let mut image = picture(200, 120, 3);
        // Texture from a simple random generator.
        let mut state = 1u32;
        for sample in &mut image.samples {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            *sample = sample.saturating_add((state >> 16) as u8 / 8);
        }
        let sizes: Vec<usize> = [5, 30, 60, 85, 100]
            .into_iter()
            .map(|quality| {
                let data = encode_jpeg(&image, &JpegOptions { quality, ..JpegOptions::default() }).unwrap();
                assert!(decode_jpeg(&data, None, 1 << 24).is_ok());
                data.len()
            })
            .collect();
        assert!(sizes.is_sorted() && sizes[0] * 5 < sizes[4], "{sizes:?}");
    }

    #[test]
    fn codes_have_at_most_16_bits() {
        // Frequencies like Fibonacci numbers lead to the longest codes.
        let mut frequencies = [0; 256];
        let (mut a, mut b) = (1u32, 1u32);
        for frequency in frequencies.iter_mut().take(40) {
            *frequency = a;
            (a, b) = (b, a + b);
        }
        let code = Code::new(&frequencies);
        assert_eq!(code.counts.iter().map(|c| usize::from(*c)).sum::<usize>(), 40);
        assert_eq!(code.values.len(), 40);
        // Kraft's sum leaves room for the code of only ones.
        let sum: u32 = (1..=16).zip(code.counts).map(|(length, count)| u32::from(count) << (16 - length)).sum();
        assert!(sum < 1 << 16);
    }

    #[test]
    fn what_is_no_image_is_an_error() {
        let image = picture(8, 8, 3);
        let fails = |image: &JpegSamples, quality| {
            encode_jpeg(image, &JpegOptions { quality, ..JpegOptions::default() }).is_err()
        };
        assert!(!fails(&image, 1) && fails(&image, 0) && fails(&image, 101));
        assert!(fails(&JpegSamples { width: 0, samples: Vec::new(), ..image.clone() }, 85));
        assert!(fails(&JpegSamples { width: 7, ..image.clone() }, 85));
        assert!(fails(&JpegSamples { width: 12, components: 2, ..image.clone() }, 85));
        assert!(fails(&JpegSamples { width: 65_536, height: 1, components: 1, samples: vec![0; 65_536] }, 85));
    }
}
