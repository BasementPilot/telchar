//! Decodes a GIF, BMP, TIFF, WebP or PNG file to RGBA with 8 bits for each sample,
//! for `tools/verify_image_files.py`:
//! `decode_image <file>... ` writes `<file>.out` for each, with a line that has the
//! width and the height, or the error.
use telchar_images::{
    DEFAULT_MAX_PIXELS, TiffFile, decode_bmp, decode_gif, decode_png, decode_webp, is_bmp, is_gif, is_tiff, is_webp,
};

fn main() -> std::io::Result<()> {
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path)?;
        let image = if is_gif(&data) {
            decode_gif(&data, DEFAULT_MAX_PIXELS)
        } else if is_bmp(&data) {
            decode_bmp(&data, DEFAULT_MAX_PIXELS)
        } else if is_tiff(&data) {
            TiffFile::parse(&data).and_then(|file| file.decode(0, DEFAULT_MAX_PIXELS))
        } else if is_webp(&data) {
            decode_webp(&data, DEFAULT_MAX_PIXELS)
        } else {
            decode_png(&data, DEFAULT_MAX_PIXELS)
        };
        let out = match image {
            Ok(image) => [format!("{} {}\n", image.width, image.height).into_bytes(), image.to_rgba8()].concat(),
            Err(error) => format!("error: {error}\n").into_bytes(),
        };
        std::fs::write(format!("{path}.out"), out)?;
    }
    Ok(())
}
