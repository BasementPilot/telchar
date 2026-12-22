//! Requests to time-stamp authorities (RFC 3161 3.4) and OCSP responders
//! (RFC 6960 A.1), and revocation lists (RFC 5280 4.2.1.13), over HTTP
//! (RFC 9112).
//!
//! This is the only part of the program that uses the network: for
//! addresses that the user gives, and for those in certificates when the
//! user asks for long-term signatures. There is no TLS: all of these answers
//! are signed themselves, and they are checked.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);
/// How long answers and lines of their head can be.
const MAX_ANSWER: u64 = 1 << 20;
/// Revocation lists of large authorities have many entries.
const MAX_LIST: u64 = 1 << 26;

/// A kind of request.
struct Request<'a> {
    /// `None` for `GET`.
    body: Option<(&'a [u8], &'a str)>,
    /// The type of answer that is accepted, and checked if it is given.
    accept: Option<&'a str>,
    limit: u64,
}
const MAX_LINE: u64 = 1 << 13;

/// The host, the port, and the path of an address.
fn parts(address: &str) -> Result<(&str, u16, &str), String> {
    let (scheme, rest) = address.split_at_checked(7).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("http://") {
        return Err(format!(
            "{address} is no address with http://; time-stamps are signed, so that they are safe without https://"
        ));
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => {
            (name, port.parse().map_err(|_| format!("wrong port in {address}"))?)
        }
        _ => (host, 80),
    };
    let allowed = |c: char| c.is_ascii_graphic() && c != '@';
    if name.is_empty() || !rest.chars().all(allowed) {
        return Err(format!("wrong address: {address}"));
    }
    Ok((name, port, path))
}

/// Asks for a time-stamp token and returns the answer.
pub(crate) fn time_stamp(address: &str, request: &[u8]) -> Result<Vec<u8>, String> {
    let body = Some((request, "application/timestamp-query"));
    send(address, &Request { body, accept: Some("application/timestamp-reply"), limit: MAX_ANSWER })
}

/// Asks for the status of a certificate.
pub(crate) fn ocsp(address: &str, request: &[u8]) -> Result<Vec<u8>, String> {
    let body = Some((request, "application/ocsp-request"));
    send(address, &Request { body, accept: Some("application/ocsp-response"), limit: MAX_ANSWER })
}

/// Fetches a revocation list. Servers give them various types.
pub(crate) fn download(address: &str) -> Result<Vec<u8>, String> {
    send(address, &Request { body: None, accept: None, limit: MAX_LIST })
}

/// Sends a request and returns the body of the answer.
fn send(address: &str, request: &Request<'_>) -> Result<Vec<u8>, String> {
    let (host, port, path) = parts(address)?;
    let failed = |e: std::io::Error| format!("cannot reach {host}: {e}");
    let mut last = format!("{host} is not known");
    let name = host.trim_start_matches('[').trim_end_matches(']');
    let mut connection = None;
    for target in (name, port).to_socket_addrs().map_err(failed)? {
        match TcpStream::connect_timeout(&target, TIMEOUT) {
            Ok(stream) => {
                connection = Some(stream);
                break;
            }
            Err(e) => last = failed(e),
        }
    }
    let mut stream = connection.ok_or(last)?;
    stream.set_read_timeout(Some(TIMEOUT)).and(stream.set_write_timeout(Some(TIMEOUT))).map_err(failed)?;
    let host_field = if port == 80 { host.to_owned() } else { format!("{host}:{port}") };
    let slash = if path.starts_with('/') { "" } else { "/" };
    let accept = request.accept.map(|kind| format!("Accept: {kind}\r\n")).unwrap_or_default();
    let (method, fields, body) = match request.body {
        Some((body, kind)) => ("POST", format!("Content-Type: {kind}\r\nContent-Length: {}\r\n", body.len()), body),
        None => ("GET", String::new(), &[][..]),
    };
    let head =
        format!("{method} {slash}{path} HTTP/1.1\r\nHost: {host_field}\r\n{fields}{accept}Connection: close\r\n\r\n");
    stream.write_all(&[head.as_bytes(), body].concat()).map_err(failed)?;
    answer(&mut BufReader::new(stream), request.accept, request.limit).map_err(|e| format!("{host}: {e}"))
}

fn line(reader: &mut impl BufRead) -> Result<String, String> {
    let mut out = Vec::new();
    reader.take(MAX_LINE).read_until(b'\n', &mut out).map_err(|e| e.to_string())?;
    if out.pop() != Some(b'\n') {
        return Err("the answer is incomplete".into());
    }
    Ok(String::from_utf8_lossy(&out).trim_end().to_owned())
}

/// Reads an answer to its end.
fn answer(reader: &mut impl BufRead, accept: Option<&str>, limit: u64) -> Result<Vec<u8>, String> {
    let (mut length, mut is_chunked, mut content_type);
    loop {
        let status = line(reader)?;
        let mut words = status.splitn(3, ' ');
        let is_http = words.next().is_some_and(|version| version.starts_with("HTTP/1."));
        let code = words.next().and_then(|code| code.parse::<u16>().ok());
        let Some(code) = code.filter(|_| is_http) else { return Err("the answer is not HTTP".into()) };
        (length, is_chunked, content_type) = (None, false, String::new());
        for count in 0.. {
            let field = line(reader)?;
            if field.is_empty() {
                break;
            }
            if count == 100 {
                return Err("the head of the answer is too long".into());
            }
            let Some((name, value)) = field.split_once(':') else { continue };
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "content-length" => {
                    length = Some(value.parse::<u64>().map_err(|_| "the answer has a wrong length".to_owned())?);
                }
                "transfer-encoding" if value.eq_ignore_ascii_case("chunked") => is_chunked = true,
                "transfer-encoding" => return Err(format!("the encoding {value} is not supported")),
                "content-type" => content_type = value.to_ascii_lowercase(),
                _ => {}
            }
        }
        match code {
            // Interim answers.
            100..=199 => {}
            200 => break,
            _ => {
                return Err(format!(
                    "the answer is {}",
                    status.chars().filter(|c| !c.is_control()).collect::<String>()
                ));
            }
        }
    }
    let long = || "the answer is too long".to_owned();
    let mut body = Vec::new();
    if is_chunked {
        loop {
            let size = line(reader)?;
            let size = size.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(size, 16).map_err(|_| "the answer is damaged".to_owned())?;
            if size == 0 {
                break;
            }
            if size > limit - body.len() as u64 {
                return Err(long());
            }
            exactly(reader, size, &mut body)?;
            line(reader)?;
        }
    } else if let Some(length) = length {
        if length > limit {
            return Err(long());
        }
        exactly(reader, length, &mut body)?;
    } else {
        reader.take(limit + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
        if body.len() as u64 > limit {
            return Err(long());
        }
    }
    if let Some(kind) = accept
        && !content_type.starts_with(kind)
    {
        return Err(format!("the answer is not {kind}, but {content_type:?}"));
    }
    Ok(body)
}

fn exactly(reader: &mut impl BufRead, size: u64, body: &mut Vec<u8>) -> Result<(), String> {
    let before = body.len() as u64;
    reader.take(size).read_to_end(body).map_err(|e| e.to_string())?;
    if body.len() as u64 - before == size { Ok(()) } else { Err("the answer is incomplete".into()) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(parts("http://tsa.example/a?b=c#d"), Ok(("tsa.example", 80, "/a?b=c")));
        assert_eq!(parts("http://tsa.example:318"), Ok(("tsa.example", 318, "")));
        assert_eq!(parts("http://[::1]:8080/x"), Ok(("[::1]", 8080, "/x")));
        assert_eq!(parts("http://[::1]/x"), Ok(("[::1]", 80, "/x")));
        // RFC 3986 3.1
        assert_eq!(parts("HTTP://tsa.example/A"), Ok(("tsa.example", 80, "/A")));
        for wrong in [
            "https://tsa.example",
            "tsa.example",
            "http://",
            "http://a:b/",
            "http://u:p@a/",
            "http://a/\r\nX: y",
            "http://a/b c",
        ] {
            assert!(parts(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn answers() {
        let of = |text: &str| {
            answer(&mut text.as_bytes(), Some("application/timestamp-reply"), MAX_ANSWER)
                .map(|body| String::from_utf8(body).unwrap())
        };
        let ok = "HTTP/1.1 200 OK\r\nContent-Type: application/timestamp-reply\r\n";
        assert_eq!(of(&format!("{ok}Content-Length: 3\r\n\r\nabcd")).unwrap(), "abc");
        assert_eq!(of(&format!("{ok}\r\nabcd")).unwrap(), "abcd");
        assert_eq!(of(&format!("HTTP/1.1 100 Continue\r\n\r\n{ok}\r\na")).unwrap(), "a");
        assert_eq!(
            of(&format!("{ok}Transfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n2\r\nde\r\n0\r\n\r\n")).unwrap(),
            "abcde"
        );
        for (wrong, message) in [
            (format!("{ok}Content-Length: 9\r\n\r\nabcd"), "incomplete"),
            (format!("{ok}Content-Length: 99999999\r\n\r\nabcd"), "too long"),
            (format!("{ok}Content-Length: -1\r\n\r\n"), "wrong length"),
            (format!("{ok}Transfer-Encoding: chunked\r\n\r\nfffffffffffffff\r\n"), "too long"),
            (format!("{ok}Transfer-Encoding: chunked\r\n\r\n5\r\nab"), "incomplete"),
            (format!("{ok}Transfer-Encoding: chunked\r\n\r\nx\r\n"), "damaged"),
            (format!("{ok}Transfer-Encoding: gzip\r\n\r\nx"), "not supported"),
            ("HTTP/1.1 404 Not Found\r\n\r\n".to_owned(), "404 Not Found"),
            ("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<p>".to_owned(), "text/html"),
            ("SSH-2.0\r\n\r\n".to_owned(), "not HTTP"),
            (format!("{ok}X: {}", "y".repeat(10_000)), "incomplete"),
            (format!("{ok}{}", "a: b\r\n".repeat(200)), "too long"),
            (String::new(), "incomplete"),
        ] {
            let error = of(&wrong).unwrap_err();
            assert!(error.contains(message), "{error} / {message}");
        }
        // Lists of any type, up to their own limit.
        let list = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nab";
        assert_eq!(answer(&mut list.as_bytes(), None, MAX_LIST).unwrap(), b"ab");
        assert!(answer(&mut list.as_bytes(), None, 1).unwrap_err().contains("too long"));
    }
}
