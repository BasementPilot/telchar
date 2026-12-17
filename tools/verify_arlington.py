"""Checks the objects of PDF files against the Arlington PDF Model of the PDF
Association, a machine-readable description of the tables of ISO 32000, with
the build of veraPDF for it (development tool only).

    python -I tools/verify_arlington.py [--all] [<file.pdf>...]

Without files, the examples are used. `--all` also lists what is explained.
The checker is a preview by its own words, and the model is not the standard:
each message was looked up in ISO 32000-2, and EXPLAINED says why the file is
right where the model is not. Anything else is a failure, and so is an
explanation that no example needs any more.

Download: https://software.verapdf.org/releases/arlington/ (1.30.4 was used).
The variable ARLINGTON names the folder where it is installed, by default
target/arlington.
"""
import collections
import glob
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

FOLDER = os.environ.get("ARLINGTON", "target/arlington")
# Technical specifications that the examples use, and WTPDF for FENote.
EXTENSIONS = "ETSI_PAdES,ISO_TS_32001,ISO_TS_32003,ISO_TS_32004,WTPDF"
PASSWORDS = {"attachments-encrypted.pdf": "geheim", "encrypted.pdf": "user", "encrypted-gcm.pdf": "user",
             "signed-encrypted.pdf": "user"}
# The checker cannot open files for recipients without a password.
CLOSED = {"encrypted-recipients.pdf"}

# Pattern for rules, pattern for files, reason.
EXPLAINED = [
    (r"(AnnotWidget)?FieldBtn(Checkbox|Radio)-DA", r"",
     "12.7.4.3: DA is for fields with variable text, which these buttons do not have"),
    (r"AnnotWidget", r"templates-filled",
     "12.7.4.3: DA of a widget of a field with several; only written where it differs from the field"),
    (r"FontDescriptorType3-FontName-Name", r"",
     "Table 110: Name is optional, so there is nothing that FontName could be equal to"),
    (r"DocInfo-(Title|Author)", r"presentation|articles",
     "Table 162: the information of an article thread, not that of the document"),
    (r"SignatureReferenceDocMDP-DigestMethod", r"signed",
     "Table 256 requires it; its deprecation (pdf-issues 117) is not in Errata Collection 3"),
    (r"VRI-(TU|TS)-(Date|Stream)", r"signed-rules",
     "12.8.4.4 permits both the time and the time-stamp, other than PAdES"),
    (r"CertSeedValue-SignaturePolicyHashAlgorithm-Name", r"signed-rules",
     "Table 238: a hash function; the model lists the values of SubFilter instead"),
    (r"AnnotPoly(gon|Line)-Path-Array", r"annotation-options",
     "Table 181: Vertices is ignored, not forbidden, if there is a Path"),
    (r"AnnotText-Name-Name", r"annotation-options", "Table 175: other names of icons are permitted"),
    (r"Navigator-(ID|SWF|Resources|APIVersion)", r"collection",
     "Table 160 does not have these entries, they are from an extension by Adobe"),
    (r"EncryptionStandard-(O|U|P|OE|UE|Perms)", r"edited",
     "Table 274: the method that a requirement describes, without entries that belong to a password"),
    (r"(EncryptionStandard|CryptFilter)-Length(-Integer)?", r"edited|encrypted",
     "Table 25: 32 bytes with AESV3; the entry of Table 20 is there because Acrobat needs it (ADR 0006)"),
    (r"EncryptionStandard-[OU]-StringByte", r"encrypted-gcm", "ISO/TS 32003: revision 7, unknown to the model"),
    (r"(AF)?EmbeddedFileParameter-CheckSum-StringByte", r"attachments-encrypted",
     "the checker measures the encrypted string; the same file without encryption has no message"),
    (r"ISO_DevExtensions-.*|ActionURI-URI|CIDSystemInfo-(Ordering|Registry)", r"encrypted-gcm",
     "the checker does not decrypt strings with AES-GCM"),
    (r"Metadata-DecodeParms-Dictionary", r"encrypted",
     "Table 14: the parameters of a Crypt filter in an array, as in the example of 7.6.6"),
    (r"XRefStream-Encrypt-Dictionary", r"encrypted",
     "7.5.8.2 permits references for entries that are not in Table 17"),
    (r"ArrayOf(NamesInPtDataEntry-Name|XPTSValuesEntry)", r"measure",
     "Table 272 permits names of one's own, with values of any type"),
    (r"HalftoneType1-TransferFunction", r"print-control",
     "Table 128: only required for components that are not primary; these are cyan, magenta, yellow and black"),
    (r"GraphicsStateParameter-TR", r"print-control",
     "deprecated, not forbidden; the example shows it on purpose (ADR 0023)"),
    (r"DictionaryOfDictionariesEntry", r"structure",
     "14.13.5: the property list of an AF tag is an array of file specifications"),
]


def run(files, password=None):
    """The messages of files: name, rule, context, text."""
    jar = glob.glob(os.path.join(FOLDER, "bin", "cli-arlington-*.jar"))
    if not jar:
        sys.exit(f"no veraPDF for the Arlington model in {FOLDER}, see the first lines of this file")
    command = ["java", "-Xmx2g", "-jar", jar[0], "-e", EXTENSIONS, "--maxfailuresdisplayed", "1000"]
    command += (["--password", password] if password else []) + files
    result = subprocess.run(command, capture_output=True, timeout=900)
    jobs = list(ET.fromstring(result.stdout).iter("job"))
    assert len(jobs) == len(files), result.stderr.decode("utf-8", "replace")[-2000:]
    for job in jobs:
        name = os.path.basename(job.findtext("item/name").replace("\\", "/"))
        report = job.find("arlingtonReport")
        if report is None:
            yield name, "not checked", "", " ".join("".join(job.itertext()).split())[:300]
            continue
        yield name, None, report.get("profileName"), ""
        for rule in report.iter("rule"):
            for check in rule.findall("check"):
                yield name, rule.get("clause"), check.findtext("context") or "", check.findtext("errorMessage") or ""


def main():
    arguments = [a for a in sys.argv[1:] if a != "--all"]
    show = "--all" in sys.argv[1:]
    files = arguments or sorted(glob.glob("examples/output/*.pdf"))
    files = [f for f in files if os.path.basename(f) not in CLOSED]
    plain = [f for f in files if os.path.basename(f) not in PASSWORDS]
    found = list(run(plain)) if plain else []
    for file in files:
        if file not in plain:
            found += run([file], PASSWORDS[os.path.basename(file)])

    checked, used, failures = 0, collections.Counter(), 0
    for name, rule, context, text in found:
        if rule is None:
            checked += 1
            continue
        match = next((i for i, (rules, names, _) in enumerate(EXPLAINED)
                      if re.fullmatch(rules, rule) and re.search(names, name)), None)
        if match is None:
            failures += 1
            print(f"FAIL {name}: {rule}: {text}\n     {context[-200:]}")
        else:
            used[match] += 1
            if show:
                print(f"     {name}: {rule}: {EXPLAINED[match][2]}")
    if not arguments:
        for i, (rules, names, _) in enumerate(EXPLAINED):
            if not used[i]:
                failures += 1
                print(f"FAIL the explanation for {rules} in {names or 'all files'} is not needed any more")
    print(f"{checked} files checked, {sum(used.values())} messages explained, {failures} failures")
    if failures:
        sys.exit(1)
    print("arlington ok")


if __name__ == "__main__":
    main()
