"""Makes crates/telchar-filters/src/brotli_dictionary.bin and the Brotli files
in tests/fixtures/brotli/ (development tool).

    python -I tools/make_brotli_data.py [--check]

Needs Node.js, whose module zlib has the Brotli library (a version with the
correction of CVE-2026-111497, see ADR 0054). The dictionary is that of
RFC 7932, appendix A. It is read from the library: streams that this program
writes bit by bit copy each word of it. With --check, the same is done for all
transformations of words (appendix B), and target/debug/examples/brotli
(cargo build -p telchar-filters --examples) has to give the same bytes, also for
many random data in all qualities and window sizes.
"""
import pathlib
import random
import struct
import subprocess
import sys
import tempfile
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
DICTIONARY = ROOT / "crates/telchar-filters/src/brotli_dictionary.bin"
FIXTURES = ROOT / "tests/fixtures/brotli"
# How many bits the number of a word has, by its length.
WORD_BITS = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5]
COPY = [(2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 1), (12, 1), (14, 2), (18, 2), (22, 3)]


def node(script, data):
    result = subprocess.run(["node", "-e", script], input=data, capture_output=True, check=False)
    if result.returncode:
        sys.exit(result.stderr.decode())
    return result.stdout


READ = "const z=require('zlib');let c=[];process.stdin.on('data',d=>c.push(d)).on('end',()=>{let b=Buffer.concat(c);"


def unpack_all(streams):
    """Decodes many streams at once; None for those with an error."""
    data = b"".join(struct.pack("<I", len(s)) + s for s in streams)
    out = node(READ + "for(let i=0;i<b.length;){let n=b.readUInt32LE(i);let h=Buffer.alloc(4),r;"
               "try{r=z.brotliDecompressSync(b.subarray(i+4,i+4+n));h.writeUInt32LE(r.length)}"
               "catch(e){r=Buffer.alloc(0);h.writeUInt32LE(0xFFFFFFFF)}"
               "process.stdout.write(h);process.stdout.write(r);i+=4+n}})", data)
    found, at = [], 0
    while at < len(out):
        size = struct.unpack_from("<I", out, at)[0]
        at += 4
        if size == 0xFFFFFFFF:
            found.append(None)
            continue
        found.append(out[at:at + size])
        at += size
    return found


def pack_all(jobs):
    """Compresses (data, quality, window, mode)."""
    data = b"".join(struct.pack("<IBBB", len(d), q, w, m) + d for d, q, w, m in jobs)
    out = node(READ + "const k=z.constants;for(let i=0;i<b.length;){let n=b.readUInt32LE(i);"
               "let r=z.brotliCompressSync(b.subarray(i+7,i+7+n),{params:{[k.BROTLI_PARAM_QUALITY]:b[i+4],"
               "[k.BROTLI_PARAM_LGWIN]:b[i+5],[k.BROTLI_PARAM_MODE]:b[i+6]}});"
               "let h=Buffer.alloc(4);h.writeUInt32LE(r.length);process.stdout.write(h);process.stdout.write(r);i+=7+n}})",
               data)
    found, at = [], 0
    while at < len(out):
        size = struct.unpack_from("<I", out, at)[0]
        found.append(out[at + 4:at + 4 + size])
        at += 4 + size
    return found


class Bits:
    """Writes numbers, the lowest bit first."""

    def __init__(self):
        self.value, self.count = 0, 0

    def add(self, value, count):
        self.value |= value << self.count
        self.count += count

    def data(self):
        return self.value.to_bytes((self.count + 7) // 8, "little")


def word(length, number, size):
    """A stream with one word of the dictionary; `size` is how many bytes it gives."""
    bits = Bits()
    bits.add(0, 1)  # a window of 16 bits
    bits.add(1, 1)  # the last meta-block
    bits.add(0, 1)  # not empty
    bits.add(0, 2)  # four nibbles
    bits.add(size - 1, 16)
    bits.add(0, 3)  # one block type of each kind
    bits.add(0, 6)  # no postfix, no direct distances
    bits.add(0, 2)  # the context mode
    bits.add(0, 2)  # one tree for literals, one for distances
    code = max(i for i, (base, _) in enumerate(COPY) if base <= length)
    # Insert nothing, and copy with a distance.
    command = 128 + code if code < 8 else 192 + code - 8
    distance = number + 1  # the furthest distance is 0 at the beginning
    half = distance + 3
    extra = half.bit_length() - 2
    high = (half >> extra) & 1
    symbol = 16 + 2 * (extra - 1) + high
    for value, size_of in ((0, 8), (command, 10), (symbol, 6)):
        bits.add(1, 2)  # a simple code
        bits.add(0, 2)  # of one symbol
        bits.add(value, size_of)
    bits.add(length - COPY[code][0], COPY[code][1])
    bits.add(half - ((2 + high) << extra), extra)
    return bits.data()


def contexts(mode):
    """A stream in which each pair of bytes is followed by the number of its
    context (7.1): each context has a code of its own with only that symbol."""
    bits = Bits()
    parts = []
    bits.add(0, 1)
    for last in range(256):
        for before in range(256):
            # A stored meta-block of two bytes.
            bits.add(0, 3)
            bits.add(1, 16)
            bits.add(1, 1)
            bits.add(0, -bits.count % 8)
            bits.add(before | last << 8, 16)
            # A meta-block of one literal.
            bits.add(0, 3)
            bits.add(0, 16)
            bits.add(0, 1)
            bits.add(0, 3 + 6)
            bits.add(mode, 2)
            # 64 codes: a one, and five bits.
            bits.add(1 | 5 << 1 | 31 << 4, 9)
            bits.add(0, 1)
            # Codes of six bits for all of them: only this length occurs.
            bits.add(0, 2)
            for length in (1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15):
                bits.add(2 if length == 6 else 0, 2)
            for number in range(64):
                bits.add(int(f"{number:06b}"[::-1], 2), 6)
            bits.add(0, 1)
            bits.add(0, 1)
            for symbol, size in [(number, 8) for number in range(64)] + [(8, 10), (0, 6)]:
                bits.add(1, 4)
                bits.add(symbol, size)
            whole = bits.count // 8
            parts.append((bits.value & ((1 << whole * 8) - 1)).to_bytes(whole, "little"))
            bits.value >>= whole * 8
            bits.count -= whole * 8
    bits.add(3, 2)
    return b"".join(parts) + bits.data()


def all_words(transformation):
    """Streams for the words of all lengths with a transformation. How long the
    result is, is not known: all sizes are tried, and only the right one works."""
    return [(length, number + (transformation << bits))
            for length, bits in enumerate(WORD_BITS) if bits for number in range(1 << bits)]


def dictionary():
    words = all_words(0)
    found = unpack_all([word(length, number, length) for length, number in words])
    data = b"".join(found)
    assert len(data) == 122784 and zlib.crc32(data) == 0x5136CB04, "this is not the dictionary of RFC 7932"
    DICTIONARY.write_bytes(data)
    print(DICTIONARY, len(data))


def samples():
    rng = random.Random(7)
    text = " ".join(rng.choice(["time", "down", "life", "left", "the", "Franconia", "of", "Straße", "<div class=\""])
                    for _ in range(3000)).encode()
    binary = bytes(rng.randrange(256) for _ in range(3000))
    waves = bytes((i * i >> 7) & 0xFF for i in range(20000))
    return {"text": text, "binary": binary + waves + binary, "empty": b"", "zeros": bytes(70000), "short": b"Hello"}


def fixtures():
    FIXTURES.mkdir(parents=True, exist_ok=True)
    found = samples()
    jobs = {"text": (11, 22, 1), "binary": (9, 16, 0), "empty": (11, 22, 0), "zeros": (5, 10, 0), "short": (11, 24, 1)}
    packed = pack_all([(found[name], *jobs[name]) for name in jobs])
    for name, data in zip(jobs, packed):
        (FIXTURES / f"{name}.br").write_bytes(data)
        print(name, len(found[name]), zlib.crc32(found[name]), len(data))


def ours(streams):
    exe = next(p for p in (ROOT / "target/debug/examples").glob("brotli*") if p.suffix in ("", ".exe"))
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / "streams"
        path.write_bytes(b"".join(struct.pack("<I", len(s)) + s for s in streams))
        out = subprocess.run([str(exe), str(path)], capture_output=True, check=True).stdout
    found, at = [], 0
    while at < len(out):
        size = struct.unpack_from("<I", out, at)[0]
        at += 4
        found.append(None if size == 0xFFFFFFFF else out[at:at + size])
        at += 0 if size == 0xFFFFFFFF else size
    return found


def check():
    rng = random.Random(3)
    good = True

    def both(name, streams, wanted=None):
        nonlocal good
        mine, library = ours(streams), wanted or unpack_all(streams)
        wrong = [i for i, (a, b) in enumerate(zip(mine, library, strict=True)) if a != b]
        good &= not wrong
        print(f"{name}: {len(streams)} streams, {sum(v is not None for v in library)} sound, {len(wrong)} different",
              [(len(streams[i]), mine[i] and len(mine[i]), library[i] and len(library[i])) for i in wrong[:5]])

    # Every transformation, with some words and all sizes that are possible.
    streams = []
    for transformation in range(122):
        for length in (4, 5, 9, 24):
            bits = WORD_BITS[length]
            for number in rng.sample(range(1 << bits), 4):
                streams += [word(length, number + (transformation << bits), size) for size in range(1, length + 14)]
    both("transformations", streams)
    both("contexts", [contexts(mode) for mode in range(4)])
    jobs = []
    for data in samples().values():
        for quality in range(12):
            for window in (10, 14, 17, 18, 22, 24):
                for mode in (0, 1, 2):
                    jobs.append((data[:rng.choice([5000, 70000])], quality, window, mode))
    for path in list(ROOT.glob("*.md")) + list(ROOT.glob("tests/fixtures/fonts/*.ttf")):
        jobs += [(path.read_bytes()[:400000], quality, 22, mode) for quality in (5, 9, 11) for mode in (0, 1, 2)]
    packed = pack_all(jobs)
    both("compressed data", packed, [job[0] for job in jobs])
    damaged = []
    for _ in range(6000):
        stream = bytearray(rng.choice(packed)[:3000])
        for _ in range(rng.randrange(1, 4)):
            stream[rng.randrange(min(len(stream), rng.choice([8, 40, 3000])))] = rng.randrange(256)
        damaged.append(bytes(stream))
    both("damaged data", damaged)
    return good


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        sys.exit(0 if check() else 1)
    dictionary()
    fixtures()
