//! `telchar sign`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use telchar::file::Random;
use telchar::pki::Time;
use telchar::pki::cms::KeySigner;
use telchar::pki::tsp::{LocalAuthority, TimestampAuthority};

fn pki(name: &str) -> String {
    format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn example(name: &str) -> String {
    format!("{}/../../examples/output/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// Exit code, standard output and standard error.
fn telchar(args: &[&str], variables: &[(&str, &str)]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_telchar"))
        .args(args)
        .envs(variables.iter().copied())
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
}

/// A new file that is removed at the end.
struct New(PathBuf);

impl New {
    fn file(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn name(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for New {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn signed_files_are_valid_and_trusted() {
    let (one, two) = (New::file("one"), New::file("two"));
    let (key, certificate, ca, root) = (pki("rsa.key"), pki("rsa.pem"), pki("ca.pem"), pki("root.pem"));
    let both = New::file("certificates");
    let chain = std::fs::read_to_string(certificate).unwrap() + &std::fs::read_to_string(ca).unwrap();
    std::fs::write(&both.0, chain).unwrap();
    let call = ["sign", &example("letter.pdf"), "--output", one.name(), "--key", &key, "--certificates", both.name()];
    let more = ["--reason", "I agree", "--location", "Köln", "--field", "Author", "--certify", "forms"];
    let (code, out, errors) = telchar(&[&call[..], &more].concat(), &[]);
    assert!(code == 0 && out.contains("Author is signed by") && !out.contains("problem"), "{out}{errors}");
    let (code, out, _) = telchar(&["signatures", one.name(), "--trust", &root], &[]);
    assert!(code == 0 && out.contains("reason: I agree") && out.contains("location: Köln"), "{out}");
    assert!(out.contains("certification, allows filling in forms and signing"), "{out}");

    // A second, visible signature with another kind of key file.
    let font = format!("{}/../../tests/fixtures/fonts/Inter-Regular.ttf", env!("CARGO_MANIFEST_DIR"));
    let picture = format!("{}/../../tests/fixtures/svg/shapes.svg", env!("CARGO_MANIFEST_DIR"));
    let p12 = pki("modern.p12");
    let shown = ["--area", "50,50,200,60", "--font", &font, "--picture", &picture, "--reason", "Seen"];
    let call = ["sign", one.name(), "--output", two.name(), "--key", &p12];
    let (code, out, errors) = telchar(&[&call[..], &shown].concat(), &[("TELCHAR_KEY_PASSWORD", "geheim")]);
    assert!(code == 0 && out.contains("Signature1"), "{out}{errors}");
    let (code, out, _) = telchar(&["signatures", two.name()], &[]);
    assert!(code == 0 && out.matches("valid: yes").count() == 2, "{out}");
    let (_, out, _) = telchar(&["text", two.name(), "--annotations"], &[]);
    assert!(out.contains("Seen") && out.contains("UTC"), "{out}");
    // The new file is never an existing one.
    let (code, _, errors) = telchar(&[&call[..], &shown].concat(), &[("TELCHAR_KEY_PASSWORD", "geheim")]);
    assert!(code == 2 && errors.contains("error"), "{errors}");
}

/// A file that only the owner of this certificate can open.
fn for_recipient(certificate: &str) -> New {
    use telchar::document::{DocumentBuilder, Encryption, PageBuilder, Rect};
    use telchar::file::RecipientRights;
    let certificate = telchar::pki::Certificate::from_pem(&std::fs::read_to_string(certificate).unwrap()).unwrap();
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::from_size(99.0, 99.0))).unwrap();
    doc.set_encryption(Encryption::for_recipients(&certificate[..1], RecipientRights::Owner)).unwrap();
    let new = New::file("recipient");
    std::fs::write(&new.0, doc.finish().unwrap()).unwrap();
    new
}

#[test]
fn files_for_the_signer_as_a_recipient() {
    let (key, certificate, new) = (pki("rsa.key"), pki("to-rsa.pem"), New::file("signed-recipient"));
    let file = for_recipient(&certificate);
    let call = ["sign", file.name(), "--key", &key, "--certificates", &certificate, "--output", new.name()];
    let (code, out, errors) = telchar(&call, &[]);
    assert!(code == 0 && out.contains("Signature1 is signed by") && !out.contains("problem"), "{out}{errors}");
    // The signed file can be opened again, but this certificate is not for
    // signing.
    let (code, _, errors) = telchar(&[&call[..6], &["--long-term", "--output", "none.pdf"]].concat(), &[]);
    assert!(code == 2 && errors.contains("not meant for this use"), "{errors}");
}

#[test]
fn time_stamps_come_over_http() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/tsa", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let read = |name: &str| std::fs::read_to_string(pki(name)).unwrap();
        let signer = KeySigner::from_pem(&read("tsa.key"), &read("tsa.pem"), Random::from_seed(b"tsa")).unwrap();
        let mut authority = LocalAuthority::new(signer, "1.2.3", 1, Time::now).unwrap();
        for is_good in [true, false] {
            let mut stream = listener.accept().unwrap().0;
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            while !head.ends_with("\r\n\r\n") {
                let start = head.len();
                reader.read_line(&mut head).unwrap();
                if let Some(value) = head[start..].strip_prefix("Content-Length: ") {
                    length = value.trim().parse().unwrap();
                }
            }
            assert!(head.starts_with("POST /tsa HTTP/1.1\r\n") && head.contains("timestamp-query"), "{head}");
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            if is_good {
                let body = authority.respond(&request).unwrap();
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/timestamp-reply\r\nContent-Length:";
                stream.write_all(format!("{head} {}\r\n\r\n", body.len()).as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            } else {
                stream.write_all(b"HTTP/1.1 503 Busy\r\n\r\n").unwrap();
            }
        }
    });
    let (new, none) = (New::file("stamped"), New::file("not-stamped"));
    let (key, certificate) = (pki("p256.key"), pki("p256.pem"));
    let call =
        ["sign", &example("letter.pdf"), "--key", &key, "--certificates", &certificate, "--time-stamp", &address];
    let (code, out, errors) = telchar(&[&call[..], &["--output", new.name()]].concat(), &[]);
    assert!(code == 0, "{out}{errors}");
    let (code, out, _) = telchar(&["signatures", new.name()], &[]);
    assert!(code == 0 && out.contains("time-stamp"), "{out}");
    // Without the time-stamp, no file is written.
    let (code, _, errors) = telchar(&[&call[..], &["--output", none.name()]].concat(), &[]);
    assert!(code == 2 && errors.contains("503 Busy") && !none.0.exists(), "{errors}");
    server.join().unwrap();
}

#[test]
fn wrong_calls_write_nothing() {
    let new = New::file("nothing");
    let (file, key, certificate) = (example("letter.pdf"), pki("rsa.key"), pki("rsa.pem"));
    let good = ["sign", &file, "--key", &key, "--certificates", &certificate, "--output", new.name()];
    for (more, message) in [
        (&["--wrong", "x"][..], "no option --wrong"),
        (&["--reason"], "--reason needs a value"),
        (&["--key", &key], "twice"),
        (&["other.pdf"], "name one file"),
        (&["--certify", "all"], "--certify needs"),
        (&["--area", "1,2,3"], "--area needs"),
        (&["--area", "1,2,3,-4"], "--area needs"),
        (&["--area", "1,2,30,40"], "needs --font"),
        (&["--page", "1"], "--page needs --area"),
        (&["--area", "1,2,30,40", "--page", "99"], "number from 1 to"),
        (&["--font", "none.ttf"], "invisible"),
        (&["--time-stamp", "https://tsa.example"], "http://"),
    ] {
        let (code, out, errors) = telchar(&[&good[..], more].concat(), &[]);
        assert!(code == 2 && out.is_empty() && errors.contains(message) && !new.0.exists(), "{more:?}: {out}{errors}");
    }
    for (call, message) in [
        (&["sign", &file, "--output", new.name()][..], "--key"),
        (&["sign", &file, "--key", &key], "--output"),
        (&["sign", &file, "--key", &key, "--output", new.name()], "--certificates"),
        (&["sign", &file, "--key", &key, "--certificates", &pki("p256.pem"), "--output", new.name()], "no private key"),
        (&["sign", &file, "--key", &pki("modern.p12"), "--output", new.name()], "wrong password"),
        (&["sign", &key, "--key", &key, "--certificates", &certificate, "--output", new.name()], "error"),
    ] {
        let (code, _, errors) = telchar(call, &[]);
        assert!(code == 2 && errors.contains(message) && !new.0.exists(), "{call:?}: {errors}");
    }
}

/// Answers requests for long-term signatures, as the certificates of
/// `tests/fixtures/pki/long-term` name them, and counts them.
fn long_term_server() -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    let listener = std::net::TcpListener::bind("127.0.0.1:47811").expect("the tests need the port 47811");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let read = |name: &str| std::fs::read_to_string(pki(&format!("long-term/{name}"))).unwrap();
        let signer = KeySigner::from_pem(&read("tsa.key"), &read("tsa.pem"), Random::from_seed(b"tsa")).unwrap();
        let mut authority = LocalAuthority::new(signer, "1.2.3", 1, Time::now).unwrap();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            while !head.ends_with("\r\n\r\n") {
                let start = head.len();
                reader.read_line(&mut head).unwrap();
                if let Some(value) = head[start..].strip_prefix("Content-Length: ") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            let first = head.lines().next().unwrap().to_owned();
            let (kind, body) = match first.as_str() {
                "POST /signer HTTP/1.1" => {
                    ("application/ocsp-response", std::fs::read(pki("long-term/signer.ocsp")).unwrap())
                }
                "POST /tsa HTTP/1.1" => {
                    ("application/ocsp-response", std::fs::read(pki("long-term/tsa.ocsp")).unwrap())
                }
                "GET /root.crl HTTP/1.1" => ("application/pkix-crl", std::fs::read(pki("long-term/root.crl")).unwrap()),
                "POST /stamp HTTP/1.1" => ("application/timestamp-reply", authority.respond(&request).unwrap()),
                _ => ("text/plain", Vec::new()),
            };
            log.lock().unwrap().push(first);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(&[head.as_bytes(), &body].concat()).unwrap();
        }
    });
    seen
}

#[test]
fn long_term_signatures() {
    let seen = long_term_server();
    let (lt, lta, without) = (New::file("long-term"), New::file("archive"), New::file("without-root"));
    let (key, certificate) = (pki("long-term/signer.key"), pki("long-term/signer.pem"));
    let chain = New::file("long-term-chain");
    let pem = |name: &str| std::fs::read_to_string(pki(&format!("long-term/{name}"))).unwrap();
    std::fs::write(chain.name(), pem("signer.pem") + &pem("ca.pem") + &pem("root.pem")).unwrap();
    let call = ["sign", &example("letter.pdf"), "--key", &key, "--certificates", chain.name(), "--long-term"];
    let stamp = ["--time-stamp", "http://127.0.0.1:47811/stamp"];

    let (code, out, errors) = telchar(&[&call[..], &stamp, &["--output", lt.name()]].concat(), &[]);
    assert!(code == 0, "{out}{errors}");
    assert!(out.contains("revocation data of Long-term Signer from http://127.0.0.1:47811/signer"), "{out}");
    assert!(out.contains("revocation data of Long-term CA from http://127.0.0.1:47811/root.crl"), "{out}");
    assert!(out.contains("revocation data of Long-term TSA"), "{out}");
    let root = pki("long-term/root.pem");
    let (code, out, _) = telchar(&["signatures", lt.name(), "--trust", &root], &[]);
    assert!(code == 0 && out.contains("time-stamp"), "{out}");
    let bytes = std::fs::read(lt.name()).unwrap();
    let doc = telchar::document::Document::open(&bytes).unwrap();
    let dss = doc.catalog().get("DSS").unwrap();
    let dss = doc.file().resolve(dss).unwrap();
    let dss = dss.as_dictionary().unwrap();
    assert!(dss.contains_key("OCSPs") && dss.contains_key("CRLs") && dss.contains_key("Certs"), "{dss:?}");

    // With a document time-stamp at the end.
    let (code, out, errors) = telchar(&[&call[..], &stamp, &["--archive", "--output", lta.name()]].concat(), &[]);
    assert!(code == 0 && out.contains("added a document time-stamp"), "{out}{errors}");
    let (_, out, _) = telchar(&["signatures", lta.name(), "--trust", &root], &[]);
    assert!(out.contains("document time-stamp"), "{out}");
    assert!(seen.lock().unwrap().iter().any(|r| r.starts_with("GET /root.crl")));

    // Without the root, there is nothing to prove.
    let (code, _, errors) = telchar(
        &[
            "sign",
            &example("letter.pdf"),
            "--key",
            &key,
            "--certificates",
            &certificate,
            "--long-term",
            "--output",
            without.name(),
        ],
        &[],
    );
    assert!(code == 2 && errors.contains("root certificate") && !without.0.exists(), "{errors}");
    assert!(errors.contains("--certificates or --trust"), "{errors}");
    // Unless it is given in another way.
    let below = New::file("below-root");
    std::fs::write(below.name(), pem("signer.pem") + &pem("ca.pem")).unwrap();
    let (code, out, errors) = telchar(
        &[
            &["sign", &example("letter.pdf"), "--key", &key, "--certificates", below.name(), "--long-term"][..],
            &["--trust", &root, "--output", without.name()],
        ]
        .concat(),
        &[],
    );
    assert!(code == 0 && out.contains("Long-term CA"), "{out}{errors}");
    // The data of the time-stamp authority is not needed, but the signer's is.
    let served = seen.lock().unwrap().len();
    assert!(served >= 8, "{served}");
    for wrong in [&["--archive"][..], &["--long-term", "--archive"], &["--trust", &root]] {
        let (code, _, errors) = telchar(&[&call[..6], wrong, &["--output", without.name()]].concat(), &[]);
        assert!(code == 2 && errors.contains("--"), "{errors}");
    }
}
