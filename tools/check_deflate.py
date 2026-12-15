"""Checks Telchar's deflate output with the zlib reference decoder (development tool).

usage: TELCHAR_DEFLATE_OUT=<dir> cargo test -p telchar-filters --test zlib_interop
       python -I tools/check_deflate.py <dir>
"""
import os, sys, zlib

def main() -> int:
    out_dir = sys.argv[1]
    data_dir = os.path.join(os.path.dirname(__file__), "..", "crates", "telchar-filters", "tests", "data")
    bad = 0
    for f in sorted(os.listdir(out_dir)):
        name = f.split(".")[0]
        raw = bytes(200000) if name == "zeros" else open(os.path.join(data_dir, name + ".raw"), "rb").read()
        got = zlib.decompress(open(os.path.join(out_dir, f), "rb").read())
        ok = got == raw
        bad += not ok
        print(("ok  " if ok else "FAIL"), f)
    return 1 if bad else 0

if __name__ == "__main__":
    sys.exit(main())
