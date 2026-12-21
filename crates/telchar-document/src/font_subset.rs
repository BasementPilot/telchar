//! Embedded fonts with only the glyphs that the document shows (ISO 32000-2
//! 9.9.2), for [`Document::optimize`] (ADR 0050).

use crate::content_use::Visitor;
use crate::decode::decode_with;
use crate::field_font::FontReader;
use crate::font_check::Uses;
use crate::font_program::{FontProgram, Selected};
use crate::glyph_font::GlyphFont;
use crate::reader::{Document, PageInfo};
use crate::rewrite::Rewrite;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use telchar_file::PdfFile;
use telchar_filters::{Level, encode_zlib};
use telchar_fonts::{Cff, EmbeddedProgram, GlyphLookup, subset_embedded};
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream};

const PROGRAMS: [&str; 3] = ["FontFile", "FontFile2", "FontFile3"];

/// The codes that fonts show on all pages.
struct Shown {
    uses: Uses,
    /// Objects whose resources were followed.
    known: BTreeSet<ObjectId>,
    /// Content that programs may understand in different ways.
    is_unclear: bool,
}

impl Visitor for Shown {
    fn page(&mut self, _: usize, page: &PageInfo) {
        self.known.insert(page.id);
    }

    fn stream(&mut self, id: ObjectId) {
        self.known.insert(id);
    }

    fn text(&mut self, place: &str, id: Option<ObjectId>, font: &Dictionary, mode: i64, strings: &[Object]) {
        self.known.extend(id);
        self.uses.text(place, id, font, mode, strings);
    }

    fn missing_resource(&mut self, _: &str, category: &str, _: &Name, is_inherited: bool) {
        self.is_unclear |= is_inherited && matches!(category, "Font" | "XObject" | "Pattern" | "ExtGState");
    }

    fn unreadable(&mut self, _: &str, _: &str, _: &str) {
        self.is_unclear = true;
    }
}

/// A font that shows text with a program.
struct Font {
    dict: Dictionary,
    /// The codes with their CIDs.
    codes: Vec<(Vec<u8>, Option<i64>)>,
}

/// A font program with the fonts and descriptors that use it. Programs with
/// the same data are one.
struct Program {
    key: &'static str,
    data: Vec<u8>,
    /// The streams, and how long they are together.
    streams: BTreeSet<ObjectId>,
    length: usize,
    descriptors: BTreeSet<ObjectId>,
    fonts: Vec<Font>,
    /// The glyphs in use.
    glyphs: BTreeSet<u16>,
    /// The name without a tag.
    name: String,
}

/// A program that can take the place of others.
struct Smaller {
    data: Vec<u8>,
    /// `Subtype` of the stream.
    subtype: Option<&'static str>,
    /// The names of its glyphs, for `CharSet`.
    names: BTreeSet<String>,
}

/// What became of the font programs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) subset: usize,
    pub(crate) merged: usize,
}

impl Document<'_> {
    /// Replaces font programs by subsets, and subsets of the same font by one
    /// program. A font stays as it is if somebody can type with it, or if it
    /// is not clear what it shows.
    pub(crate) fn subset_fonts(&self, objects: &mut Rewrite<'_, '_>, roots: &[(&str, ObjectId)]) -> Result<Counts> {
        let mut shown = Shown { uses: Uses::default(), known: BTreeSet::new(), is_unclear: false };
        self.visit_content(&self.pages()?, true, &mut shown);
        if shown.is_unclear {
            return Ok(Counts::default());
        }
        let reachable: Vec<ObjectId> = objects.reachable_ids(roots)?;
        let whole = whole_fonts(objects, &reachable, &shown.known)?;
        let mut programs = self.programs(objects, &reachable, &whole)?;
        self.assign(&mut programs, &shown.uses);

        // PDF/A-1 requires lists of the glyphs, which PDF 2.0 deprecates.
        let with_lists = self.metadata_xml().ok().flatten().is_some_and(|xml| is_pdfa_1(&xml));
        let mut counts = Counts::default();
        let mut names = BTreeMap::new();
        let mut done: BTreeSet<usize> = BTreeSet::new();
        for i in 0..programs.len() {
            if done.contains(&i) {
                continue;
            }
            let (group, smaller) = match self.merged(&programs, i, &done) {
                Some((group, merged)) => (group, Some(merged)),
                None => (vec![i], self.smaller(&programs[i])),
            };
            done.extend(&group);
            let Some(smaller) = smaller else { continue };
            let data = encode_zlib(&smaller.data, Level::Best);
            if data.len() >= group.iter().map(|&k| programs[k].length).sum() {
                continue;
            }
            let mut dict = Dictionary::new().with("Filter", Object::name("FlateDecode"));
            match smaller.subtype {
                Some(subtype) => dict.set("Subtype", Object::name(subtype)),
                None => dict.set("Length1", smaller.data.len() as i64),
            }
            let tag = tag(&smaller.data);
            for &k in &group {
                for &id in &programs[k].streams {
                    objects.set(id, Stream::new(dict.clone(), data.clone()));
                }
                for &id in &programs[k].descriptors {
                    let lists =
                        if with_lists { self.lists(objects, &programs[k], id, &smaller)? } else { Lists::default() };
                    describe(objects, id, &tag, lists)?;
                    names.insert(id, tag.clone());
                }
            }
            counts.subset += group.len();
            counts.merged += group.len() - 1;
        }
        rename(objects, &reachable, &names)?;
        Ok(counts)
    }

    /// All embedded programs of which a subset is possible.
    fn programs(
        &self,
        objects: &Rewrite<'_, '_>,
        reachable: &[ObjectId],
        whole: &BTreeSet<ObjectId>,
    ) -> Result<Vec<Program>> {
        let mut programs: Vec<Program> = Vec::new();
        let mut by_data: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
        let mut by_stream: BTreeMap<ObjectId, usize> = BTreeMap::new();
        for &id in reachable {
            let Some(IndirectBody::Object(Object::Dictionary(dict))) = objects.get(id)? else { continue };
            let Some((key, stream_id)) = PROGRAMS.iter().find_map(|&key| Some((key, dict.get_reference(key)?))) else {
                continue;
            };
            if whole.contains(&stream_id) || key == "FontFile" {
                continue;
            }
            let name = objects.entry(&dict, "FontName")?;
            let name = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default();
            let name = without_tag(&name).to_owned();
            let index = match by_stream.get(&stream_id) {
                Some(&index) => index,
                None => {
                    let Some(IndirectBody::Stream(stream)) = objects.get(stream_id)? else { continue };
                    // OpenType programs are for typing (Table 124).
                    let subtype = objects.entry(&stream.dict, "Subtype")?;
                    if subtype.as_name().is_some_and(|name| *name == "OpenType") || stream.is_external() {
                        continue;
                    }
                    let Ok(data) = decode_with(self.file(), &stream) else { continue };
                    let hash = (data.len(), telchar_fonts::subset::checksum(&data).into());
                    let same = by_data.entry(hash).or_default();
                    let known = same.iter().copied().find(|&i| programs[i].data == data && programs[i].key == key);
                    let index = known.unwrap_or_else(|| {
                        same.push(programs.len());
                        programs.push(Program {
                            key,
                            data,
                            streams: BTreeSet::new(),
                            length: 0,
                            descriptors: BTreeSet::new(),
                            fonts: Vec::new(),
                            glyphs: BTreeSet::new(),
                            name: name.clone(),
                        });
                        programs.len() - 1
                    });
                    by_stream.insert(stream_id, index);
                    programs[index].streams.insert(stream_id);
                    // Equal streams become one anyway.
                    programs[index].length = programs[index].length.max(stream.data.len());
                    index
                }
            };
            programs[index].descriptors.insert(id);
        }
        // One program of several that are equal can be whole.
        let mut data_of_whole: BTreeMap<usize, Vec<Vec<u8>>> = BTreeMap::new();
        for &id in whole {
            let Ok(Some(IndirectBody::Stream(stream))) = objects.get(id) else { continue };
            if let Ok(data) = decode_with(self.file(), &stream) {
                data_of_whole.entry(data.len()).or_default().push(data);
            }
        }
        let is_whole =
            |program: &Program| data_of_whole.get(&program.data.len()).is_some_and(|all| all.contains(&program.data));
        programs.retain(|program| !is_whole(program));
        Ok(programs)
    }

    /// Gives the programs the fonts that show text with them. Programs of
    /// fonts that are not clear are left out.
    fn assign(&self, programs: &mut Vec<Program>, uses: &Uses) {
        let mut unclear = BTreeSet::new();
        for used in &uses.list {
            let reader = FontReader::new(self.file(), &used.dict);
            let Some(index) = program_of(self.file(), &reader)
                .and_then(|id| programs.iter().position(|program| program.streams.contains(&id)))
            else {
                continue;
            };
            let found = GlyphFont::with_reader(&reader).and_then(|font| self.codes(&reader, used, &font));
            let Ok((codes, Some(selected))) = found else {
                unclear.insert(index);
                continue;
            };
            let is_simple = used.dict.get_name("Subtype").is_none_or(|s| *s != "Type0");
            if used.is_incomplete || selected.program.is_none() {
                unclear.insert(index);
                continue;
            }
            for (code, shown) in &codes {
                match shown.glyph {
                    Selected::Glyph(glyph) => _ = programs[index].glyphs.insert(glyph),
                    Selected::Missing => {}
                    Selected::Unknown => _ = unclear.insert(index),
                }
                if let (true, Some(program), Some(&code)) = (is_simple, &selected.program, code.first()) {
                    let name = selected.names.as_ref().and_then(|names| names.get(&code));
                    programs[index].glyphs.extend(candidates(program, code, name.map(String::as_str)));
                }
            }
            let codes = codes.iter().map(|(code, shown)| (code.to_vec(), shown.cid)).collect();
            programs[index].fonts.push(Font { dict: used.dict.clone(), codes });
        }
        let mut index = 0;
        programs.retain(|_| {
            index += 1;
            !unclear.contains(&(index - 1))
        });
    }

    /// One program for this one and all others that fit to it, if there are
    /// any.
    fn merged(&self, programs: &[Program], first: usize, done: &BTreeSet<usize>) -> Option<(Vec<usize>, Smaller)> {
        let mut group = vec![first];
        let (mut data, mut glyphs) = (programs[first].data.clone(), programs[first].glyphs.clone());
        for (i, other) in programs.iter().enumerate().skip(first + 1) {
            if done.contains(&i) || !can_merge(&programs[first], other) {
                continue;
            }
            let parts = [(data.as_slice(), &glyphs), (other.data.as_slice(), &other.glyphs)];
            if let Ok(Some((both, _))) = subset_embedded(&parts, GlyphLookup::Number) {
                data = both;
                glyphs.extend(&other.glyphs);
                group.push(i);
            }
        }
        let is_good = group.len() > 1 && group.iter().all(|&i| self.looks_same(&programs[i], &data));
        is_good.then(|| (group, Smaller { data, subtype: None, names: BTreeSet::new() }))
    }

    /// A smaller program with which all codes look the same.
    fn smaller(&self, program: &Program) -> Option<Smaller> {
        if program.fonts.is_empty() {
            return None;
        }
        if program.key == "FontFile3" {
            return self.smaller_cff(program).filter(|smaller| self.looks_same(program, &smaller.data));
        }
        let ways: &[GlyphLookup] = if program.fonts.iter().all(|font| is_composite(&font.dict)) {
            &[GlyphLookup::Number]
        } else {
            &[GlyphLookup::Codes, GlyphLookup::CodesAndNames]
        };
        let subset = |&way| subset_embedded(&[(&program.data, &program.glyphs)], way).ok()?.map(|(data, _)| data);
        let data = ways.iter().filter_map(subset).find(|data| self.looks_same(program, data))?;
        Some(Smaller { data, subtype: None, names: BTreeSet::new() })
    }

    /// A CFF program with the glyphs that its fonts show.
    fn smaller_cff(&self, program: &Program) -> Option<Smaller> {
        let cff = Cff::parse(&program.data).ok()?;
        let composite = program.fonts.iter().filter(|font| is_composite(&font.dict)).count();
        let name = format!("{}+{}", tag(&program.data), program.name);
        if composite == program.fonts.len() && composite > 0 {
            let mut cids = BTreeMap::new();
            let parsed = EmbeddedProgram::parse(&program.data).ok()?;
            for (_, cid) in program.fonts.iter().flat_map(|font| &font.codes) {
                let cid = u16::try_from((*cid)?).ok()?;
                cids.extend(parsed.glyph_of_cid(cid).map(|glyph| (cid, glyph)));
            }
            let data = cff.subset(&name, 1000, &cids).ok()?;
            return Some(Smaller { data, subtype: Some("CIDFontType0C"), names: BTreeSet::new() });
        }
        if composite > 0 || cff.is_cid_keyed() {
            return None;
        }
        let mut glyphs = BTreeMap::new();
        for font in &program.fonts {
            let reader = FontReader::new(self.file(), &font.dict);
            let selected = FontProgram::read(self, &reader).ok()?;
            for (code, _) in &font.codes {
                let name = selected.names.as_ref()?.get(code.first()?);
                if let (Selected::Glyph(glyph), Some(name)) = (selected.select(code, None), name) {
                    glyphs.insert(name.clone(), glyph);
                }
            }
        }
        glyphs.retain(|name, glyph| *glyph != 0 && name != ".notdef");
        let names = glyphs.keys().cloned().collect();
        let data = cff.subset_with_names(&name, 1000, &glyphs.into_iter().collect::<Vec<_>>()).ok()?;
        Some(Smaller { data, subtype: Some("Type1C"), names })
    }

    /// Whether all codes select the same outlines and widths in both
    /// programs.
    fn looks_same(&self, old: &Program, new: &[u8]) -> bool {
        let (Ok(before), Ok(after)) = (EmbeddedProgram::parse(&old.data), EmbeddedProgram::parse(new)) else {
            return false;
        };
        let (Ok(old_outlines), Ok(new_outlines)) = (before.outlines(&old.data), after.outlines(new)) else {
            return false;
        };
        let (before, after) = (Arc::new(before), Arc::new(after));
        old.fonts.iter().all(|font| {
            let reader = FontReader::new(self.file(), &font.dict);
            let select = |program: &Arc<EmbeddedProgram>| {
                let font_program = FontProgram::with_program(self, &reader, Some(Arc::clone(program))).ok()?;
                Some(font.codes.iter().map(|(code, cid)| font_program.select(code, *cid)).collect::<Vec<_>>())
            };
            let (Some(first), Some(second)) = (select(&before), select(&after)) else { return false };
            let mut pairs = Vec::new();
            for pair in first.into_iter().zip(second) {
                match pair {
                    (Selected::Glyph(a), Selected::Glyph(b)) => pairs.push((a, b)),
                    (Selected::Missing, Selected::Missing) => {}
                    _ => return false,
                }
            }
            let (a, b): (Vec<u16>, Vec<u16>) = pairs.into_iter().unzip();
            old_outlines.get(&a) == new_outlines.get(&b)
                && a.iter().zip(&b).all(|(&a, &b)| match (before.width(a), after.width(b)) {
                    (Some(a), Some(b)) => (a - b).abs() < 0.01,
                    (a, b) => a == b,
                })
        })
    }

    /// The lists of glyphs that PDF/A-1 requires in the descriptors of
    /// subsets.
    fn lists(&self, objects: &Rewrite<'_, '_>, program: &Program, id: ObjectId, smaller: &Smaller) -> Result<Lists> {
        let mut lists = Lists::default();
        if smaller.subtype == Some("Type1C") {
            lists.names = Some(smaller.names.iter().map(|name| format!("/{name}")).collect());
            return Ok(lists);
        }
        // Simple fonts can use the same program with another descriptor.
        let mut font = None;
        for used in program.fonts.iter().filter(|font| is_composite(&font.dict)) {
            if FontReader::new(self.file(), &used.dict).cid_font()?.get_reference("FontDescriptor") == Some(id) {
                font = Some(used);
            }
        }
        let had_list = objects.get(id)?.is_some_and(|body| match body {
            IndirectBody::Object(Object::Dictionary(dict)) => dict.contains_key("CIDSet"),
            _ => false,
        });
        if font.is_none() && !had_list {
            return Ok(lists);
        }
        let new = Arc::new(EmbeddedProgram::parse(&smaller.data)?);
        let map = match font {
            Some(font) => {
                let reader = FontReader::new(self.file(), &font.dict);
                Some(FontProgram::with_program(self, &reader, Some(Arc::clone(&new)))?)
            }
            None => None,
        };
        let mut bits = vec![0x80u8];
        for cid in 1..=u16::MAX {
            let exists = match &map {
                Some(map) => matches!(map.select(&[], Some(cid.into())), Selected::Glyph(_)),
                None => new.glyph_of_cid(cid).is_some(),
            };
            if exists {
                let at = usize::from(cid / 8);
                bits.resize(bits.len().max(at + 1), 0);
                bits[at] |= 0x80 >> (cid % 8);
            }
        }
        lists.cids = Some(bits);
        Ok(lists)
    }
}

/// `CharSet` and `CIDSet` of a descriptor (Tables 120 and 122).
#[derive(Default)]
struct Lists {
    names: Option<String>,
    cids: Option<Vec<u8>>,
}

/// The programs of fonts whose use cannot be seen: those of forms, with which
/// somebody can type, and those of content that does not belong to a page.
fn whole_fonts(
    objects: &Rewrite<'_, '_>,
    reachable: &[ObjectId],
    known: &BTreeSet<ObjectId>,
) -> Result<BTreeSet<ObjectId>> {
    fn search<'o>(object: &'o Object, is_known: bool, open: &mut Vec<&'o Object>) {
        match object {
            Object::Array(items) => items.iter().for_each(|item| search(item, is_known, open)),
            Object::Dictionary(dict) => entries(dict, is_known, open),
            _ => {}
        }
    }
    fn entries<'o>(dict: &'o Dictionary, is_known: bool, open: &mut Vec<&'o Object>) {
        for (key, value) in dict.iter() {
            if *key == "DR" || *key == "Resources" && !is_known {
                open.push(value);
            }
            search(value, is_known, open);
        }
    }
    let mut seen = BTreeSet::new();
    let mut whole = BTreeSet::new();
    for &id in reachable {
        let Some(body) = objects.get(id)? else { continue };
        let mut found = Vec::new();
        match &body {
            IndirectBody::Object(object) => {
                // Pages inherit resources from these nodes (7.7.3.4).
                let is_node = object.as_dictionary().is_some_and(|dict| dict.has_type("Pages"));
                search(object, is_node || known.contains(&id), &mut found);
            }
            IndirectBody::Stream(stream) => entries(&stream.dict, known.contains(&id), &mut found),
        }
        let mut open: Vec<ObjectId> = Vec::new();
        found.into_iter().for_each(|object| references(object, &mut open));
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            match objects.get(id)? {
                Some(IndirectBody::Object(object)) => {
                    if let Some(dict) = object.as_dictionary() {
                        whole.extend(PROGRAMS.iter().filter_map(|key| dict.get_reference(key)));
                    }
                    references(&object, &mut open);
                }
                Some(IndirectBody::Stream(stream)) => references(&stream.dict.into(), &mut open),
                None => {}
            }
        }
    }
    Ok(whole)
}

fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|item| references(item, out)),
        Object::Dictionary(dict) => dict.iter().for_each(|(_, value)| references(value, out)),
        _ => {}
    }
}

/// The stream with the program of a font.
fn program_of(file: &PdfFile<'_>, reader: &FontReader<'_, '_>) -> Option<ObjectId> {
    let font = if is_composite(reader.dict) { reader.cid_font().ok()? } else { reader.dict.clone() };
    let Object::Dictionary(descriptor) = file.resolve(font.get("FontDescriptor")?).ok()? else { return None };
    PROGRAMS.iter().find_map(|key| descriptor.get_reference(key))
}

fn is_composite(font: &Dictionary) -> bool {
    font.get_name("Subtype").is_some_and(|subtype| *subtype == "Type0")
}

/// All glyphs of a TrueType program that programs could take for the code of
/// a simple font. Not all of them follow the standard.
fn candidates(program: &EmbeddedProgram, code: u8, name: Option<&str>) -> Vec<u16> {
    let code = u32::from(code);
    let character = name.and_then(telchar_fonts::glyph_name::character).map(u32::from);
    let mut out = Vec::new();
    for key in [(1, 0), (3, 0), (3, 1)] {
        let Some(map) = program.subtable(key.0, key.1) else { continue };
        let codes = [code, 0xF000 | code, 0xF100 | code, 0xF200 | code].into_iter().chain(character);
        out.extend(codes.filter_map(|code| map.get(&code)));
    }
    out.extend(name.and_then(|name| program.glyph_named(name)));
    out
}

/// Whether two programs could be subsets of the same font that were made
/// without changing the numbers of the glyphs.
fn can_merge(a: &Program, b: &Program) -> bool {
    let is_usable =
        |p: &Program| p.key == "FontFile2" && !p.fonts.is_empty() && p.fonts.iter().all(|f| is_composite(&f.dict));
    a.name == b.name && is_usable(a) && is_usable(b)
}

pub(crate) fn without_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// Six uppercase letters that depend on the program (9.9.2).
fn tag(program: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in program {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let mut letter = || {
        let letter = char::from(b'A' + (hash % 26) as u8);
        hash /= 26;
        letter
    };
    (0..6).map(|_| letter()).collect()
}

fn tagged(name: &Object, tag: &str) -> Option<Object> {
    let name = String::from_utf8(name.as_name()?.as_bytes().to_vec()).ok()?;
    Some(Object::Name(Name::new(format!("{tag}+{}", without_tag(&name))).ok()?))
}

/// Changes the name and the lists of glyphs of a descriptor.
fn describe(objects: &mut Rewrite<'_, '_>, id: ObjectId, tag: &str, lists: Lists) -> Result<()> {
    let Some(IndirectBody::Object(Object::Dictionary(mut dict))) = objects.get(id)? else { return Ok(()) };
    if let Some(name) = tagged(&objects.entry(&dict, "FontName")?, tag) {
        dict.set("FontName", name);
    }
    dict.remove(b"CharSet");
    dict.remove(b"CIDSet");
    if let Some(names) = lists.names {
        dict.set("CharSet", PdfString::literal(names.into_bytes()));
    }
    if let Some(cids) = lists.cids {
        let stream = Stream::new(Dictionary::new(), cids);
        dict.set("CIDSet", objects.add(stream));
    }
    objects.set(id, dict);
    Ok(())
}

/// Gives all fonts the tags of their descriptors.
fn rename(objects: &mut Rewrite<'_, '_>, reachable: &[ObjectId], tags: &BTreeMap<ObjectId, String>) -> Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    for &id in reachable {
        let (new, changed) = match objects.get(id)? {
            Some(IndirectBody::Object(mut object)) => {
                let changed = rename_in(objects, &mut object, tags)?;
                (IndirectBody::Object(object), changed)
            }
            Some(IndirectBody::Stream(stream)) => {
                let mut dict = Object::Dictionary(stream.dict);
                let changed = rename_in(objects, &mut dict, tags)?;
                let Object::Dictionary(dict) = dict else { continue };
                (IndirectBody::Stream(Stream { dict, ..stream }), changed)
            }
            None => continue,
        };
        if changed {
            objects.set(id, new);
        }
    }
    Ok(())
}

fn rename_in(objects: &Rewrite<'_, '_>, object: &mut Object, tags: &BTreeMap<ObjectId, String>) -> Result<bool> {
    let mut changed = false;
    match object {
        Object::Array(items) => {
            for item in items {
                changed |= rename_in(objects, item, tags)?;
            }
        }
        Object::Dictionary(dict) => {
            if dict.contains_key("BaseFont") {
                let descendant = match objects.entry(dict, "DescendantFonts")? {
                    Object::Array(fonts) => fonts.first().map(|font| objects.resolve(font)).transpose()?,
                    _ => None,
                };
                let font = descendant.as_ref().and_then(Object::as_dictionary).unwrap_or(dict);
                let tag = font.get_reference("FontDescriptor").and_then(|id| tags.get(&id));
                let name = objects.entry(dict, "BaseFont")?;
                if let Some(name) = tag.and_then(|tag| tagged(&name, tag)) {
                    dict.set("BaseFont", name);
                    changed = true;
                }
            }
            for (_, value) in dict.iter_mut() {
                changed |= rename_in(objects, value, tags)?;
            }
        }
        _ => {}
    }
    Ok(changed)
}

/// Whether metadata say that the file follows PDF/A-1.
fn is_pdfa_1(xml: &str) -> bool {
    xml.split("pdfaid:part").skip(1).any(|rest| {
        let value = rest.trim_start_matches(['=', '>', '"', '\'', ' ', '\n', '\r', '\t']);
        value.starts_with('1')
    })
}
