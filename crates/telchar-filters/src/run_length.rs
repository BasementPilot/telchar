//! RunLengthDecode (7.4.5).

use telchar_syntax::{Error, ErrorKind, Result};

/// Decodes RunLengthDecode data. Length 0-127: copy length+1 bytes;
/// 129-255: repeat the next byte 257-length times; 128: EOD.
pub fn decode_run_length(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    run_length_into(data, usize::MAX, &mut out).map(|()| out)
}

/// Stops with an error at the first run after which there would be more than
/// `max_output` bytes. What comes before an error is in `out`.
pub(crate) fn run_length_into(data: &[u8], max_output: usize, out: &mut Vec<u8>) -> Result<()> {
    out.reserve(data.len().saturating_mul(2).min(max_output));
    let mut i = 0usize;
    while let Some(&len) = data.get(i) {
        i += 1;
        let run = if len < 128 { usize::from(len) + 1 } else { 257 - usize::from(len) };
        if len != 128 && out.len() + run > max_output {
            return Err(Error::new(ErrorKind::LimitExceeded, "decoded stream exceeds the size limit"));
        }
        match len {
            0..=127 => {
                let n = usize::from(len) + 1;
                let run = data
                    .get(i..i + n)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidStream, "RunLengthDecode: truncated literal run"))?;
                out.extend_from_slice(run);
                i += n;
            }
            128 => return Ok(()),
            _ => {
                let b = *data
                    .get(i)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidStream, "RunLengthDecode: truncated repeat run"))?;
                i += 1;
                out.extend(std::iter::repeat_n(b, 257 - usize::from(len)));
            }
        }
    }
    Ok(())
}

/// Encodes data for RunLengthDecode, terminated by EOD.
#[must_use]
pub fn encode_run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 128 + 2);
    let mut i = 0usize;
    let mut literal_start = 0usize;
    let flush = |out: &mut Vec<u8>, lit: &[u8]| {
        for chunk in lit.chunks(128) {
            out.push((chunk.len() - 1) as u8);
            out.extend_from_slice(chunk);
        }
    };
    while i < data.len() {
        let b = data[i];
        let run = data[i..].iter().take(128).take_while(|&&c| c == b).count();
        if run >= 2 {
            flush(&mut out, &data[literal_start..i]);
            out.push((257 - run) as u8);
            out.push(b);
            i += run;
            literal_start = i;
        } else {
            i += 1;
        }
    }
    flush(&mut out, &data[literal_start..]);
    out.push(128);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_runs() {
        assert_eq!(decode_run_length(&[2, b'a', b'b', b'c', 254, b'x', 128, 9, 9]).unwrap(), b"abcxxx");
        assert_eq!(decode_run_length(&[129, 0]).unwrap(), vec![0u8; 128]);
        assert_eq!(decode_run_length(&[]).unwrap(), b"");
        assert!(decode_run_length(&[3, 1, 2]).is_err());
        assert!(decode_run_length(&[200]).is_err());
    }

    #[test]
    fn round_trip() {
        let mut data = vec![0u8; 300];
        data.extend((0..=255u8).cycle().take(700));
        data.extend([7u8; 3]);
        data.push(1);
        for len in [0, 1, 2, 3, 128, 129, 300, data.len()] {
            let enc = encode_run_length(&data[..len]);
            assert_eq!(*enc.last().unwrap(), 128);
            assert_eq!(decode_run_length(&enc).unwrap(), &data[..len]);
        }
        assert!(encode_run_length(&[0u8; 1000]).len() < 20);
    }
}
