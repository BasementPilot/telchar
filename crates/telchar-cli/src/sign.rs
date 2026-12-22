//! `telchar sign`.

use crate::{Failure, http, printable, write_new};
use std::collections::BTreeMap;
use std::process::ExitCode;
use telchar::document::{
    AllowedChanges, Document, DocumentBuilder, FormBuilder, ImageSource, Rect, ResourceKind, SignatureKind,
    SignatureOptions, SvgImage, VerificationOptions,
};
use telchar::file::Random;
use telchar::pki::cms::{KeySigner, Signer};
use telchar::pki::revocation::{OcspResponse, RevocationList, ocsp_request};
use telchar::pki::{Certificate, PrivateKey, Time, chain::Store, envelope::KeyRecipient, pkcs12::KeyStore};
use telchar::syntax::{Object, ObjectId};

const OPTIONS: [&str; 17] = [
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
    "--trust",
];
/// Options without a value.
const FLAGS: [&str; 2] = ["--long-term", "--archive"];

/// Signs a file. `args` is what follows the command.
pub(crate) fn run(args: &[String]) -> Result<ExitCode, Failure> {
    let mut given = BTreeMap::new();
    let mut files = Vec::new();
    let mut flags = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if FLAGS.contains(&arg.as_str()) {
            flags.push(arg.as_str());
        } else if !arg.starts_with("--") {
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
    let (long_term, archive) = (flags.contains(&"--long-term"), flags.contains(&"--archive"));
    if archive && !(long_term && option("--time-stamp").is_some()) {
        return Err("--archive needs --long-term and --time-stamp".into());
    }
    if option("--trust").is_some() && !long_term {
        return Err("--trust is for --long-term".into());
    }
    // What the chains of long-term signatures end in.
    let mut store = Store::default();
    if long_term {
        store.certificates = chain.clone();
        store.certificates.push(certificate.clone());
        store.trusted = store.certificates.iter().filter(|c| c.is_self_issued()).cloned().collect();
        if let Some(path) = option("--trust") {
            store.trusted.extend(Certificate::from_pem(&String::from_utf8_lossy(&read(path)?))?);
        }
    }
    let opener = Opener { password, key: key.clone(), certificate: certificate.clone() };
    let doc = opener.open(&bytes)?;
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
    let mut signed = doc.sign(&mut signer, options)?;
    if long_term {
        signed = long_term_data(&signed, &opener, store, now)?;
        if archive {
            let doc = opener.open(&signed)?;
            signed = doc.add_document_time_stamp(&mut authority, Some(Random::from_system()?))?;
            println!("added a document time-stamp");
        }
    }
    let code = write_new(output, &signed)?;

    // Says what those who check the signature will object to.
    let check = |doc: Document<'_>| doc.verify_signatures(&Store::default(), &VerificationOptions::default());
    let reports = opener.open(&signed).ok().and_then(|doc| check(doc).ok()).unwrap_or_default();
    let signature = reports.iter().rev().find(|report| report.signature.kind != SignatureKind::DocumentTimeStamp);
    if let Some(report) = signature {
        let subject = signer.certificate().subject_name();
        println!("{} is signed by {}", printable(&report.signature.field), printable(&subject));
        for problem in &report.problems {
            println!("problem: {problem}");
        }
    }
    Ok(code)
}

/// What opens the file and its signed version.
struct Opener {
    password: String,
    key: PrivateKey,
    certificate: Certificate,
}

impl Opener {
    fn open<'a>(&self, bytes: &'a [u8]) -> Result<Document<'a>, Failure> {
        match Document::open_with_password(bytes, &self.password) {
            Ok(doc) => Ok(doc),
            // Perhaps it is encrypted for the same key.
            Err(error) => KeyRecipient::new(self.key.clone(), self.certificate.clone(), Random::from_system()?)
                .ok()
                .and_then(|mut recipient| Document::open_with_recipient(bytes, &mut recipient).ok())
                .ok_or_else(|| error.into()),
        }
    }
}

/// Reads an answer about the status of a certificate.
fn response(bytes: &[u8], certificate: &Certificate, issuer: &Certificate) -> Result<OcspResponse, String> {
    let response = OcspResponse::from_der(bytes).map_err(|e| e.to_string())?;
    if response.check(certificate, issuer).is_none() {
        return Err("the answer does not tell the status of the certificate".into());
    }
    Ok(response)
}

/// Data that shows that a certificate was not revoked.
enum Evidence {
    Response(OcspResponse),
    List(RevocationList),
}

/// Asks the responders and fetches the lists that the certificate names.
fn evidence(certificate: &Certificate, issuer: &Certificate) -> Result<(Evidence, String), String> {
    let mut failed = Vec::new();
    for address in certificate.ocsp_urls() {
        let answer = http::ocsp(address, &ocsp_request(certificate, issuer));
        match answer.and_then(|bytes| response(&bytes, certificate, issuer)) {
            Ok(response) => return Ok((Evidence::Response(response), address.clone())),
            Err(e) => failed.push(format!("{address}: {e}")),
        }
    }
    for address in certificate.crl_urls() {
        let answer = http::download(address);
        match answer.and_then(|bytes| RevocationList::from_der(&bytes).map_err(|e| e.to_string())) {
            Ok(list) => return Ok((Evidence::List(list), address.clone())),
            Err(e) => failed.push(format!("{address}: {e}")),
        }
    }
    let name = printable(&certificate.common_name());
    if failed.is_empty() {
        return Err(format!("the certificate of {name} names no address for revocation data"));
    }
    Err(format!("no revocation data for {name}: {}", failed.join("; ")))
}

/// Fetches what shows that the certificates of the new signature, and of
/// its time-stamp, were not revoked, and stores it in the file, together
/// with the certificates (12.8.4.3).
fn long_term_data(signed: &[u8], opener: &Opener, mut store: Store, now: Time) -> Result<Vec<u8>, Failure> {
    let options = VerificationOptions { time: Some(now) };
    let doc = opener.open(signed)?;
    let report = doc.verify_signatures(&store, &options)?.pop().ok_or("the new signature is missing")?;
    let validation = report.validation.as_ref().ok_or("the certificate of the new signature cannot be checked")?;
    if !validation.is_trusted() {
        let problems: Vec<String> = validation.problems.iter().map(ToString::to_string).collect();
        return Err(format!(
            "the certificate does not lead to a root certificate that was given; give it with --certificates or --trust ({})",
            problems.join("; ")
        )
        .into());
    }
    let mut chains = vec![(validation.chain.clone(), true)];
    if let Some(stamp) = &report.time_stamp_validation {
        chains.push((stamp.chain.clone(), false));
    }
    let mut asked = Vec::new();
    for (chain, is_needed) in chains {
        for pair in chain.windows(2) {
            // The CA of the signer is often the one of the time-stamp authority.
            if asked.contains(&pair[0]) {
                continue;
            }
            asked.push(pair[0].clone());
            match evidence(&pair[0], &pair[1]) {
                Ok((found, address)) => {
                    println!("revocation data of {} from {address}", printable(&pair[0].common_name()));
                    match found {
                        Evidence::Response(response) => store.responses.push(response),
                        Evidence::List(list) => store.lists.push(list),
                    }
                }
                Err(e) if is_needed => return Err(e.into()),
                Err(e) => eprintln!("warning: time-stamp: {e}"),
            }
        }
    }
    let report = doc.verify_signatures(&store, &options)?.pop().ok_or("the new signature is missing")?;
    let unknown = report.validation.map(|v| v.unknown_revocation).unwrap_or_default();
    if !unknown.is_empty() {
        return Err(format!("the revocation data does not cover {}", printable(&unknown.join(", "))).into());
    }
    Ok(doc.add_validation_data(&store, now, Some(Random::from_system()?))?)
}

fn read(path: &str) -> Result<Vec<u8>, Failure> {
    std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}").into())
}

type Identity = (PrivateKey, Certificate, Vec<Certificate>);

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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Without a usable answer, the next address is asked.
    #[test]
    fn answers_for_other_certificates() {
        let read = |name: &str| {
            std::fs::read(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
        };
        let certificate =
            |name: &str| Certificate::from_pem(&String::from_utf8(read(name)).unwrap()).unwrap().remove(0);
        let ca = certificate("ca.pem");
        for (file, name, usable) in [
            ("good.ocsp", "p256.pem", true),
            ("revoked.ocsp", "revoked.pem", true),
            ("good.ocsp", "p384.pem", false),
            ("unauthorized.ocsp", "p256.pem", false),
        ] {
            assert_eq!(response(&read(file), &certificate(name), &ca).is_ok(), usable, "{file} {name}");
        }
    }
}
