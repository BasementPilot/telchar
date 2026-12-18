//! Rough throughput measurement for Flate (`cargo run --release -p telchar-filters --example bench_flate`).
#![allow(clippy::unwrap_used, missing_docs)]
use std::time::Instant;
use telchar_filters::{Level, decode_zlib, encode_zlib};

fn main() {
    let mut lcg = 1u32;
    let data: Vec<u8> = (0..32 * 1024 * 1024)
        .map(|i| {
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if i % 7 < 4 { b"PDF content 0 0 m 10 l S\n"[i % 25] } else { (lcg >> 28) as u8 }
        })
        .collect();
    let t = Instant::now();
    let z = encode_zlib(&data, Level::Default);
    let enc = t.elapsed();
    let t = Instant::now();
    let out = decode_zlib(&z, usize::MAX).unwrap();
    let dec = t.elapsed();
    assert_eq!(out, data);
    let mb = data.len() as f64 / 1e6;
    println!(
        "{} MB -> {} MB; encode {:.1} MB/s, decode {:.1} MB/s",
        mb,
        z.len() as f64 / 1e6,
        mb / enc.as_secs_f64(),
        mb / dec.as_secs_f64()
    );
}
