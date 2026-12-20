"""Checks long-term signatures of `telchar sign --long-term` with pyHanko
(development tool).

A test server on 127.0.0.1:47811 answers what the certificates in
`tests/fixtures/pki/long-term` name: OCSP for the signer and the time-stamp
authority, a revocation list of the root, and time-stamps, which OpenSSL
makes. Telchar signs a file with `--long-term`, and one with `--archive` as
well; pyHanko then has to accept them as PAdES B-LT and B-LTA, with the
revocation data stored in the files and no network, and OpenSSL has to read
every OCSP answer and list that they store.

pyHanko checks the time-stamp in a signature before it believes the data
stored in the file; without a network, it is given that data to start with.

Usage: python -I tools/verify_long_term.py
Before: cargo build -p telchar-cli. Requires pyHanko and OpenSSL; the port
47811 must be free (not while `cargo test` runs).
"""
import http.server
import io
import os
import pathlib
import subprocess
import sys
import tempfile
import threading

from asn1crypto import pem, x509
from pyhanko.pdf_utils.reader import PdfFileReader
from pyhanko.sign.validation import RevocationInfoValidationType, validate_pdf_ltv_signature
from pyhanko.sign.validation.dss import DocumentSecurityStore

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/fixtures/pki/long-term"


def program():
    name = "telchar.exe" if os.name == "nt" else "telchar"
    found = [p for p in (ROOT / "target" / profile / name for profile in ("release", "debug")) if p.exists()]
    if not found:
        sys.exit("build the program first: cargo build -p telchar-cli")
    return str(max(found, key=lambda path: path.stat().st_mtime))


def server(folder):
    config = os.path.join(folder, "tsa.cnf")
    serial = os.path.join(folder, "serial").replace("\\", "/")
    with open(serial, "w") as f:
        f.write("01\n")
    with open(config, "w") as f:
        f.write(f"[tsa]\ndefault_tsa=t\n[t]\nserial={serial}\ndefault_policy=1.2.3\nsigner_digest=sha256\n"
                "digests=sha256,sha384,sha512\naccuracy=secs:1\ness_cert_id_alg=sha256\n")

    class Handler(http.server.BaseHTTPRequestHandler):
        def reply(self, kind, body):
            self.send_response(200 if body else 404)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            self.reply("application/pkix-crl", (FIXTURES / "root.crl").read_bytes() if self.path == "/root.crl" else b"")

        def do_POST(self):
            request = self.rfile.read(int(self.headers["Content-Length"]))
            if self.path == "/stamp":
                query = os.path.join(folder, "query.tsq")
                with open(query, "wb") as f:
                    f.write(request)
                answer = subprocess.run(["openssl", "ts", "-reply", "-config", config, "-queryfile", query, "-inkey",
                                         FIXTURES / "tsa.key", "-signer", FIXTURES / "tsa.pem", "-chain",
                                         FIXTURES / "ca.pem"], capture_output=True).stdout
                self.reply("application/timestamp-reply", answer)
            elif self.path in ("/signer", "/tsa"):
                self.reply("application/ocsp-response", (FIXTURES / f"{self.path[1:]}.ocsp").read_bytes())
            else:
                self.reply("text/plain", b"")

        def log_message(self, *args):
            pass

    httpd = http.server.HTTPServer(("127.0.0.1", 47811), Handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


def reader_of(path):
    with open(path, "rb") as f:
        return PdfFileReader(io.BytesIO(f.read()))


def stored(path, problems):
    """OpenSSL reads every OCSP answer and revocation list in the store."""
    dss = DocumentSecurityStore.read_dss(reader_of(path))
    for kind, items in [("ocsp", dss.ocsps), ("crl", dss.crls)]:
        for item in items:
            # A file: OpenSSL on Windows does not read binary data from pipes.
            item_path = path + "." + kind
            with open(item_path, "wb") as f:
                f.write(item.get_object().data)
            command = ["openssl", "ocsp", "-respin", item_path, "-resp_text", "-noverify"] if kind == "ocsp" else \
                ["openssl", "crl", "-inform", "DER", "-noout", "-text", "-in", item_path]
            result = subprocess.run(command, capture_output=True)
            if result.returncode != 0:
                problems.append(f"{path}: OpenSSL cannot read a stored {kind}: {result.stderr[:200]!r}")
    return len(dss.certs), len(dss.ocsps), len(dss.crls)


def main():
    telchar = program()
    root = x509.Certificate.load(pem.unarmor((FIXTURES / "root.pem").read_bytes())[2])
    problems = []
    with tempfile.TemporaryDirectory() as folder:
        httpd = server(folder)
        chain = os.path.join(folder, "chain.pem")
        with open(chain, "wb") as f:
            f.write(b"".join((FIXTURES / name).read_bytes() for name in ["signer.pem", "ca.pem", "root.pem"]))
        for name, extra, kind in [("lt.pdf", [], RevocationInfoValidationType.PADES_LT),
                                  ("lta.pdf", ["--archive"], RevocationInfoValidationType.PADES_LTA)]:
            path = os.path.join(folder, name)
            call = [telchar, "sign", str(ROOT / "examples/output/letter.pdf"), "--key", str(FIXTURES / "signer.key"),
                    "--certificates", chain, "--long-term", "--time-stamp", "http://127.0.0.1:47811/stamp",
                    *extra, "--output", path]
            result = subprocess.run(call, capture_output=True, text=True)
            if result.returncode != 0:
                problems.append(f"telchar sign {name}: {result.stderr.strip()}")
                continue
            counts = stored(path, problems)
            reader = reader_of(path)
            start = DocumentSecurityStore.read_dss(reader).as_validation_context(
                {"trust_roots": [root], "allow_fetching": False})
            signature = reader.embedded_regular_signatures[0]
            try:
                status = validate_pdf_ltv_signature(
                    signature, kind, validation_context_kwargs={"trust_roots": [root], "allow_fetching": False},
                    bootstrap_validation_context=start)
                ok = status.bottom_line and status.trusted
                print(f"{name}: {kind.name} {'ok' if ok else 'NOT accepted'} ({status.summary()}); "
                      f"certificates, OCSP answers, lists stored: {counts}")
                if not ok:
                    problems.append(f"{name}: pyHanko does not accept it as {kind.name}")
            except Exception as e:  # pyHanko raises for signatures it does not accept
                problems.append(f"{name}: pyHanko: {e}")
        httpd.shutdown()
    for problem in problems:
        print(problem)
    print("long-term ok" if not problems else f"{len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
