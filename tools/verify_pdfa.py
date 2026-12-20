"""Compares the checks of PDF/A and PDF/UA with veraPDF (development tool
only).

    python -I tools/verify_pdfa.py [<file.pdf>...]

1. The examples pdfa3.pdf and pdfa4.pdf follow what they claim, for both.
2. The files with faults that the tests `pdfa` and `pdfua1` of telchar-document
   make have messages about the same groups of rules (fonts, colour, metadata,
   ...).
3. The same is true for every example and the given files, measured by the
   levels 2u, 3u and 4 and by PDF/UA-1, whatever they claim. For PDF/UA-2 it is
   compared whether there are messages at all.

EXPLAINED lists the differences with their reasons; anything else is a failure.
veraPDF (https://verapdf.org, 1.30.4 was used) is looked for in the variable
VERAPDF, by default ~/verapdf/verapdf.bat or the program on the path. Build
telchar-cli before.
"""
import glob
import os
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor

TOOL = os.path.abspath("target/debug/telchar" + (".exe" if os.name == "nt" else ""))
HOME = os.path.expanduser("~/verapdf/verapdf.bat")
VERAPDF = os.environ.get("VERAPDF") or (HOME if os.path.exists(HOME) else shutil.which("verapdf"))

# How many programs run at the same time.
PARALLEL = min(8, (os.cpu_count() or 2) // 2 or 1)

# The clauses of the rules of veraPDF, longest first, and our groups.
PART_3 = {
    "6.1": "file structure", "6.1.10": "images", "6.1.12": "signatures", "6.1.13": "limits", "6.2.2": "graphics",
    "6.2.3": "output intent", "6.2.4": "colour", "6.2.5": "graphics", "6.2.6": "graphics", "6.2.8": "images",
    "6.2.9": "graphics", "6.2.10-1": "graphics", "6.2.10-2": "transparency", "6.2.11": "fonts", "6.3": "annotations",
    "6.4": "forms", "6.4.3": "signatures", "6.5": "actions", "6.6.2": "metadata", "6.6.4": "identification",
    "6.8": "embedded files", "6.9": "layers", "6.10": "actions", "6.11": "actions",
}
PART_4 = {
    "6.1": "file structure", "6.1.3-4": "metadata", "6.1.3-5": "metadata", "6.1.9": "images", "6.1.11": "signatures",
    "6.2.2": "graphics", "6.2.3": "output intent", "6.2.4": "colour", "6.2.5": "graphics", "6.2.7": "images",
    "6.2.8": "graphics", "6.2.9-1": "graphics", "6.2.9-2": "transparency", "6.2.10": "fonts", "6.2.10.8": "text",
    "6.3": "annotations", "6.4": "forms", "6.6": "actions", "6.7.2": "metadata", "6.7.3": "identification",
    "6.9": "embedded files", "6.10": "layers", "6.11": "actions", "6.12": "actions",
}
UA_1 = {
    "5": "identification", "6.1": "document", "6.2": "document", "7.1-1": "content", "7.1-2": "content",
    "7.1-3": "content", "7.1-4": "document", "7.1-5": "structure", "7.1-6": "structure", "7.1-7": "structure",
    "7.1-8": "identification", "7.1-9": "document", "7.1-10": "document", "7.1-11": "structure",
    "7.1-12": "structure", "7.2": "structure", "7.3": "descriptions", "7.4": "headings", "7.5": "tables",
    "7.7": "descriptions", "7.9": "structure", "7.10": "layers", "7.11": "embedded files", "7.15": "forms",
    "7.16": "encryption", "7.18": "annotations", "7.18.1-2": "descriptions", "7.18.1-3": "descriptions",
    "7.18.4-2": "structure", "7.18.5-2": "descriptions", "7.18.6.2": "media", "7.20": "content", "7.21": "fonts",
    **{f"7.2-{n}": "tables" for n in [*range(3, 17), *range(36, 40), 41, 42, 43]},
    **{f"7.2-{n}": "language" for n in [2, *range(21, 26), *range(29, 35)]},
}

# Who has the message, pattern for it, pattern for files, reason.
EXPLAINED = [
    ("ours", r"images: .* BitsPerComponent of an image is not valid", r"",
     "an image mask with two bits: veraPDF only looks at masks of other images, though its rule names all"),
    ("ours", r"colour: .* a colour space cannot be read", r"", "a damaged colour space"),
    ("vera", r"6\.2\.2-3 .* resource\(s\) C ", r"", "the same damaged colour space, which counts as missing"),
    ("ours", r"graphics: .* is not in the resources", r"", "the rule of PDF/A-4; PDF/A-3 needs resources, too"),
    ("ours", r"(graphics|text): object \d+ 0 R: ", r"",
     "an object that no page uses: veraPDF follows references from the catalog in a fixed way"),
    ("vera", r"7\.1-3 ", r"^no-parent-ua1", "an element without parent, whose content counts as not tagged then"),
    ("ours", r"tables: .* header cells have no Scope", r"^scope-after-ua1",
     "a data cell before the header cell: veraPDF only looks at header cells before it, though its rule names all"),
]


def group(level, rule):
    table = UA_1 if level == "ua1" else PART_3 if level[0] in "23" else PART_4
    matches = [key for key in table if rule == key or rule.startswith((key + ".", key + "-"))]
    return table[max(matches, key=len)] if matches else "?"


def vera(level, files):
    """The failed rules with a message for each file."""
    def report(names):
        command = [VERAPDF, "-f", level, "--maxfailuresdisplayed", "1", *names]
        return ET.fromstring(subprocess.run(command, capture_output=True).stdout.decode("utf-8", "replace"))

    out = {}
    names = [os.path.abspath(f) for f in files]
    with ThreadPoolExecutor(PARALLEL) as pool:
        reports = list(pool.map(report, (names[start:start + 20] for start in range(0, len(names), 20))))
    for root in reports:
        for job in root.iter("job"):
            name, report = os.path.abspath(job.find("item/name").text), job.find("validationReport")
            if report is None:
                continue
            out[name] = {}
            for rule in report.iter("rule"):
                if rule.get("status") == "failed":
                    message = rule.find("check/errorMessage")
                    out[name][f"{rule.get('clause')}-{rule.get('testNumber')}"] = \
                        message.text if message is not None and message.text else rule.findtext("description")
    return out


def ours(level, file):
    """The messages for a file, None if it cannot be opened."""
    command = [TOOL, "pdfua", file, "--part", level[2:]] if level[:2] == "ua" else [TOOL, "pdfa", file, "--level", level]
    result = subprocess.run(command, capture_output=True)
    lines = result.stdout.decode("utf-8").splitlines()
    if result.returncode == 0:
        return []
    if result.returncode == 1 and lines:
        return [line.removeprefix("PDF/A ").removeprefix("PDF/UA-1 ") for line in lines]
    return None


def explained(side, message, file, used):
    for i, (whose, pattern, names, _) in enumerate(EXPLAINED):
        if whose == side and re.search(names, file) and re.match(pattern, message):
            used.add(i)
            return True
    return False


def compare(level, files, used):
    """Prints differences, returns the numbers of files, clean files and failures."""
    checked = clean = failures = 0
    theirs = vera(level, files)
    with ThreadPoolExecutor(PARALLEL) as pool:
        own = list(pool.map(lambda file: ours(level, file), files))
    for file, messages in zip(files, own):
        name = os.path.basename(file)
        rules = theirs.get(os.path.abspath(file))
        if rules is None or messages is None:
            # Encrypted files that need a password, and files that are no PDF.
            if (rules is None) != (messages is None):
                print(f"     {name}: only {'veraPDF' if messages is None else 'Telchar'} can read this file")
            continue
        checked += 1
        clean += not rules and not messages
        if level == "ua2":
            found = [] if bool(rules) == bool(messages) else [str(rules or messages)]
        else:
            in_vera = {group(level, rule) for rule in rules}
            in_ours = {m.split(":")[0] for m in messages}
            found = [f"only veraPDF: {rule} {text}" for rule, text in rules.items()
                     if group(level, rule) not in in_ours and not explained("vera", f"{rule} {text}", name, used)]
            found += [f"only Telchar: {m}" for m in messages
                      if m.split(":")[0] not in in_vera and not explained("ours", m, name, used)]
        if found:
            failures += 1
            print(f"FAIL {name} as {level}:")
            print("\n".join(f"     {line[:300]}" for line in found[:8]))
    return checked, clean, failures


def main():
    if not VERAPDF:
        sys.exit("veraPDF was not found; set the variable VERAPDF")
    failures, used = 0, set()

    for file, levels in (("pdfa3.pdf", ["3b", "3u", "ua1"]), ("pdfa4.pdf", ["4f", "ua2"])):
        path = f"examples/output/{file}"
        for level in levels:
            for who, messages in (("veraPDF", vera(level, [path]).get(os.path.abspath(path))), ("we", ours(level, path))):
                if messages is None or len(messages) > 0:
                    failures += 1
                    print(f"FAIL {file} does not follow {level}, {who} say: {messages}")

    with tempfile.TemporaryDirectory() as folder:
        subprocess.run(["cargo", "test", "-q", "-p", "telchar-document", "--test", "pdfa",
                        "--test", "pdfua", "--test", "pdfua1", "--test", "pdfa_convert", "--test", "pdfa_fonts"],
                       check=True, env={**os.environ, "PDFA_CASES": folder, "PDFUA_CASES": folder}, capture_output=True)
        total = clean = 0
        for level in ("2b", "2u", "3b", "3u", "4", "4e", "4f", "ua1"):
            files = sorted(glob.glob(f"{folder}/*-{level}.pdf"))
            assert files, f"the test made no files for {level}"
            result = compare(level, files, used)
            total, clean, failures = total + result[0], clean + result[1], failures + result[2]
        print(f"{total} files of the tests, {clean} of them without faults")

    examples = sorted(glob.glob("examples/output/*.pdf"))
    for level in ("2u", "3u", "4", "ua1", "ua2"):
        checked, clean, failed = compare(level, examples + sys.argv[1:], used)
        failures += failed
        print(f"{checked} files as {level}, {clean} of them follow it")
    for i, (_, pattern, _, _) in enumerate(EXPLAINED):
        if i not in used:
            failures += 1
            print(f"FAIL the explanation for {pattern} is not needed any more")
    if failures:
        sys.exit(f"{failures} failures")
    print("pdfa ok")


if __name__ == "__main__":
    main()
