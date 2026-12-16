"""Generates crates/telchar-document/src/cmaps.bin (development only).

usage: python -I tools/make_cmap_tables.py <cmap-resources> <mapping-resources-pdf>

The predefined CMaps of ISO 32000-2 Table 116 and the CMaps that lead from CIDs
to Unicode (9.10.2), from https://github.com/adobe-type-tools/cmap-resources
and https://github.com/adobe-type-tools/mapping-resources-pdf (BSD licence, see
crates/telchar-document/LICENSE-DATA.md).

The file has a part for each of the collections GB1, CNS1, Japan1, Korea1 and
KR: its length (four bytes) and a zlib stream. All numbers in the stream have 7
bits per byte, the most significant ones first; every byte but the last has
bit 7 set. A signed number n is 2n, or -2n - 1 if it is negative.

1. The number of runs of CIDs; for each, the distance from the end of the run
   before, the number of CIDs, and the number of UTF-16 units and the units for
   the first CID. The last unit counts up.
2. The number of CMaps; for each, the length of the name, the name, 1 for
   vertical writing, the number (from 1) of the CMap that it is based on or 0,
   the number of code space ranges with their length, first and last code, and
   twice (mappings, then notdef mappings) the number of ranges. A range has the
   length of the codes, the distance from the end of the range before it (or
   from 0 for another length), the number of codes, and the signed difference
   from the CID that would continue the range before.
"""
import os
import re
import sys
import zlib

NAMES = {
    "GB1": "GB-EUC-H GB-EUC-V GBpc-EUC-H GBpc-EUC-V GBK-EUC-H GBK-EUC-V GBKp-EUC-H GBKp-EUC-V GBK2K-H GBK2K-V "
           "UniGB-UCS2-H UniGB-UCS2-V UniGB-UTF16-H UniGB-UTF16-V",
    "CNS1": "B5pc-H B5pc-V HKscs-B5-H HKscs-B5-V ETen-B5-H ETen-B5-V ETenms-B5-H ETenms-B5-V CNS-EUC-H CNS-EUC-V "
            "UniCNS-UCS2-H UniCNS-UCS2-V UniCNS-UTF16-H UniCNS-UTF16-V",
    "Japan1": "83pv-RKSJ-H 90ms-RKSJ-H 90ms-RKSJ-V 90msp-RKSJ-H 90msp-RKSJ-V 90pv-RKSJ-H Add-RKSJ-H Add-RKSJ-V EUC-H "
              "EUC-V Ext-RKSJ-H Ext-RKSJ-V H V UniJIS-UCS2-H UniJIS-UCS2-V UniJIS-UCS2-HW-H UniJIS-UCS2-HW-V "
              "UniJIS-UTF16-H UniJIS-UTF16-V",
    "Korea1": "KSC-EUC-H KSC-EUC-V KSCms-UHC-H KSCms-UHC-V KSCms-UHC-HW-H KSCms-UHC-HW-V KSCpc-EUC-H UniKS-UCS2-H "
              "UniKS-UCS2-V UniKS-UTF16-H UniKS-UTF16-V",
    "KR": "",
}


def number(n):
    out = [n & 127]
    while n := n >> 7:
        out.append(n & 127 | 128)
    return bytes(reversed(out))


def signed(n):
    return number(2 * n if n >= 0 else -2 * n - 1)


def blocks(data, keyword, size):
    """The operands between begin<keyword> and end<keyword>."""
    for block in re.findall(rf"begin{keyword}\s(.*?)\send{keyword}", data, re.S):
        items = re.findall(r"<[0-9A-Fa-f]*>|\[[^\]]*\]|\d+", block)
        assert len(items) % size == 0
        yield from (items[i:i + size] for i in range(0, len(items), size))


def mappings(data, kind):
    ranges = [(first, last, int(cid)) for first, last, cid in blocks(data, f"{kind}range", 3)]
    ranges += [(code, code, int(cid)) for code, cid in blocks(data, f"{kind}char", 2)]
    ranges = sorted((len(first) // 2 - 1, int(first[1:-1], 16), int(last[1:-1], 16), cid) for first, last, cid in ranges)
    merged = []
    for length, first, last, cid in ranges:
        if merged:
            n, a, b, c = merged[-1]
            assert n != length or b < first, "overlapping ranges"
            follows = cid == c + b - a + 1 if kind == "cid" else cid == c
            if n == length and b + 1 == first and follows:
                merged[-1] = (n, a, last, c)
                continue
        merged.append((length, first, last, cid))
    return merged


def encode(ranges):
    out = number(len(ranges))
    at = (0, 0, 0)
    for length, first, last, cid in ranges:
        if at[0] != length:
            at = (length, 0, at[2])
        out += number(length) + number(first - at[1]) + number(last - first + 1) + signed(cid - at[2])
        at = (length, last + 1, cid + last - first + 1)
    return out


def unicode_runs(data):
    texts = {}

    def put(cid, text):
        texts[cid] = [int(text[i:i + 4], 16) for i in range(0, len(text), 4)]

    for code, text in blocks(data, "bfchar", 2):
        put(int(code[1:-1], 16), text[1:-1])
    for first, last, text in blocks(data, "bfrange", 3):
        first, last = int(first[1:-1], 16), int(last[1:-1], 16)
        if text.startswith("["):
            for cid, t in zip(range(first, last + 1), re.findall(r"<(.*?)>", text), strict=True):
                put(cid, t)
        else:
            for cid in range(first, last + 1):
                put(cid, text[1:-1])
                texts[cid][-1] += cid - first
    runs = []
    for cid, units in sorted(texts.items()):
        if runs and runs[-1][0] + runs[-1][1] == cid and runs[-1][2][:-1] == units[:-1] \
                and runs[-1][2][-1] + runs[-1][1] == units[-1]:
            runs[-1][1] += 1
        else:
            runs.append([cid, 1, units])
    out = number(len(runs))
    at = 0
    for cid, count, units in runs:
        out += number(cid - at) + number(count) + number(len(units)) + b"".join(map(number, units))
        at = cid + count
    print(len(texts), "CIDs with text,", end=" ")
    return out


def main():
    cmaps, unicode = sys.argv[1:]
    result = b""
    for collection, names in NAMES.items():
        names = names.split()
        folder = next(d for d in sorted(os.listdir(cmaps)) if d.startswith(f"Adobe-{collection}-"))
        print(folder, end=": ")
        with open(f"{unicode}/pdf2unicode/Adobe-{collection}-UCS2", encoding="latin-1") as f:
            out = unicode_runs(f.read())
        out += number(len(names))
        for name in names:
            with open(f"{cmaps}/{folder}/CMap/{name}", encoding="latin-1") as f:
                data = re.sub(r"%.*", "", f.read())
            parent = re.search(r"/(\S+)\s+usecmap", data)
            vertical = re.search(r"/WMode\s+(\d)", data)[1] == "1"
            assert vertical == name.endswith("V")
            out += number(len(name)) + name.encode() + number(vertical)
            out += number(names.index(parent[1]) + 1 if parent else 0)
            spaces = list(blocks(data, "codespacerange", 2))
            out += number(len(spaces))
            for first, last in spaces:
                out += number(len(first) // 2 - 1) + number(int(first[1:-1], 16)) + number(int(last[1:-1], 16))
            out += encode(mappings(data, "cid")) + encode(mappings(data, "notdef"))
        packed = zlib.compress(out, 9)
        print(len(names), "CMaps,", len(out), "->", len(packed))
        result += len(packed).to_bytes(4, "big") + packed
    with open("crates/telchar-document/src/cmaps.bin", "wb") as f:
        f.write(result)
    print(len(result), "bytes")


main()
