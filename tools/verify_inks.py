"""Compares the conversion of RGB colours to inks with LittleCMS.

    cargo build -p telchar-document --example ink_samples
    python -I tools/verify_inks.py [<press.icc>...]

Without profiles, the one of the tests and all for CMYK in spec/print/icc are
used, for each of them with sRGB and, with spec/, another RGB profile. Also
checks examples/output/inks.pdf with the program target/debug/telchar.
Needs Pillow (with LittleCMS), NumPy and pypdf; nothing of it is used by Telchar
itself.
"""

import os
import pathlib
import subprocess
import sys
import tempfile

import numpy as np
import pypdf
from PIL import Image, ImageCms

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = ".exe" * (os.name == "nt")
PROGRAM = str(ROOT / "target/debug/examples/ink_samples") + EXE
TELCHAR = str(ROOT / "target/debug/telchar") + EXE
MEAN, LARGEST = 0.02, 1
# LittleCMS rounds the curves of other profiles to 16 bits, which is much for dark
# colours. Telchar does not. With the same rounding, the limits above hold.
ROUNDED = 0.05, 4
INTENTS = ["Perceptual", "RelativeColorimetric", "Saturation", "AbsoluteColorimetric"]
NO_OPTIMIZE, COMPENSATION = 0x0100, 0x2000


def colors(random, size=300):
    samples = random.integers(0, 256, (size, size, 3), dtype=np.uint8)
    ends = random.integers(0, 2, samples.shape, dtype=np.uint8) * 255
    samples = np.where(random.random(samples.shape) < 0.25, ends, samples).astype(np.uint8)
    # Grays and dark colours show faults of the black point.
    samples[:20] = np.arange(20 * size).reshape(20, size, 1) % 256
    samples[20:60] //= 8
    return samples


def srgb_profile(folder):
    path = folder / "srgb.icc"
    path.write_bytes(ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes())
    return path


def example():
    """The colours and images of the example, read with pypdf."""
    path = ROOT / "examples/output/inks.pdf"
    messages = subprocess.run([TELCHAR, "pdfx", path], capture_output=True, text=True).stdout.strip()
    assert messages.startswith("no problems found"), messages
    page = pypdf.PdfReader(path).pages[0]
    press = str(ROOT / "tests/fixtures/icc/TelcharTestCMYK.icc")
    srgb = ImageCms.createProfile("sRGB")
    flags = NO_OPTIMIZE | COMPENSATION
    transforms = [ImageCms.buildTransform(srgb, press, "RGB", "CMYK", intent, flags) for intent in (1, 0)]
    for name, transform in enumerate(transforms):
        images = list(page["/Resources"]["/XObject"].values())
        for index, file in enumerate(("rgb8.png", "rgba8.png")):
            image = images[2 * name + index].get_object()
            source = Image.open(ROOT / "tests/fixtures/images" / file)
            assert image["/ColorSpace"] == "/DeviceCMYK" and (image["/Width"], image["/Height"]) == source.size
            own = np.frombuffer(image.get_data(), np.uint8).astype(int)
            expected = np.asarray(ImageCms.applyTransform(source.convert("RGB"), transform)).astype(int)
            assert np.abs(own - expected.ravel()).max() <= 1, file
            if source.mode == "RGBA":
                assert image["/SMask"].get_data() == source.getchannel("A").tobytes()
    content = page.get_contents().get_data().decode("latin-1").split("\n")
    colors = [[float(v) for v in line.split()[:4]] for line in content if line.endswith(" k")]
    # Three rows of eight colours, and that of the text, in three columns.
    assert len(colors) == 75, len(colors)
    for column, transform in enumerate(transforms):
        for step in range(8):
            rgb = np.round(np.array([step / 7] * 3) * 255).astype(np.uint8)
            expected = ImageCms.applyTransform(Image.fromarray(rgb.reshape(1, 1, 3)), transform).getpixel((0, 0))
            own = [v * 255 for v in colors[25 * column + 3 * step]]
            assert max(abs(a - b) for a, b in zip(own, expected)) <= 1, (own, expected)
    for step in range(8):
        c, m, y, k = colors[50 + 3 * step]
        assert c == m == y == 0 and (k > 0 or step == 7)
    print("example ok")


def main():
    presses = [pathlib.Path(p) for p in sys.argv[1:]]
    local = sorted((ROOT / "spec/print/icc").glob("*.ic[cm]"))
    space = lambda path: path.read_bytes()[16:20]
    if not presses:
        presses = [ROOT / "tests/fixtures/icc/TelcharTestCMYK.icc", *[p for p in local if space(p) == b"CMYK"]]
    random = np.random.default_rng(2)
    compared = failures = 0
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        given, out = folder / "in.raw", folder / "out.raw"
        # With "-", Telchar uses its own profile of sRGB.
        sources = [(None, srgb_profile(folder))]
        # Other RGB profiles are those of the system, if it has some.
        system = pathlib.Path(os.environ.get("WINDIR", "/none")) / "System32/spool/drivers/color"
        found = [p for p in [*local, *sorted(system.glob("*.ic[cm]"))] if space(p) == b"RGB "]
        sources += [(p, p) for p in found if b"wcs" not in p.name.lower().encode()][:3]
        for press in presses:
            for own, rgb in sources:
                for number, intent in enumerate(INTENTS):
                    for compensates in (True, False):
                        version = max(p.read_bytes()[8] for p in (press, rgb))
                        # LittleCMS always compensates with these intents if a
                        # profile has version 4, and never with the last one.
                        if not compensates and number in (0, 2) and version >= 4 or compensates and number == 3:
                            continue
                        samples = colors(random)
                        flags = NO_OPTIMIZE | COMPENSATION * compensates
                        transform = ImageCms.buildTransform(str(rgb), str(press), "RGB", "CMYK", number, flags)
                        expected = np.asarray(ImageCms.applyTransform(Image.fromarray(samples, "RGB"), transform))
                        given.write_bytes(samples.tobytes())
                        command = [PROGRAM, press, own or "-", str(number), str(int(compensates)), "300", given, out]
                        subprocess.run(command, check=True)
                        result = np.frombuffer(out.read_bytes(), np.uint8).reshape(expected.shape)
                        difference = np.abs(result.astype(int) - expected)
                        compared += 1
                        mean, largest = difference.mean(), difference.max()
                        limits = ROUNDED if own else (MEAN, LARGEST)
                        is_right = mean < limits[0] and largest <= limits[1]
                        failures += not is_right
                        at = np.unravel_index(difference.argmax(), difference.shape)[:2]
                        print(
                            f"{'ok  ' if is_right else 'FAIL'} {own.name if own else 'sRGB'} to {press.name} {intent}"
                            f"{', compensated' if compensates else ''}: mean {mean:.3f}, largest {largest} for "
                            f"{samples[at].tolist()}: {result[at].tolist()}, {expected[at].tolist()}"
                        )
    print(f"{compared} images compared with LittleCMS {ImageCms.core.littlecms_version}, {failures} failures")
    if not sys.argv[1:]:
        example()
    if failures or not compared:
        sys.exit(1)
    print("inks ok")


if __name__ == "__main__":
    main()
