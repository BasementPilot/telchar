//! For `tools/verify_inks.py`: converts raw RGB samples to raw CMYK samples.
//!
//! `ink_samples <press.icc> <rgb.icc or -> <intent 0..3> <compensate 0|1> <width> <in> <out>`
#![allow(clippy::unwrap_used, clippy::panic, clippy::unreachable, missing_docs)]

use telchar_document::{ConversionOptions, IccProfile, ImageSource, InkConverter, RenderingIntent};
use telchar_images::{ColorSpace, Image};

fn main() -> telchar_syntax::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [press, rgb, intent, compensates, width, from, to] = args.as_slice() else { panic!("seven arguments") };
    let intents = [
        RenderingIntent::Perceptual,
        RenderingIntent::RelativeColorimetric,
        RenderingIntent::Saturation,
        RenderingIntent::AbsoluteColorimetric,
    ];
    let mut options = ConversionOptions::default().with_intent(intents[intent.parse::<usize>().unwrap()]);
    if compensates == "0" {
        options = options.without_black_point_compensation();
    }
    let mut converter = InkConverter::new(&IccProfile::parse(std::fs::read(press)?)?, options)?;
    if rgb != "-" {
        converter = converter.with_rgb(&IccProfile::parse(std::fs::read(rgb)?)?)?;
    }
    let samples = std::fs::read(from)?;
    let width: u32 = width.parse().unwrap();
    let height = u32::try_from(samples.len() / 3).unwrap() / width;
    let image = ImageSource::Raw(Image::new(width, height, ColorSpace::Rgb, 8, samples)?);
    let ImageSource::Raw(inks) = converter.image(&image)? else { unreachable!() };
    std::fs::write(to, inks.data)?;
    Ok(())
}
