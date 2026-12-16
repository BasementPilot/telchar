"""Independent check of linearized files (development tool only).

Written from ISO 32000-2 Annex F, without any code of Telchar. The parameter
dictionary, both cross-reference sections and all hint tables are parsed here
from the bytes of the file; pypdf supplies the objects and their references.
MuPDF opens the beginning of the file alone, as a viewer would during a slow
transfer.

usage: python -I tools/verify_linearization.py [<file.pdf>...]
"""
import re
import sys
import zlib

DEFAULT = [f"examples/output/linearized{name}.pdf" for name in ("", "-objstm", "-articles")]


class Bits:
    """High-order bit first (F.4.1)."""

    def __init__(self, data, at):
        self.data, self.at = data, at * 8

    def take(self, width):
        value = 0
        for _ in range(width):
            value = value << 1 | self.data[self.at // 8] >> (7 - self.at % 8) & 1
            self.at += 1
        return value

    def many(self, *widths):
        return [self.take(w) for w in widths]

    def column(self, count, width, least=0):
        values = [self.take(width) + least for _ in range(count)]
        # Not in F.4.1, but in all files of Adobe, and expected by qpdf.
        self.at = -(-self.at // 8) * 8
        return values


def number(text, key):
    return int(re.search(rb"/" + key + rb" *(\d+)", text).group(1))


def stream(data, at):
    """Dictionary text and decoded data of the stream object at an offset."""
    start = data.index(b"stream\n", at)
    text = data[at:start]
    raw = data[start + 7:start + 7 + number(text, b"Length")]
    return text, zlib.decompress(raw) if b"FlateDecode" in text else raw


def section(data, at):
    """Entries {number: offset, or (stream, index), or None} and trailer."""
    entries = {}
    if data.startswith(b"xref", at):
        match = re.compile(rb"xref\s+(\d+) (\d+)\s+").match(data, at)
        first, count = int(match.group(1)), int(match.group(2))
        for i in range(count):
            line = data[match.end() + 20 * i:match.end() + 20 * i + 20]
            assert re.fullmatch(rb"\d{10} \d{5} [nf][ \r][\r\n]", line), line
            entries[first + i] = int(line[:10]) if line[17:18] == b"n" else None
        at = match.end() + 20 * count
        assert data.startswith(b"trailer", at), "one subsection"
        return entries, data[at:data.index(b"startxref", at)], match.end() - 1
    text, content = stream(data, at)
    w = [int(x) for x in re.search(rb"/W ?\[(\d+) (\d+) (\d+)\]", text).groups()]
    index = re.search(rb"/Index ?\[(\d+) (\d+)\]", text)
    first, count = (int(x) for x in index.groups()) if index else (0, number(text, b"Size"))
    assert len(content) == count * sum(w)
    for i in range(count):
        row = content[i * sum(w):(i + 1) * sum(w)]
        a, b, c = (int.from_bytes(row[sum(w[:k]):sum(w[:k + 1])], "big") for k in range(3))
        entries[first + i] = {0: None, 1: b, 2: (b, c)}[a]
    return entries, text, at


def check(path):
    import fitz
    from pypdf import PdfReader
    from pypdf.generic import ArrayObject, DictionaryObject, IndirectObject

    data = open(path, "rb").read()
    # Part 2, and the parameters.
    dictionary = re.compile(rb"(\d+) 0 obj\s*<<(.*?)>>\s*endobj\s", re.S).search(data)
    assert dictionary.end() <= 1024 and b"/Linearized 1" in dictionary.group(2)
    parameters = dictionary.group(2)
    assert number(parameters, b"L") == len(data), "L"
    hint_at, hint_length, *overflow = (int(x) for x in re.search(rb"/H ?\[([\d ]+)\]", parameters).group(1).split())
    first_object, first_end = number(parameters, b"O"), number(parameters, b"E")
    page_count = number(parameters, b"N")
    first_page = number(parameters, b"P") if re.search(rb"/P \d", parameters) else 0

    # Parts 3 and 11.
    part3 = int(re.search(rb"startxref\s+(\d+)\s+%%EOF\s*$", data).group(1))
    assert data[dictionary.end():part3].strip() == b"", "part 3 follows part 2"
    entries1, trailer1, _ = section(data, part3)
    assert None not in entries1.values(), "no free entries"
    entries2, trailer2, table = section(data, number(trailer1, b"Prev"))
    assert table == number(parameters, b"T"), "T"
    assert b"/Prev" not in trailer2
    assert number(trailer2, b"Size") == len(entries2) == min(entries1), "the main section has the first numbers"
    assert number(trailer1, b"Size") == len(entries1) + len(entries2)
    assert sorted({**entries1, **entries2}) == list(range(len(entries1) + len(entries2)))
    hint_number = max(entries1) - bool(overflow)
    assert entries1[hint_number] == hint_at, "the hint stream has the last number"
    if overflow:
        assert entries1[hint_number + 1] == overflow[0], "and then the overflow hint stream"
    assert entries1[int(dictionary.group(1))] == dictionary.start()
    offsets = {n: o for n, o in {**entries1, **entries2}.items() if isinstance(o, int)}
    for n, offset in offsets.items():
        assert data.startswith(b"%d 0 obj" % n, offset), n
    boundaries = sorted([*offsets.values(), number(trailer1, b"Prev")])

    def actual(location):
        return location + hint_length if location >= hint_at else location

    def extent(numbers, location, length, what):
        """The objects fill the range exactly."""
        assert offsets[numbers[0]] == location, f"location of {what}"
        assert [offsets[n] for n in numbers] == sorted(offsets[n] for n in numbers), what
        following = [b for b in boundaries if b > offsets[numbers[-1]]]
        assert following[0] == location + length, f"length of {what}"
        assert sum(location <= b < location + length for b in boundaries) == len(numbers), what

    # The objects, and which page needs which (F.4.2).
    reader = PdfReader(path, strict=True)
    root = reader.trailer.raw_get("/Root")
    pages = [p.indirect_reference.idnum for p in reader.pages]
    assert len(pages) == page_count and pages[first_page] == first_object
    assert offsets[root.idnum] < hint_at, "the catalog is in part 4"

    def references(value, without=()):
        if isinstance(value, IndirectObject):
            yield value.idnum
        elif isinstance(value, DictionaryObject):
            for key in value:
                if key not in without:
                    yield from references(value.raw_get(key))
        elif isinstance(value, ArrayObject):
            for item in list.__iter__(value):
                yield from references(item)

    def document_level(value):
        return isinstance(value, DictionaryObject) and (
            value.get("/Type") in ("/Pages", "/Page", "/Catalog", "/StructTreeRoot", "/StructElem", "/EmbeddedFile"))

    # Articles: the threads are in part 4, each bead with its page.
    catalog = reader.trailer["/Root"]
    threads = list(references(catalog.raw_get("/Threads"))) if "/Threads" in catalog else []
    if threads and isinstance(reader.get_object(threads[0]), ArrayObject):
        threads = list(references(reader.get_object(threads[0])))
    beads = {}
    for thread in threads:
        assert offsets[thread] < hint_at, "threads are in part 4"
        first = bead = reader.get_object(thread).raw_get("/F").idnum
        while bead not in beads:
            value = reader.get_object(bead)
            assert value.raw_get("/T").idnum == thread, "every bead names its thread (F.3.7)"
            beads[bead] = value.raw_get("/P").idnum
            assert bead in list(references(reader.get_object(beads[bead])["/B"])), "and the page its beads"
            bead = value.raw_get("/N").idnum
        assert bead == first

    def needs(page):
        found, pending = {page}, list(references(reader.get_object(page), ("/Thumb",)))
        while pending:
            n = pending.pop()
            value = reader.get_object(n)
            if n not in found and value is not None and not document_level(value) and (
                    n not in threads and beads.get(n, page) == page):
                found.add(n)
                pending.extend(references(value))
        return found

    # Part 5: page offset hint table (Tables F.3, F.4).
    hint_dictionary, hints = stream(data, hint_at)
    assert data[:hint_at + hint_length].rstrip().endswith(b"endobj")
    if overflow:
        overflow_dictionary, more = stream(data, overflow[0])
        assert data[:sum(overflow)].rstrip().endswith(b"endobj")
        assert not re.search(rb"/[STOAEVICLRB] \d", overflow_dictionary), "positions are in the primary stream"
        hints += more
    bits = Bits(hints, 0)
    (least_objects, location, object_bits, least_length, length_bits, least_offset, offset_bits, least_content,
     content_bits, shared_bits, identifier_bits, numerator_bits, denominator) = bits.many(
        32, 32, 16, 32, 16, 32, 16, 32, 16, 16, 16, 16, 16)
    counts = bits.column(page_count, object_bits, least_objects)
    lengths = bits.column(page_count, length_bits, least_length)
    shared_counts = bits.column(page_count, shared_bits)
    def divided(values):
        return [[values.pop(0) for _ in range(n)] for n in shared_counts]

    identifiers = divided(bits.column(sum(shared_counts), identifier_bits))
    numerators = divided(bits.column(sum(shared_counts), numerator_bits))
    content_offsets = bits.column(page_count, offset_bits, least_offset)
    content_lengths = bits.column(page_count, content_bits, least_content)
    assert min(counts) == least_objects and min(lengths) == least_length
    assert shared_counts[0] == 0
    end_of_table = -(-bits.at // 8)

    # Shared object hint table (Tables F.5, F.6).
    at = number(hint_dictionary, b"S")
    assert at == end_of_table
    bits = Bits(hints, at)
    (shared_object, shared_location, first_groups, all_groups, group_bits, least_group, group_length_bits) = bits.many(
        32, 32, 32, 32, 16, 32, 16)
    group_lengths = bits.column(all_groups, group_length_bits, least_group)
    assert not any(bits.column(all_groups, 1)), "no signatures"
    group_counts = bits.column(all_groups, group_bits, 1)
    groups = []
    for first, count, start, where in ((0, first_groups, first_object, actual(location)),
                                       (first_groups, all_groups, shared_object, actual(shared_location))):
        for i in range(first, count):
            numbers = list(range(start, start + group_counts[i]))
            extent(numbers, where, group_lengths[i], f"shared group {i}")
            groups.append(numbers)
            start, where = start + group_counts[i], where + group_lengths[i]

    # Every page: its objects are adjacent, and all it needs is listed.
    order = [first_page] + [i for i in range(page_count) if i != first_page]
    own = []
    where, start = actual(location), first_object
    for i, page in enumerate(order):
        assert pages[page] == start, f"page {page} starts with its page object"
        numbers = list(range(start, start + counts[i]))
        extent(numbers, where, lengths[i], f"page {page}")
        own.append(set(numbers))
        if "/Contents" in reader.get_object(start):
            content = list(references(reader.get_object(start).raw_get("/Contents")))
            assert offsets[content[0]] == where + content_offsets[i], f"contents of page {page}"
            after = [b for b in boundaries if b > offsets[content[-1]]][0]
            assert after == where + content_offsets[i] + content_lengths[i], f"contents of page {page}"
        else:
            assert content_offsets[i] == content_lengths[i] == 0
        start, where = (1, None) if i == 0 else (start + counts[i], where + lengths[i])
        if i == 0:
            assert first_end == actual(location) + lengths[0], "E"
            where = offsets.get(1)
    used = {}
    for i, page in enumerate(order):
        needed = needs(pages[page])
        listed = own[i] | {n for g in identifiers[i] for n in groups[g]}
        assert needed <= listed, f"page {page} needs {needed - listed}"
        if i > 0:
            # Only the first object of a group is referenced from outside.
            assert {groups[g][0] for g in identifiers[i]} == needed - own[i], f"shared objects of page {page}"
            for n in own[i]:
                assert used.setdefault(n, page) == page, f"object {n} is used by two pages"
            if "/Contents" not in reader.pages[page]:
                continue
            # First references, compared with the decoded contents.
            content = reader.pages[page].get_contents().get_data()
            resources = reader.pages[page]["/Resources"].get_object()
            names = {value.idnum: name for category in ("/Font", "/XObject") if category in resources
                     for name in resources[category] for value in [resources[category].raw_get(name)]}
            for g, numerator in zip(identifiers[i], numerators[i]):
                name = names.get(groups[g][0])
                if name:
                    position = re.search(re.escape(name.encode()) + rb"[^A-Za-z0-9]", content).start()
                    assert numerator == position * denominator // len(content), f"position of {name}"

    # The other hint tables (Tables F.9 to F.12).
    others = 0
    for key, extended in ((b"O", False), (b"E", False), (b"I", False), (b"L", False), (b"A", False), (b"V", True),
                          (b"C", True), (b"R", True)):
        match = re.search(rb"/" + key + rb" (\d+)", hint_dictionary)
        if not match:
            continue
        bits = Bits(hints, int(match.group(1)))
        start, where, count, length = bits.many(32, 32, 32, 32)
        if count:
            extent(list(range(start, start + count)), actual(where), length, f"hint table {key}")
        if key == b"A":
            information = [reader.get_object(t).raw_get("/I").idnum for t in threads if "/I" in reader.get_object(t)]
            information = [n for n in information if n in offsets]  # others are in object streams
            assert set(information) <= set(range(start, start + count)), "information of the threads"
        if extended:
            references_count, width = bits.many(32, 16)
            assert all(g < len(groups) for g in bits.column(references_count, width))
        others += 1
    assert bool(threads) == bool(re.search(rb"/A \d", hint_dictionary))
    thumbnails = {i: p.raw_get("/Thumb").idnum for i, p in enumerate(reader.pages) if "/Thumb" in p}
    match = re.search(rb"/T (\d+)", hint_dictionary)
    assert bool(thumbnails) == bool(match)
    if match:
        # Tables F.7 and F.8.
        bits = Bits(hints, int(match.group(1)))
        (start, where, count, gap_bits, least, width, least_count, count_width, shared_start, shared_where,
         shared_count, shared_length) = bits.many(32, 32, 32, 16, 32, 16, 32, 16, 32, 32, 32, 32)
        gaps = bits.column(count, gap_bits)
        sizes = bits.column(count, count_width, least_count)
        image_lengths = bits.column(count, width, least)
        assert count == len(thumbnails)
        common = set(range(shared_start, shared_start + shared_count))
        page, where = -1, actual(where)
        for gap, size, length in zip(gaps, sizes, image_lengths):
            page += gap + 1
            assert thumbnails[page] == start, f"thumbnail image of page {page}"
            numbers = list(range(start, start + size))
            extent(numbers, where, length, f"thumbnail image of page {page}")
            refers = {r for n in numbers for r in references(reader.get_object(n))}
            assert refers <= set(numbers) | common, "its other objects are shared"
            start, where = start + size, where + length
        if shared_count:
            extent(sorted(common), actual(shared_where), shared_length, "shared objects of thumbnail images")
        others += 1
    match = re.search(rb"/B (\d+)", hint_dictionary)
    if match:
        bits = Bits(hints, int(match.group(1)))
        start, where, count, number_bits, objects_bits, size_bits, references_bits = bits.many(32, 32, 32, 16, 16, 16, 16)
        numbers = bits.column(count, number_bits)
        sizes = bits.column(count, objects_bits)
        file_lengths = bits.column(count, size_bits)
        assert not any(bits.column(count, references_bits))
        where = actual(where)
        for n, size, length in zip(numbers, sizes, file_lengths):
            assert reader.get_object(n)["/Type"] == "/EmbeddedFile"
            extent(list(range(start, start + size)), where, length, f"embedded file {n}")
            start, where = start + size, where + length
        others += 1

    # The first page is complete before E.
    for n in needs(pages[first_page]):
        assert offsets[n] < first_end, n

    # A viewer with the beginning only shows the first page; the rest of
    # the file is filled with zeros.
    whole = fitz.open(path)
    assert not whole.is_repaired
    main = number(trailer1, b"Prev")
    partial = bytearray(len(data))
    partial[:first_end] = data[:first_end]
    partial[main:] = data[main:]
    # The page tree comes after the first page; its nodes and what the
    # catalog needs may be requested separately.
    for n, offset in offsets.items():
        value = reader.get_object(n)
        if isinstance(value, DictionaryObject) and value.get("/Type") in ("/Pages", "/Page", "/ObjStm"):
            end = [b for b in boundaries if b > offset][0]
            partial[offset:end] = data[offset:end]
    part = fitz.open(stream=bytes(partial), filetype="pdf")
    same = part[first_page].get_pixmap().samples == whole[first_page].get_pixmap().samples
    assert same, "the first page needs more than its part"
    if path in DEFAULT:
        assert len(set(whole[first_page].get_pixmap().samples)) > 2, "the page is not empty"
    print(f"ok   {path}: {page_count} pages, first page {first_page}, ends at {first_end} of {len(data)}, "
          f"{len(groups)} shared groups, {others} other tables")


def main():
    for path in sys.argv[1:] or DEFAULT:
        check(path)


if __name__ == "__main__":
    main()
