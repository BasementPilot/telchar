//! `telchar sign`.

use crate::{Failure, http, printable, write_new};
use std::collections::BTreeMap;
use std::process::ExitCode;
use telchar::document::{
    AllowedChanges, Document, DocumentBuilder, FormBuilder, ImageSource, Rect, ResourceKind, SignatureOptions,
    SvgImage, VerificationOptions,
};
use telchar::file::Random;
use telchar::pki::cms::{KeySigner, Signer};
use telchar::pki::{Certificate, Time, chain::Store, envelope::KeyRecipient, pkcs12::KeyStore};
use telchar::syntax::{Object, ObjectId};

const OPTIONS: [&str; 16] = [
    "--output",
    "--password",
    "--key",
    "--key-password",
    "--certificates",
    "--field",
    "--page",
    "--area",
    "--font",
    "--picture",
    "--name",
    "--reason",
    "--location",
    "--contact",
    "--certify",
    "--time-stamp",
];

/// Signs a file. `args` is what follows the command.
pub(crate) fn run(args: &[String]) -> Result<ExitCode, Failure> {
    let mut given = BTreeMap::new();
    let mut files = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with("--") {
            files.push(arg.as_str());
        } else if !OPTIONS.contains(&arg.as_str()) {
            return Err(format!("there is no option {arg}; see `telchar help sign`").into());
        } else {
            let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
            if given.insert(arg.as_str(), value.as_str()).is_some() {
                return Err(format!("{arg} is there twice").into());
            }
        }
    }
    let option = |name: &str| given.get(name).copied();
    let [path] = files[..] else { return Err("name one file to sign".into()) };
    let output = option("--output").ok_or("name the new file with --output")?;
    let key = option("--key").ok_or("name the file with your key and certificate with --key")?;
    let variable = |name: &str| std::env::var(name).ok();
    let password = option("--password").map(str::to_owned).or_else(|| variable("TELCHAR_PASSWORD"));
    let password = password.unwrap_or_default();
    let key_password = option("--key-password").map(str::to_owned).or_else(|| variable("TELCHAR_KEY_PASSWORD"));
    let key_password = key_password.unwrap_or_else(|| password.clone());

    let bytes = read(path)?;
    let (key, certificate, chain) = identity(key, &key_password, option("--certificates"))?;
    let doc = match Document::open_with_password(&bytes, &password) {
        Ok(doc) => doc,
        // Perhaps it is encrypted for the same key.
        Err(error) => KeyRecipient::new(key.clone(), certificate.clone(), Random::from_system()?)
            .ok()
            .and_then(|mut recipient| Document::open_with_recipient(&bytes, &mut recipient).ok())
            .ok_or(error)?,
    };
    let now = Time::now();
    let (from, to) = certificate.validity();
    if now < from || now > to {
        eprintln!("warning: the certificate is valid only from {from} to {to}");
    }
    let mut signer = KeySigner::new(key, certificate, Random::from_system()?)?.with_chain(chain);

    let mut options = SignatureOptions::new().time(now).application("Telchar", env!("CARGO_PKG_VERSION"));
    if let Some(value) = option("--field") {
        options = options.field(value);
    }
    if let Some(value) = option("--name") {
        options = options.name(value);
    }
    if let Some(value) = option("--reason") {
        options = options.reason(value);
    }
    if let Some(value) = option("--location") {
        options = options.location(value);
    }
    if let Some(value) = option("--contact") {
        options = options.contact(value);
    }
    options = match option("--certify") {
        None => options,
        Some("none") => options.certify(AllowedChanges::None),
        Some("forms") => options.certify(AllowedChanges::FillForms),
        Some("annotations") => options.certify(AllowedChanges::Annotate),
        Some(_) => return Err("--certify needs none, forms or annotations".into()),
    };

    let place = place(&doc, option("--field"), option("--page"), option("--area"))?;
    let shown = [option("--font"), option("--picture")];
    match &place {
        Some(place) if shown != [None; 2] => {
            let name = option("--name").map_or_else(|| signer.certificate().common_name(), str::to_owned);
            let time = now.to_string();
            let lines = [Some(name.as_str()), Some(time.as_str()), option("--reason"), option("--location")];
            let lines: Vec<&str> = lines.into_iter().flatten().filter(|line| !line.is_empty()).collect();
            let (content, form) = appearance(place.area, shown, &lines)?;
            if let Some(page) = place.new_on {
                options = options.visible(page, place.area);
            }
            options = options.appearance(content, form);
        }
        Some(place) if place.new_on.is_some() => {
            return Err("a visible signature needs --font for its text, --picture or both".into());
        }
        None if shown != [None; 2] => {
            return Err("the signature would be invisible; give its place with --area".into());
        }
        _ => {}
    }
    let address = option("--time-stamp");
    let mut authority =
        |request: &[u8]| http::time_stamp(address.unwrap_or_default(), request).map_err(telchar::pki::Error::External);
    if address.is_some() {
        options = options.time_stamp(&mut authority);
    }
    let signed = doc.sign(&mut signer, options)?;
    let code = write_new(output, &signed)?;

    // Says what those who check the signature will object to.
    let checked = Document::open_with_password(&signed, &password)
        .and_then(|doc| doc.verify_signatures(&Store::default(), &VerificationOptions::default()));
    if let Some(report) = checked.ok().as_ref().and_then(|reports| reports.last()) {
        let subject = signer.certificate().subject_name();
        println!("{} is signed by {}", printable(&report.signature.field), printable(&subject));
        for problem in &report.problems {
            println!("problem: {problem}");
        }
    }
    Ok(code)
}

fn read(path: &str) -> Result<Vec<u8>, Failure> {
    std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}").into())
}

type Identity = (telchar::pki::PrivateKey, Certificate, Vec<Certificate>);

/// The key, its certificate, and other ones to embed.
fn identity(key: &str, password: &str, certificates: Option<&str>) -> Result<Identity, Failure> {
    let mut bytes = read(key)?;
    let mut others = Vec::new();
    if let Some(path) = certificates {
        let more = read(path)?;
        if bytes.windows(11).any(|w| w == b"-----BEGIN ") {
            bytes.push(b'\n');
            bytes.extend(more);
        } else {
            others = Certificate::from_pem(&String::from_utf8_lossy(&more))?;
        }
    }
    let identity = KeyStore::from_file(&bytes, password).and_then(|store| store.identity());
    let (key, certificate, mut chain) = identity.map_err(|e| {
        let hint = if certificates.is_none() { "; --certificates names a file with the certificate" } else { "" };
        let hint = if matches!(&e, telchar::pki::Error::Key(m) if m.contains("no private key")) { hint } else { "" };
        format!("{key}: {e}{hint}")
    })?;
    for other in others {
        if other != certificate && !chain.contains(&other) {
            chain.push(other);
        }
    }
    Ok((key, certificate, chain))
}

/// Where the signature is shown.
struct Place {
    area: Rect,
    /// The page of a new field.
    new_on: Option<usize>,
}

/// `None` for invisible signatures.
fn place(
    doc: &Document<'_>,
    field: Option<&str>,
    page: Option<&str>,
    area: Option<&str>,
) -> Result<Option<Place>, Failure> {
    let fields = doc.form_fields()?;
    if let Some(field) = field.and_then(|name| fields.iter().find(|f| f.name == name)) {
        if page.is_some() || area.is_some() {
            return Err(format!("the field {} has a place already; leave out --page and --area", field.name).into());
        }
        let Some(widget) = field.widgets.first() else { return Ok(None) };
        let dict = doc.file().get_dictionary(*widget)?;
        let sides = dict.get_array("Rect").unwrap_or_default();
        let sides: Vec<f64> = sides.iter().filter_map(Object::as_number).collect();
        let [a, b, c, d] = sides[..] else { return Ok(None) };
        let area = Rect::new(a.min(c), b.min(d), a.max(c), b.max(d));
        let is_visible = area.width() > 0.0 && area.height() > 0.0;
        return Ok(is_visible.then_some(Place { area, new_on: None }));
    }
    let Some(area) = area else {
        return if page.is_some() { Err("--page needs --area, too".into()) } else { Ok(None) };
    };
    let numbers: Vec<f64> =
        area.split(',').filter_map(|v| v.trim().parse().ok()).filter(|v: &f64| v.is_finite()).collect();
    let [left, bottom, width, height] = numbers[..] else {
        return Err("--area needs <left>,<bottom>,<width>,<height> in points".into());
    };
    if width <= 0.0 || height <= 0.0 || area.split(',').count() != 4 {
        return Err("--area needs <left>,<bottom>,<width>,<height> in points".into());
    }
    let count = doc.pages()?.len();
    let page = page.map_or(Some(1), |page| page.parse::<usize>().ok()).filter(|page| (1..=count).contains(page));
    let page = page.ok_or_else(|| format!("--page needs a number from 1 to {count}"))?;
    Ok(Some(Place { area: Rect::new(left, bottom, left + width, bottom + height), new_on: Some(page - 1) }))
}

/// What the signature shows: a picture on the left, and lines of text.
fn appearance(
    area: Rect,
    [font, picture]: [Option<&str>; 2],
    lines: &[&str],
) -> Result<(DocumentBuilder, ObjectId), Failure> {
    let mut doc = DocumentBuilder::new();
    let font =
        font.map(|path| doc.add_font(read(path)?).map_err(|e| Failure::from(format!("{path}: {e}")))).transpose()?;
    let (width, height) = (area.width(), area.height());
    let mut form = FormBuilder::new(Rect::from_size(width, height));
    let mut left = 0.0;
    if let Some(path) = picture {
        let wrong = |e| Failure::from(format!("{path}: {e}"));
        let data = read(path)?;
        let (image, size) = if data.starts_with(&[0x1F, 0x8B]) || data.trim_ascii_start().starts_with(b"<") {
            let mut image = SvgImage::parse(&data).map_err(wrong)?;
            if let Some(font) = font {
                image.default_font(font);
            }
            (doc.add_svg(&image).map_err(wrong)?, image.size())
        } else {
            let image = ImageSource::from_bytes(&data).map_err(wrong)?;
            let (width, height) = image.size();
            (doc.add_image(&image).map_err(wrong)?, (f64::from(width), f64::from(height)))
        };
        let space = if font.is_some() { 0.4 * width } else { width };
        let scale = (space / size.0).min(height / size.1);
        let (w, h) = (size.0 * scale, size.1 * scale);
        form.draw_image(image, (space - w) / 2.0, (height - h) / 2.0, w, h);
        left = space;
    }
    if let Some(font) = font {
        // The largest size up to 12 points with which all lines fit.
        let margin = 0.04 * height.min(width);
        let lines: Vec<_> = lines.iter().map(|line| doc.shape(font, line)).collect::<Result<_, _>>()?;
        let widest = lines.iter().map(|line| line.width(1.0)).fold(0.1, f64::max);
        let size = ((height - 2.0 * margin) / (1.25 * lines.len() as f64))
            .min((width - left - 2.0 * margin) / widest)
            .min(12.0);
        let name = doc.font_object(font)?;
        let name = form.resources().add(ResourceKind::Font, name);
        let top = (height + 1.25 * size * lines.len() as f64) / 2.0;
        for (i, line) in lines.iter().enumerate() {
            let y = top - 1.25 * size * i as f64 - size;
            form.content().begin_text().font(&name, size).move_text(left + margin, y).show(line).end_text();
        }
    }
    let form = doc.add_form(form)?;
    Ok((doc, form))
}
