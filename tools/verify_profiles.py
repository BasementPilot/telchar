"""Compares how crate telchar-render converts colours with ICC profiles with
LittleCMS.

    cargo build -p telchar-cli
    python -I tools/verify_profiles.py [<profile.icc>...]

Without profiles, the one of the tests and all in spec/print/icc are used.
For each of them and each rendering intent, files with images of random
colours are drawn, one pixel for each sample. Images with many samples are
converted in another way than others, so both kinds are compared. The
variable `TELCHAR` names another program than target/debug/telchar. Needs
Pillow (with LittleCMS) and NumPy; nothing of it is used by Telchar itself.
"""

import os
import pathlib
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image, ImageCms

ROOT = pathlib.Path(__file__).resolve().parent.parent
PROGRAM = os.path.abspath(os.environ.get("TELCHAR", ROOT / "target/debug/telchar")) + ".exe" * (os.name == "nt")
# The limits: the mean difference of all samples, and the largest one.
MEAN, LARGEST = 0.1, 2
INTENTS = ["Perceptual", "RelativeColorimetric", "Saturation", "AbsoluteColorimetric"]
# Without NOOPTIMIZE, LittleCMS uses a coarse table of its own.
NO_OPTIMIZE, COMPENSATION = 0x0100, 0x2000
MODES = {"GRAY": ("L", 1), "RGB ": ("RGB", 3), "CMYK": ("CMYK", 4)}


def pdf(profile, samples, intent, compensates):
    """A page with one image; the size is that of the samples."""
    height, width, count = samples.shape
    content = f"/G gs {width} 0 0 {height} 0 0 cm /I Do".encode()
    compensation = "ON" if compensates else "OFF"
    streams = {
        4: ("", content),
        5: (
            f"/Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 "
            f"/ColorSpace [/ICCBased 6 0 R] /Intent /{intent}",
            samples.tobytes(),
        ),
        6: (f"/N {count}", profile),
    }
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents 4 0 R /Resources << "
        f"/XObject << /I 5 0 R >> /ExtGState << /G << /UseBlackPtComp /{compensation} >> >> >> >>".encode(),
    }
    for number, (entries, data) in streams.items():
        objects[number] = f"<< {entries} /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"
    out = bytearray(b"%PDF-2.0\n%\xe2\xe3\xcf\xd3\n")
    places = []
    for number in sorted(objects):
        places.append(len(out))
        out += f"{number} 0 obj\n".encode() + objects[number] + b"\nendobj\n"
    start = len(out)
    out += f"xref\n0 {len(places) + 1}\n0000000000 65535 f \n".encode()
    out += b"".join(f"{at:010} 00000 n \n".encode() for at in places)
    out += f"trailer\n<< /Size {len(places) + 1} /Root 1 0 R /ID [<00><00>] >>\nstartxref\n{start}\n%%EOF\n".encode()
    return bytes(out)


def colors(random, size, count):
    """Random samples; a quarter of them are at the ends."""
    samples = random.integers(0, 256, (size, size, count), dtype=np.uint8)
    ends = random.integers(0, 2, samples.shape, dtype=np.uint8) * 255
    return np.where(random.random(samples.shape) < 0.25, ends, samples).astype(np.uint8)


def main():
    paths = [pathlib.Path(p) for p in sys.argv[1:]]
    if not paths:
        paths = [ROOT / "tests/fixtures/icc/TelcharTestCMYK.icc", *sorted((ROOT / "spec/print/icc").glob("*.ic[cm]"))]
    random = np.random.default_rng(1)
    srgb = ImageCms.createProfile("sRGB")
    compared = failures = 0
    with tempfile.TemporaryDirectory() as folder:
        source, target = pathlib.Path(folder) / "in.pdf", pathlib.Path(folder) / "out.png"
        for path in paths:
            data = path.read_bytes()
            if data[16:20].decode("latin-1") not in MODES:
                print(f"left out: {path.name}")
                continue
            mode, count = MODES[data[16:20].decode()]
            profile = ImageCms.ImageCmsProfile(str(path))
            for number, intent in enumerate(INTENTS):
                for compensates in (True, False):
                    # LittleCMS always compensates with these intents if one
                    # profile has version 4, such as its own one of sRGB.
                    if not compensates and number in (0, 2):
                        continue
                    flags = NO_OPTIMIZE | COMPENSATION * compensates
                    transform = ImageCms.buildTransform(profile, srgb, mode, "RGB", number, flags)
                    for size in (120, 300):
                        samples = colors(random, size, count)
                        picture = Image.fromarray(samples[:, :, 0] if count == 1 else samples, mode)
                        expected = np.asarray(ImageCms.applyTransform(picture, transform)).astype(int)
                        source.write_bytes(pdf(data, samples, intent, compensates))
                        command = [PROGRAM, "render", source, "--dpi", "72", "--output", target]
                        result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
                        if result.returncode or "not exact" in result.stdout:
                            failures += 1
                            print(f"FAIL {path.name}: {result.stderr}{result.stdout}")
                            continue
                        compared += 1
                        own = np.asarray(Image.open(target).convert("RGB")).astype(int)
                        difference = np.abs(own - expected)
                        mean, largest = difference.mean(), difference.max()
                        is_right = mean < MEAN and largest <= LARGEST
                        failures += not is_right
                        at = np.unravel_index(difference.argmax(), difference.shape)[:2]
                        print(
                            f"{'ok  ' if is_right else 'FAIL'} {path.name} {intent}"
                            f"{', compensated' if compensates else ''}, {size * size} samples: mean {mean:.3f}, "
                            f"largest {largest} for {samples[at].tolist()}: {own[at].tolist()}, {expected[at].tolist()}"
                        )
    print(f"{compared} images compared with LittleCMS {ImageCms.core.littlecms_version}, {failures} failures")
    if failures or not compared:
        sys.exit(1)
    print("profiles ok")


if __name__ == "__main__":
    main()
