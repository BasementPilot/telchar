#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Decoding zlib streams produced by the zlib reference implementation.

use telchar_filters::{Level, decode_zlib, encode_zlib};
use std::path::Path;

fn data_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

fn raw(name: &str) -> Vec<u8> {
    if name == "zeros" { vec![0; 200_000] } else { std::fs::read(data_dir().join(format!("{name}.raw"))).unwrap() }
}

#[test]
fn decodes_reference_zlib_output() {
    let mut checked = 0;
    for entry in std::fs::read_dir(data_dir()).unwrap() {
        let path = entry.unwrap().path();
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(stem) = file.strip_suffix(".zlib") else { continue };
        let name = stem.split('.').next().unwrap();
        let compressed = std::fs::read(&path).unwrap();
        assert_eq!(decode_zlib(&compressed, 1 << 30).unwrap(), raw(name), "{file}");
        checked += 1;
    }
    assert_eq!(checked, 30);
}

#[test]
fn compression_is_competitive_with_zlib() {
    for name in ["text", "skewed", "mixed"] {
        let data = raw(name);
        let ours = encode_zlib(&data, Level::Default).len();
        let zlib6 = std::fs::read(data_dir().join(format!("{name}.l6.zlib"))).unwrap().len();
        assert!(ours as f64 <= zlib6 as f64 * 1.15 + 64.0, "{name}: ours {ours}, zlib {zlib6}");
    }
}

/// Writes our compressed output for external verification with
/// `python -c "import zlib,sys; ..."` (see tools/check_deflate.py).
#[test]
fn write_outputs_for_external_check() {
    let Ok(dir) = std::env::var("TELCHAR_DEFLATE_OUT") else { return };
    for name in ["text", "random", "skewed", "zeros", "mixed"] {
        for (level, tag) in [(Level::Fast, "fast"), (Level::Default, "default"), (Level::Best, "best")] {
            std::fs::write(Path::new(&dir).join(format!("{name}.{tag}.zlib")), encode_zlib(&raw(name), level)).unwrap();
        }
    }
}
