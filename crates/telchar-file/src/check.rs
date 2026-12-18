//! Conformance diagnostics for file structure (ISO 32000-2 7.5).
//!
//! [`PdfFile::parse`](crate::PdfFile::parse) rejects files it cannot read
//! unambiguously. Requirements whose violation does not prevent reading are
//! reported here instead, each with the clause that states them.

use crate::extension::IsoExtension;
use crate::header::Version;
use crate::linearized::check_linearization;
use crate::reader::{PdfFile, SectionKind};
use crate::xref::XrefEntry;
use telchar_syntax::{ErrorKind, MAX_GENERATION, Object};

/// One conformance finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The ISO 32000-2 clause stating the requirement.
    pub clause: &'static str,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Clauses of other documents name the document themselves.
        let document = if self.clause.contains("ISO/TS")
            || ["WTPDF", "PDF/", "ZUGFeRD"].iter().any(|name| self.clause.starts_with(name))
        {
            ""
        } else {
            "ISO 32000-2 "
        };
        write!(f, "{document}{}: {}", self.clause, self.message)
    }
}

/// Checks file-structure requirements of 7.5.2 to 7.5.6 and 14.4.
#[must_use]
pub fn check_file(file: &PdfFile<'_>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut push = |clause: &'static str, message: String| out.push(Diagnostic { clause, message });

    // 7.5.2: binary data requires the binary marker comment.
    let input = file.input();
    let header = file.header();
    if input[header.base..].iter().any(|&b| b >= 128) && !header.has_binary_comment {
        push("7.5.2", "file contains binary data but no comment line with four bytes >= 128 follows the header".into());
    }

    let trailer = file.trailer();
    // Table 15: Size.
    let max_number = file.xref().keys().next_back().copied().unwrap_or(0);
    match trailer.get("Size") {
        Some(Object::Integer(size)) => {
            if *size != i64::from(max_number) + 1 {
                push("7.5.5", format!("Size is {size}, but the highest object number is {max_number}"));
            }
        }
        Some(Object::Reference(_)) => push("7.5.5", "Size shall not be an indirect reference".into()),
        _ => push("7.5.5", "trailer Size (integer) is required".into()),
    }
    // Table 15: Root.
    match trailer.get("Root") {
        Some(Object::Reference(id)) => match file.get(*id) {
            Ok(Some(body)) if body.dictionary().is_some() => {}
            Ok(_) => push("7.5.5", format!("Root {id} is not a dictionary")),
            Err(e) => push("7.5.5", format!("Root {id} cannot be read: {e}")),
        },
        Some(_) => push("7.5.5", "Root shall be an indirect reference".into()),
        None => push("7.5.5", "trailer Root is required".into()),
    }
    // Table 15: Info.
    if let Some(info) = trailer.get("Info")
        && !matches!(info, Object::Reference(_))
    {
        push("7.5.5", "Info shall be an indirect reference".into());
    }
    // Table 15 / 14.4: ID.
    match trailer.get("ID") {
        None => {
            if file.header_version() >= Version::PDF_2_0 {
                push("7.5.5", "ID is required in PDF 2.0".into());
            }
        }
        Some(Object::Array(items)) => {
            let ok =
                items.len() == 2 && items.iter().all(|i| matches!(i, Object::String(s) if s.as_bytes().len() >= 16));
            if !ok {
                push("14.4", "ID shall be an array of two byte strings of at least 16 bytes".into());
            }
        }
        Some(_) => push("7.5.5", "ID shall be an array".into()),
    }

    if let Some(Err(e)) = file.verify_mac()
        && e.kind != ErrorKind::InvalidPassword
    {
        push("ISO/TS 32004 6", e.message);
    }
    // 7.6: the encryption dictionary and the integrity of encrypted objects.
    if let Some(security) = file.security() {
        for problem in &security.problems {
            push(problem.clause, problem.message.clone());
        }
        if !trailer.contains_key("ID") && file.header_version() < Version::PDF_2_0 {
            push("7.5.5", "ID is required in encrypted files".into());
        }
        if security.info.version == 6 {
            let declared =
                file.root().and_then(|id| file.get_dictionary(id)).is_ok_and(|c| IsoExtension::AesGcm.is_declared(&c));
            if !declared {
                push("ISO/TS 32003 4", "the catalog does not declare the AES-GCM extension".into());
            }
        }
        if security.info.requires_mac {
            let declared = file.root().and_then(|id| file.get_dictionary(id));
            if !declared.is_ok_and(|c| IsoExtension::IntegrityProtection.is_declared(&c)) {
                push("ISO/TS 32004 4", "the catalog does not declare the integrity protection extension".into());
            }
        }
        for id in file.object_ids() {
            if let Err(e) = file.get(id)
                && e.kind == ErrorKind::InvalidEncryption
            {
                push("7.6", e.message);
            }
        }
    }

    // 7.5.4: two numbers separated by one SPACE, then an EOL marker.
    for at in file.sections().iter().filter_map(|section| section.spaces) {
        push("7.5.4", format!("the first line of a subsection has a space too much at byte {at}"));
    }
    // 7.5.4: object 0 heads the free list, in a table with generation 65535.
    // In a stream, the default of the generation is 0 (Table 18).
    let in_table = file
        .sections()
        .iter()
        .find(|s| s.entries.contains_key(&0) || s.hybrid.as_ref().is_some_and(|h| h.contains_key(&0)))
        .is_some_and(|s| s.kind == SectionKind::Table && s.entries.contains_key(&0));
    match file.xref().get(&0) {
        Some(XrefEntry::Free { generation: MAX_GENERATION, .. }) => {}
        Some(XrefEntry::Free { .. }) if !in_table => {}
        Some(_) if !in_table => push("7.5.8.3", "entry 0 shall be free".into()),
        Some(_) => push("7.5.4", "entry 0 shall be free with generation number 65535".into()),
        None => push("7.5.4", "there is no entry for object number 0".into()),
    }
    // 7.5.4: one entry for every object number from 0 to the maximum.
    let expected = u64::from(max_number) + 1;
    if file.xref().len() as u64 != expected {
        push(
            "7.5.4",
            format!(
                "the cross-reference table has {} entries but object numbers 0..={max_number} need {expected}",
                file.xref().len()
            ),
        );
    }
    // 7.5.4: a file never updated has a single subsection starting at 0.
    if let [only] = file.sections() {
        let keys: Vec<u32> = only.entries.keys().copied().collect();
        let contiguous = keys.first() == Some(&0) && keys.windows(2).all(|w| w[1] == w[0] + 1);
        if !contiguous {
            push("7.5.4", "a file that was never updated shall have one subsection starting at 0".into());
        }
    }
    // 7.5.4: the free list is a chain starting and ending at 0.
    check_free_list(file, &mut push);
    // Annex F.
    check_linearization(file, &mut push);
    out
}

fn check_free_list(file: &PdfFile<'_>, push: &mut impl FnMut(&'static str, String)) {
    let xref = file.xref();
    let mut seen = std::collections::BTreeSet::new();
    let mut current = 0u64;
    loop {
        let Some(&XrefEntry::Free { next, .. }) = u32::try_from(current).ok().and_then(|n| xref.get(&n)) else {
            push("7.5.4", format!("free list reaches object {current}, which is not a free entry"));
            return;
        };
        if next == 0 {
            break;
        }
        if !seen.insert(next) {
            push("7.5.4", "the free list contains a cycle that does not return to object 0".into());
            return;
        }
        current = next;
    }
    // Free entries outside the list shall link to 0 with generation 65535.
    for (&n, entry) in xref {
        if let XrefEntry::Free { next, generation } = entry
            && n != 0
            && !seen.contains(&u64::from(n))
            && !(*next == 0 && *generation == MAX_GENERATION)
        {
            push("7.5.4", format!("free object {n} is neither in the free list nor marked 65535 linking to 0"));
        }
    }
}
