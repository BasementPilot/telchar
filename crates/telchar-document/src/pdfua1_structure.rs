//! The rules of PDF/UA-1 for the structure tree: nesting of tables and lists,
//! headings, descriptions and notes (see [`crate::pdfua`]). Part, Div and
//! NonStruct only group: what they contain counts as part of their parent.

use crate::pdfa::Findings;
use crate::pdfua1::{DESCRIPTIONS, HEADINGS, STRUCTURE, TABLES};
use crate::standard::StandardType as T;
use crate::tags::{StructureKid, StructureTree, describe};
use std::collections::BTreeSet;
use telchar_syntax::Object;

/// What an element may contain, and what may contain it. `None`: anything.
fn nesting(t: T) -> (Option<&'static [T]>, Option<&'static [T]>) {
    match t {
        T::Table => (Some(&[T::Tr, T::THead, T::TBody, T::TFoot, T::Caption]), None),
        T::THead | T::TBody | T::TFoot => (Some(&[T::Tr]), Some(&[T::Table])),
        T::Tr => (Some(&[T::Th, T::Td]), Some(&[T::Table, T::THead, T::TBody, T::TFoot])),
        T::Th | T::Td => (None, Some(&[T::Tr])),
        T::L => (Some(&[T::L, T::Li, T::Caption]), None),
        T::Li => (Some(&[T::Lbl, T::LBody]), Some(&[T::L])),
        T::LBody => (None, Some(&[T::Li])),
        T::Toc => (Some(&[T::Toc, T::Toci, T::Caption]), None),
        T::Toci => (None, Some(&[T::Toc])),
        _ => (None, None),
    }
}

fn name_of(t: Option<T>) -> String {
    t.map_or_else(|| "an element without standard type".into(), |t| t.name().into_owned())
}

fn only_groups(t: Option<T>) -> bool {
    matches!(t, Some(T::Part | T::Div | T::NonStruct))
}

/// The children of an element, with those of groups in place of the groups.
fn children(tree: &StructureTree, index: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pending: Vec<usize> = tree.child_elements(index).collect();
    pending.reverse();
    while let Some(i) = pending.pop() {
        if only_groups(tree.elements[i].standard) {
            let at = pending.len();
            pending.extend(tree.child_elements(i));
            pending[at..].reverse();
        } else {
            out.push(i);
        }
    }
    out
}

/// The type of the element that each element is in; `None` for the root.
fn parents(tree: &StructureTree) -> Vec<Option<Option<T>>> {
    let mut out: Vec<Option<Option<T>>> = Vec::with_capacity(tree.elements.len());
    for element in &tree.elements {
        // Parents come before their children.
        out.push(element.parent.and_then(|p| match tree.elements[p].standard {
            standard if only_groups(standard) => out[p],
            standard => Some(standard),
        }));
    }
    out
}

pub(crate) fn check(tree: &StructureTree, found: &mut Findings) {
    headings(tree, found);
    notes(tree, found);
    let all_parents = parents(tree);
    for (i, element) in tree.elements.iter().enumerate() {
        let label = describe(element);
        let Some(standard) = element.standard else { continue };
        // The children of groups count for the element around them.
        let kids = if only_groups(Some(standard)) { Vec::new() } else { children(tree, i) };
        let kids: Vec<Option<T>> = kids.into_iter().map(|k| tree.elements[k].standard).collect();
        let subject = match standard {
            T::Table | T::THead | T::TBody | T::TFoot | T::Tr | T::Th | T::Td => TABLES,
            _ => STRUCTURE,
        };
        let (content, parents) = nesting(standard);
        if let Some(content) = content {
            // Other types have a message of their own.
            for kid in kids.iter().flatten().filter(|k| !content.contains(k)) {
                found.add(subject, format!("{label} shall not contain {}", kid.name()));
            }
        }
        if let Some(parents) = parents {
            let parent = all_parents[i];
            if !parent.flatten().is_some_and(|p| parents.contains(&p)) {
                let within = parent.map_or_else(|| "the structure tree root".into(), name_of);
                found.add(subject, format!("{label} shall not be in {within}"));
            }
        }
        match standard {
            T::L | T::Toc if kids.iter().skip(1).any(|k| *k == Some(T::Caption)) => {
                found.add(subject, format!("a caption of {label} shall be its first element"));
            }
            T::Table => table(tree, i, &label, &kids, found),
            T::Figure | T::Formula => {
                if element.alt.as_ref().is_none_or(String::is_empty) && element.actual_text.is_none() {
                    found.add(DESCRIPTIONS, format!("{label} shall have Alt or ActualText"));
                }
            }
            T::Form => {
                let is_widget = matches!(element.kids.as_slice(), [StructureKid::Object { .. }]);
                if !is_widget && element.attribute("PrintField", "Role").is_none() {
                    let what = "shall have a widget annotation as its only child, or a PrintField Role";
                    found.add(STRUCTURE, format!("{label} {what}"));
                }
            }
            _ => {}
        }
        // Groups would repeat the message of the element around them.
        let has_several = kids.iter().filter(|k| **k == Some(T::H)).count() > 1;
        if has_several && !only_groups(element.standard) {
            found.add(HEADINGS, format!("{label} shall not have several H elements as children"));
        }
    }
}

fn table(tree: &StructureTree, index: usize, label: &str, kids: &[Option<T>], found: &mut Findings) {
    let count = |t: T| kids.iter().filter(|k| **k == Some(t)).count();
    for part in [T::THead, T::TFoot] {
        if count(part) > 1 {
            found.add(TABLES, format!("{label} shall have at most one {}", part.name()));
        }
        if count(part) > 0 && count(T::TBody) == 0 {
            found.add(TABLES, format!("{label} has {}, so it shall have TBody", part.name()));
        }
    }
    if count(T::Caption) > 1 {
        found.add(TABLES, format!("{label} shall have at most one Caption"));
    }
    if kids.iter().enumerate().any(|(n, k)| *k == Some(T::Caption) && n != 0 && n + 1 != kids.len()) {
        found.add(TABLES, format!("a caption of {label} shall be its first or last element"));
    }
    if let Some(reason) = crate::wtpdf_table::irregularity(tree, index, &|i| children(tree, i)) {
        found.add(TABLES, format!("{label} is not regular: {reason}"));
    }
    headers(tree, index, label, found);
}

/// Programs find the header cells of data cells by `Headers` or by `Scope`.
fn headers(tree: &StructureTree, index: usize, label: &str, found: &mut Findings) {
    let parts = children(tree, index).into_iter().flat_map(|i| match tree.elements[i].standard {
        Some(T::THead | T::TBody | T::TFoot) => children(tree, i),
        _ => vec![i],
    });
    let cells: Vec<_> = parts.flat_map(|row| children(tree, row)).map(|i| &tree.elements[i]).collect();
    let (heads, data): (Vec<_>, Vec<_>) = cells.into_iter().partition(|e| e.standard == Some(T::Th));
    let known: BTreeSet<&[u8]> = heads.iter().filter_map(|e| e.element_id.as_deref()).collect();
    let mut without = 0;
    for cell in data.iter().filter(|e| e.standard == Some(T::Td)) {
        let ids = cell.attribute("Table", "Headers").and_then(Object::as_array).unwrap_or_default();
        without += usize::from(ids.is_empty());
        if ids.iter().any(|id| !matches!(id, Object::String(id) if known.contains(id.as_bytes()))) {
            found.add(TABLES, format!("Headers of {} shall have the IDs of header cells of its table", describe(cell)));
        }
    }
    let unclear = heads.iter().filter(|e| e.attribute("Table", "Scope").is_none()).count();
    if without > 0 && unclear > 0 {
        let what = format!("{unclear} header cells have no Scope, and {without} data cells have no Headers");
        found.add(TABLES, format!("{label}: {what}"));
    }
}

/// Levels begin with 1 and no level is left out; or there are only `H`
/// elements, whose level follows from the nesting.
fn headings(tree: &StructureTree, found: &mut Findings) {
    let mut last = 0;
    for element in &tree.elements {
        let Some(T::Heading(level)) = element.standard else { continue };
        if level > last + 1 {
            let what = match last {
                0 => "the first heading shall have level 1".to_owned(),
                _ => format!("levels are left out after a heading of level {last}"),
            };
            found.add(HEADINGS, format!("{}: {what}", describe(element)));
        }
        last = level;
    }
    if last > 0 && tree.elements.iter().any(|e| e.standard == Some(T::H)) {
        found.add(HEADINGS, "the document shall not have both H and headings with levels (H1 to H6)".into());
    }
}

/// Notes have identifiers, so that references can lead to them.
fn notes(tree: &StructureTree, found: &mut Findings) {
    let mut seen = BTreeSet::new();
    for element in tree.elements.iter().filter(|e| e.standard == Some(T::Note)) {
        match element.element_id.as_deref() {
            None | Some([]) => found.add(STRUCTURE, format!("{} shall have an ID", describe(element))),
            Some(id) if !seen.insert(id) => {
                found.add(STRUCTURE, format!("the ID of {} is that of another note", describe(element)));
            }
            Some(_) => {}
        }
    }
}
