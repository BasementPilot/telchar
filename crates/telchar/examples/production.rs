//! Generates `examples/output/production.pdf`: an NChannel colour space, an
//! Indexed space with a long table, a profile with an alternate space,
//! printer's marks that describe themselves, and an output intent with
//! information about its profile and inks; and
//! `examples/output/preseparated.pdf`, a PDF 1.7 file in which each colourant
//! has its own page (deprecated in PDF 2.0).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, AnnotationKind, ColorSpace, DeviceN, DeviceNAttributes, DocumentBuilder, FillRule, FormBuilder,
    Function, IccProfile, MarkDetails, Metadata, MixingHints, OutputIntent, OutputIntentSubtype, PageBox, PageBuilder,
    ProfileReference, Rect, Separation, Trapped,
};
use telchar::file::Version;
use telchar::syntax::Name;

const OUTPUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/");

fn name(n: &str) -> Name {
    Name::new(n).unwrap()
}

fn orange() -> telchar::Result<ColorSpace> {
    ColorSpace::spot("Telchar Orange", ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0])
}

/// Cyan and a spot colour. The attributes describe each of them, so that a
/// program can print or show them one by one.
fn cyan_and_orange() -> telchar::Result<ColorSpace> {
    let names = vec![name("Cyan"), name("Telchar Orange")];
    Ok(ColorSpace::DeviceN(Box::new(DeviceN {
        names: names.clone(),
        alternate: ColorSpace::DeviceCmyk,
        tint: Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]; 4], "{ dup 0.5 mul exch 0 }")?,
        attributes: Some(DeviceNAttributes {
            nchannel: true,
            colorants: vec![orange()?],
            process: Some((ColorSpace::DeviceCmyk, ["Cyan", "Magenta", "Yellow", "Black"].map(name).to_vec())),
            mixing_hints: Some(MixingHints {
                solidities: vec![(name("Telchar Orange"), 0.5)],
                printing_order: names,
                dot_gain: Vec::new(),
            }),
        }),
    })))
}

/// The colours of the space in the first column, and the same colours in
/// other spaces in the second.
fn colours(doc: &mut DocumentBuilder, page: &mut PageBuilder) -> telchar::Result<()> {
    let both = doc.add_color_space(&cyan_and_orange()?)?;
    let both = page.resources().add_color_space(&both);
    let spot = doc.add_color_space(&orange()?)?;
    let spot = page.resources().add_color_space(&spot);
    let c = page.content();
    c.fill_color_space(&both);
    for (row, tints) in [(0.0, [0.6, 0.0]), (1.0, [0.0, 1.0]), (2.0, [0.6, 1.0]), (3.0, [0.2, 0.5])] {
        c.fill_color(&tints).rect(60.0, 270.0 - 40.0 * row, 60.0, 30.0).fill(FillRule::NonZero);
        c.save().fill_cmyk(tints[0], 0.5 * tints[1], tints[1], 0.0);
        c.rect(130.0, 270.0 - 40.0 * row, 60.0, 30.0).fill(FillRule::NonZero).restore();
    }
    c.fill_color_space(&spot).fill_color(&[1.0]).rect(200.0, 230.0, 60.0, 30.0).fill(FillRule::NonZero);

    // 256 colours, whose table is a stream; the base space has a profile and
    // an alternate space for programs that cannot process it.
    let profile = IccProfile::srgb()?.with_alternate(ColorSpace::DeviceRgb)?.with_metadata(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
         xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:format>application/vnd.iccprofile</dc:format>\
         </rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"r\"?>",
    )?;
    let lookup = (0..=255).flat_map(|i: u8| [i, 255 - i, 128]).collect();
    let table = ColorSpace::Indexed { base: Box::new(ColorSpace::IccBased(profile)), lookup };
    let table = doc.add_color_space(&table)?;
    let table = page.resources().add_color_space(&table);
    let c = page.content();
    c.fill_color_space(&table);
    for i in 0..50 {
        let index = f64::from(i * 5);
        c.fill_color(&[index]).rect(60.0 + 4.0 * f64::from(i), 100.0, 4.0, 30.0).fill(FillRule::NonZero);
    }
    Ok(())
}

/// Cut marks at the corners of the trim box and a colour bar, each as an
/// annotation of its own outside of the trim box.
fn marks(doc: &mut DocumentBuilder, page: &mut PageBuilder, trim: Rect) -> telchar::Result<()> {
    let size = 20.0;
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let mut cut = FormBuilder::new(Rect::from_size(size, size));
        cut.set_mark_details(MarkDetails { style: Some("Cut mark".into()), colorants: Vec::new() });
        // The lines end 4 points before the corner.
        let (h, v) = (f64::from(x) * size, f64::from(y) * size);
        let (near, far) =
            (|side: i32| if side == 0 { 0.0 } else { 4.0 }, |side: i32| if side == 0 { 16.0 } else { 20.0 });
        let line = |v: f64| if v == 0.0 { size - 0.25 } else { 0.25 };
        let c = cut.content();
        c.stroke_cmyk(1.0, 1.0, 1.0, 1.0).line_width(0.5);
        c.move_to(near(x), line(v)).line_to(far(x), line(v)).stroke();
        c.move_to(line(h), near(y)).line_to(line(h), far(y)).stroke();
        let form = doc.add_form(cut)?;
        let left = if x == 0 { trim.llx - size } else { trim.urx };
        let bottom = if y == 0 { trim.lly - size } else { trim.ury };
        let kind = AnnotationKind::PrinterMark {
            rect: Rect::new(left, bottom, left + size, bottom + size),
            form,
            name: Some("CutMark".into()),
            alternatives: Vec::new(),
        };
        page.add_annotation(doc, Annotation::new(kind))?;
    }

    let spot = doc.add_color_space(&cyan_and_orange()?)?;
    let mut bar = |fields: &[[f64; 2]], style: &str| {
        let mut form = FormBuilder::new(Rect::from_size(80.0, 10.0));
        let space = form.resources().add_color_space(&spot);
        form.content().fill_color_space(&space);
        for (i, tints) in (0..).zip(fields) {
            let rect = (20.0 * f64::from(i), 0.0, 20.0, 10.0);
            form.content().fill_color(tints).rect(rect.0, rect.1, rect.2, rect.3).fill(FillRule::NonZero);
        }
        form.set_mark_details(MarkDetails { style: Some(style.into()), colorants: vec![orange()?] });
        doc.add_form(form)
    };
    let full = bar(&[[1.0, 0.0], [0.5, 0.0], [0.0, 1.0], [0.0, 0.5]], "Colour bar with half tints")?;
    let solid = bar(&[[1.0, 0.0], [0.0, 1.0]], "Colour bar, solid colours")?;
    let kind = AnnotationKind::PrinterMark {
        rect: Rect::new(120.0, 10.0, 200.0, 20.0),
        form: full,
        name: Some("ColorBar".into()),
        alternatives: vec![("Solid".into(), solid)],
    };
    page.add_annotation(doc, Annotation::new(kind))?;
    Ok(())
}

fn production() -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata {
        title: Some("Print production".into()),
        language: Some("en-GB".into()),
        trapped: Some(Trapped::False),
        ..Metadata::default()
    })?;
    let profile = IccProfile::srgb()?;
    doc.add_output_intent(&OutputIntent {
        condition: Some("Proof on a screen".into()),
        info: Some("sRGB with the spot colour Telchar Orange".into()),
        profile_reference: Some(ProfileReference::new(profile.data(), &["https://example.com/profiles/sRGB.icc"])?),
        profile: Some(profile),
        mixing_hints: Some(MixingHints {
            solidities: vec![(name("Telchar Orange"), 0.5)],
            printing_order: vec![name("Cyan"), name("Telchar Orange")],
            dot_gain: Vec::new(),
        }),
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    })?;
    let mut page = PageBuilder::new(Rect::from_size(320.0, 340.0));
    let trim = Rect::new(30.0, 30.0, 290.0, 310.0);
    page.set_box(PageBox::Trim, trim);
    colours(&mut doc, &mut page)?;
    marks(&mut doc, &mut page, trim)?;
    doc.add_page(page)?;
    doc.finish()
}

/// The same squares on a page for cyan and a page for the spot colour.
fn preseparated() -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    doc.set_metadata(&Metadata {
        title: Some("Preseparated".into()),
        trapped: Some(Trapped::Unknown),
        ..Metadata::default()
    })?;
    for x in [40.0, 80.0] {
        let mut page = PageBuilder::new(Rect::from_size(200.0, 160.0));
        // In DeviceGray, 0 is full ink.
        page.content().fill_gray(0.0).rect(x, 40.0, 80.0, 80.0).fill(FillRule::NonZero);
        doc.add_page(page)?;
    }
    let cyan = ColorSpace::spot("Cyan", ColorSpace::DeviceCmyk, &[1.0, 0.0, 0.0, 0.0])?;
    doc.add_separations(&[
        Separation { page: 0, colorant: "Cyan".into(), color_space: Some(cyan) },
        Separation { page: 1, colorant: "Telchar Orange".into(), color_space: Some(orange()?) },
    ])?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    std::fs::create_dir_all(OUTPUT)?;
    std::fs::write(format!("{OUTPUT}production.pdf"), production()?)?;
    std::fs::write(format!("{OUTPUT}preseparated.pdf"), preseparated()?)?;
    Ok(())
}
