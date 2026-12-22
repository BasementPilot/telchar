//! Standard structure types (ISO 32000-2 14.8.4 and, for the types that only
//! exist in PDF 1.7, ISO/TS 32005), their namespaces (14.8.6) and the
//! parent-child rules (Annex L, ISO/TS 32005 7.2).

use crate::structure_rules::{RULES, TYPES};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;

/// Name of the standard structure namespace for PDF 2.0 (14.8.6.1).
pub const NAMESPACE_PDF_2_0: &str = "http://iso.org/pdf2/ssn";
/// Name of the standard structure namespace for PDF 1.7, the default (14.8.6.1).
pub const NAMESPACE_PDF_1_7: &str = "http://iso.org/pdf/ssn";
/// Name of the MathML 3.0 namespace (14.8.6.3).
pub const NAMESPACE_MATHML: &str = "http://www.w3.org/1998/Math/MathML";

macro_rules! standard_types {
    ($($variant:ident $name:literal $doc:literal),* $(,)?) => {
        /// A standard structure type.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum StandardType {
            $(#[doc = $doc] $variant,)*
            /// `Hn`: a heading of level n (1 or greater).
            Heading(u32),
        }

        impl StandardType {
            /// The structure type name, for example `LBody` or `H2`.
            #[must_use]
            pub fn name(self) -> Cow<'static, str> {
                match self {
                    $(Self::$variant => Cow::Borrowed($name),)*
                    Self::Heading(n) => Cow::Owned(format!("H{n}")),
                }
            }

            fn by_name(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)*
                    _ => {
                        // "H" and digits without leading zeros (Table 366).
                        let digits = name.strip_prefix('H')?;
                        let valid = digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0');
                        valid.then(|| digits.parse().ok().map(Self::Heading)).flatten()
                    }
                }
            }
        }
    };
}

standard_types! {
    Document "Document" "A logical document.",
    DocumentFragment "DocumentFragment" "A fragment of another document (PDF 2.0).",
    Part "Part" "A grouping without regard to hierarchy.",
    Div "Div" "A grouping without semantics.",
    Art "Art" "A self-contained article (PDF 1.7).",
    Sect "Sect" "A section.",
    Toc "TOC" "A table of contents (PDF 1.7).",
    Toci "TOCI" "A table of contents item (PDF 1.7).",
    Aside "Aside" "Content outside the main flow (PDF 2.0).",
    BlockQuote "BlockQuote" "A block quotation (PDF 1.7).",
    NonStruct "NonStruct" "A grouping without structural significance.",
    Private "Private" "Private content of the producing application (PDF 1.7).",
    Title "Title" "The title of a document or high-level division (PDF 2.0).",
    Sub "Sub" "A subdivision of a block, such as a line (PDF 2.0).",
    P "P" "A paragraph.",
    Note "Note" "A note (PDF 1.7); prefer `FENote`.",
    Code "Code" "Computer program text (PDF 1.7).",
    H "H" "A heading whose level follows from nesting.",
    Lbl "Lbl" "A label, such as a list number.",
    Em "Em" "Emphasis (PDF 2.0).",
    Strong "Strong" "Strong importance (PDF 2.0).",
    Span "Span" "A generic inline portion of content.",
    Quote "Quote" "An inline quotation (PDF 1.7).",
    Link "Link" "Content associated with a link annotation.",
    Reference "Reference" "A citation of content elsewhere in the document (PDF 1.7).",
    Annot "Annot" "Content associated with other annotations.",
    Form "Form" "A form field.",
    Ruby "Ruby" "A ruby assembly.",
    Rb "RB" "Ruby base text.",
    Rt "RT" "Ruby annotation text.",
    Rp "RP" "Ruby punctuation.",
    Warichu "Warichu" "A warichu assembly.",
    Wt "WT" "Warichu text.",
    Wp "WP" "Warichu punctuation.",
    FENote "FENote" "A footnote or endnote (PDF 2.0).",
    Index "Index" "An index (PDF 1.7).",
    L "L" "A list.",
    Li "LI" "A list item.",
    LBody "LBody" "The body of a list item.",
    BibEntry "BibEntry" "A bibliography entry (PDF 1.7).",
    Table "Table" "A table.",
    Tr "TR" "A table row.",
    Th "TH" "A table header cell.",
    Td "TD" "A table data cell.",
    THead "THead" "The header rows of a table.",
    TBody "TBody" "The body rows of a table.",
    TFoot "TFoot" "The footer rows of a table.",
    Caption "Caption" "A caption.",
    Figure "Figure" "Graphical content.",
    Formula "Formula" "A formula.",
    Artifact "Artifact" "Artifact content with context in the structure (PDF 2.0).",
}

impl StandardType {
    /// Whether the type exists only in the PDF 1.7 namespace (Annex M).
    #[must_use]
    pub fn is_pdf_1_7_only(self) -> bool {
        matches!(
            self,
            Self::Art
                | Self::BlockQuote
                | Self::Toc
                | Self::Toci
                | Self::Index
                | Self::Private
                | Self::Quote
                | Self::Note
                | Self::Reference
                | Self::BibEntry
                | Self::Code
        )
    }

    /// Whether the type exists only in the PDF 2.0 namespace (Annex M).
    #[must_use]
    pub fn is_pdf_2_0_only(self) -> bool {
        matches!(
            self,
            Self::DocumentFragment
                | Self::Aside
                | Self::Title
                | Self::FENote
                | Self::Sub
                | Self::Em
                | Self::Strong
                | Self::Artifact
                | Self::Heading(7..)
        )
    }

    /// The namespace to write: PDF 2.0 unless the type only exists in PDF 1.7
    /// (ISO/TS 32005 5.3-5.5).
    #[must_use]
    pub fn namespace(self) -> &'static str {
        if self.is_pdf_1_7_only() { NAMESPACE_PDF_1_7 } else { NAMESPACE_PDF_2_0 }
    }

    /// The type that stands for this one in files before PDF 2.0: itself, or
    /// the nearest one of PDF 1.7 (14.7.3). `None` for
    /// [`StandardType::Artifact`], as artifacts are not in their structure.
    #[must_use]
    pub fn in_pdf_1_7(self) -> Option<Self> {
        Some(match self {
            Self::DocumentFragment => Self::Part,
            Self::Aside => Self::Div,
            Self::Title => Self::P,
            Self::FENote => Self::Note,
            Self::Sub | Self::Em | Self::Strong => Self::Span,
            Self::Heading(7..) => Self::Heading(6),
            Self::Artifact => return None,
            other => other,
        })
    }

    /// The standard type called `name` in `namespace`, if there is one.
    #[must_use]
    pub fn from_name(name: &str, namespace: &str) -> Option<Self> {
        let t = Self::by_name(name)?;
        let defined = match namespace {
            NAMESPACE_PDF_2_0 => !t.is_pdf_1_7_only(),
            NAMESPACE_PDF_1_7 => !t.is_pdf_2_0_only(),
            _ => false,
        };
        defined.then_some(t)
    }

    fn rule_index(self) -> Option<usize> {
        let name = if matches!(self, Self::Heading(_)) { Cow::Borrowed("Hn") } else { self.name() };
        TYPES.iter().position(|t| *t == name)
    }

    /// Whether containment follows the enclosing element (Table 365).
    fn is_transparent(self) -> bool {
        matches!(self, Self::Part | Self::Div | Self::NonStruct)
    }
}

/// A structure element as seen by the rules.
#[derive(Debug)]
pub(crate) struct RuleNode {
    /// The standard type after role mapping; `None` for other types (MathML).
    pub(crate) standard: Option<StandardType>,
    pub(crate) parent: Option<usize>,
    pub(crate) kids: Vec<RuleKid>,
}

/// A child as seen by the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleKid {
    Element(usize),
    Content,
}

/// A violated rule: the element (or `None` for the structure tree root), the
/// clause and an explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Violation {
    pub(crate) element: Option<usize>,
    pub(crate) clause: &'static str,
    pub(crate) message: String,
}

struct Rules<'n> {
    nodes: &'n [RuleNode],
    /// The results for elements whose rules depend on those around them, so
    /// that deeply nested ones are not followed again and again.
    codes: RefCell<BTreeMap<(usize, usize), Code>>,
    grouping: RefCell<BTreeMap<usize, bool>>,
}

/// A rule and the element that has it; `None` for the structure tree root.
type Code = Option<(u8, Option<usize>)>;

impl Rules<'_> {
    fn standard(&self, i: usize) -> Option<StandardType> {
        self.nodes[i].standard
    }

    /// The rule for child column `column` in element `parent`, after resolving
    /// the types that inherit their containment rules. `None` if unknown.
    fn code(&self, parent: Option<usize>, column: usize) -> Code {
        let Some(mut current) = parent else { return Some((RULES[0][column], None)) };
        let mut passed = Vec::new();
        let code = loop {
            if let Some(known) = self.codes.borrow().get(&(current, column)) {
                break *known;
            }
            let Some(t) = self.standard(current) else { break None };
            let Some(row) = t.rule_index() else { break None };
            let code = RULES[row + 1][column];
            if code != b'd' || !t.is_transparent() {
                break Some((code, Some(current)));
            }
            // Part, Div and NonStruct inherit the rules of their parent.
            passed.push((current, column));
            let Some(p) = self.nodes[current].parent else { break None };
            current = p;
        };
        self.codes.borrow_mut().extend(passed.into_iter().map(|place| (place, code)));
        code
    }

    /// Whether element `i` is used as a grouping level element: it encloses
    /// no content itself and is not inside a block or inline level element
    /// (14.8.4.1, 14.8.4.2).
    fn used_as_grouping(&self, i: usize) -> bool {
        let mut passed = Vec::new();
        let mut current = i;
        let is_grouping = loop {
            if let Some(known) = self.grouping.borrow().get(&current) {
                break *known;
            }
            passed.push(current);
            if self.nodes[current].kids.contains(&RuleKid::Content) {
                break false;
            }
            let Some(p) = self.nodes[current].parent else { break true };
            match self.standard(p) {
                Some(
                    StandardType::Document
                    | StandardType::DocumentFragment
                    | StandardType::Art
                    | StandardType::Sect
                    | StandardType::Aside
                    | StandardType::BlockQuote
                    | StandardType::Private
                    | StandardType::Index,
                ) => break true,
                Some(
                    StandardType::Part
                    | StandardType::Div
                    | StandardType::NonStruct
                    | StandardType::Link
                    | StandardType::Annot
                    | StandardType::Form
                    | StandardType::Note
                    | StandardType::FENote
                    | StandardType::Title
                    | StandardType::Caption
                    | StandardType::Figure
                    | StandardType::Formula
                    | StandardType::Artifact,
                ) => current = p,
                _ => break false,
            }
        };
        self.grouping.borrow_mut().extend(passed.into_iter().map(|i| (i, is_grouping)));
        is_grouping
    }

    fn label(&self, i: Option<usize>) -> String {
        match i.map(|i| self.standard(i)) {
            None => "the structure tree root".into(),
            Some(Some(t)) => t.name().into_owned(),
            Some(None) => "an element without standard type".into(),
        }
    }

    fn check_children(&self, parent: Option<usize>, kids: &[RuleKid], out: &mut Vec<Violation>) {
        let mut seen: Vec<(usize, u32)> = Vec::new();
        for kid in kids {
            let (column, child) = match *kid {
                RuleKid::Content => (TYPES.len(), None),
                RuleKid::Element(i) => match self.standard(i).and_then(StandardType::rule_index) {
                    Some(c) => (c, Some(i)),
                    None => continue,
                },
            };
            let Some((code, effective)) = self.code(parent, column) else { continue };
            let what = child.map_or_else(|| "content items".into(), |c| self.label(Some(c)));
            let involves_1_7 = [child, effective]
                .into_iter()
                .flatten()
                .any(|i| self.standard(i).is_some_and(StandardType::is_pdf_1_7_only));
            let clause = if involves_1_7 { "ISO/TS 32005 7.2" } else { "Annex L" };
            let count = match seen.iter_mut().find(|(c, _)| *c == column) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    seen.push((column, 1));
                    1
                }
            };
            let problem = match code {
                b'.' => Some("shall not occur in"),
                b'*' if !effective.is_some_and(|p| self.used_as_grouping(p)) => {
                    Some("shall only occur at grouping level in")
                }
                b'1' | b'=' if count == 2 => Some("shall not occur more than once in"),
                _ => None,
            };
            if let Some(p) = problem {
                out.push(Violation {
                    element: child.or(parent),
                    clause,
                    message: format!("{what} {p} {}", self.label(effective.or(parent))),
                });
            }
        }
    }

    fn check_sequences(&self, i: usize, out: &mut Vec<Violation>) {
        let types: Vec<Option<StandardType>> = self.nodes[i]
            .kids
            .iter()
            .filter_map(|k| if let RuleKid::Element(c) = k { Some(self.standard(*c)) } else { None })
            .collect();
        let mut push = |clause, message: String| out.push(Violation { element: Some(i), clause, message });
        let last = types.len().saturating_sub(1);
        if types.iter().enumerate().any(|(k, t)| *t == Some(StandardType::Caption) && k != 0 && k != last) {
            push("14.8.4.8.4", "Caption shall be the first or last structure element in its parent".into());
        }
        let assembly: Vec<StandardType> =
            types.into_iter().flatten().filter(|t| *t != StandardType::Artifact).collect();
        use StandardType::{Rb, Rp, Rt, Wp, Wt};
        match self.standard(i) {
            Some(StandardType::Ruby) if assembly != [Rb, Rt] && assembly != [Rb, Rp, Rt, Rp] => {
                push("14.8.4.7.3", "Ruby shall contain RB RT or RB RP RT RP".into());
            }
            Some(StandardType::Warichu) if assembly != [Wp, Wt, Wp] => {
                push("14.8.4.7.3", "Warichu shall contain WP WT WP".into());
            }
            _ => {}
        }
    }

    /// Within each Document or DocumentFragment all headings are either Hn
    /// or H (14.8.4.3).
    fn check_headings(&self, out: &mut Vec<Violation>) {
        let mut kinds: BTreeMap<Option<usize>, (bool, bool)> = BTreeMap::new();
        // The documents that elements with headings in them are in.
        let mut scopes: BTreeMap<usize, Option<usize>> = BTreeMap::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let numbered = match node.standard {
                Some(StandardType::Heading(_)) => true,
                Some(StandardType::H) => false,
                _ => continue,
            };
            let mut scope = node.parent;
            let mut passed = Vec::new();
            while let Some(p) = scope
                && !matches!(self.standard(p), Some(StandardType::Document | StandardType::DocumentFragment))
            {
                if let Some(known) = scopes.get(&p) {
                    scope = *known;
                    break;
                }
                passed.push(p);
                scope = self.nodes[p].parent;
            }
            scopes.extend(passed.into_iter().map(|p| (p, scope)));
            let entry = kinds.entry(scope).or_default();
            let before = *entry;
            if numbered {
                entry.0 = true
            } else {
                entry.1 = true
            }
            if *entry == (true, true) && before != (true, true) {
                out.push(Violation {
                    element: Some(i),
                    clause: "14.8.4.3",
                    message: "headings within a document shall be either Hn or H, not both".into(),
                });
            }
        }
    }
}

/// Checks a structure tree against Annex L, ISO/TS 32005 7.2 and the
/// supplemental rules of 14.8.4. `nodes` must form a tree.
pub(crate) fn check_rules(nodes: &[RuleNode], roots: &[usize]) -> Vec<Violation> {
    let rules = Rules { nodes, codes: RefCell::default(), grouping: RefCell::default() };
    let mut out = Vec::new();
    if roots.len() != 1 || nodes[roots[0]].standard != Some(StandardType::Document) {
        out.push(Violation {
            element: None,
            clause: "Annex L",
            message: "the structure tree root shall contain exactly one Document element".into(),
        });
    }
    for (i, node) in nodes.iter().enumerate() {
        rules.check_children(Some(i), &node.kids, &mut out);
        rules.check_sequences(i, &mut out);
    }
    rules.check_headings(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use StandardType as T;

    /// Builds nodes from (type, parent) pairs; `content` elements get a content item.
    fn tree(spec: &[(T, Option<usize>)], content: &[usize]) -> Vec<Violation> {
        let mut nodes: Vec<RuleNode> = Vec::new();
        for (i, &(t, parent)) in spec.iter().enumerate() {
            nodes.push(RuleNode { standard: Some(t), parent, kids: Vec::new() });
            if let Some(p) = parent {
                nodes[p].kids.push(RuleKid::Element(i));
            }
        }
        for &c in content {
            nodes[c].kids.push(RuleKid::Content);
        }
        check_rules(&nodes, &[0])
    }

    #[test]
    fn every_type_has_a_rule_and_a_round_trip_name() {
        for name in TYPES {
            let name = if name == "Hn" { "H3" } else { name };
            let t = T::by_name(name).unwrap();
            assert_eq!(t.name(), name);
            assert!(t.rule_index().is_some(), "{name}");
            assert_eq!(T::from_name(name, t.namespace()), Some(t));
        }
        assert_eq!(T::from_name("H12", NAMESPACE_PDF_2_0), Some(T::Heading(12)));
        assert_eq!(T::from_name("H7", NAMESPACE_PDF_1_7), None);
        for bad in ["H0", "H07", "h1", "H-1", "H1a", "H_7", "", "Chapter", "H99999999999"] {
            assert_eq!(T::by_name(bad), None, "{bad}");
        }
        assert_eq!(T::from_name("TOC", NAMESPACE_PDF_2_0), None);
        assert_eq!(T::from_name("Aside", NAMESPACE_PDF_1_7), None);
        assert_eq!(T::from_name("P", NAMESPACE_MATHML), None);
    }

    #[test]
    fn valid_trees() {
        let ok = tree(
            &[
                (T::Document, None),
                (T::Sect, Some(0)),
                (T::Heading(1), Some(1)),
                (T::P, Some(1)),
                (T::Link, Some(3)),
                (T::L, Some(1)),
                (T::NonStruct, Some(5)),
                (T::Li, Some(6)),
                (T::Lbl, Some(7)),
                (T::LBody, Some(7)),
                (T::Toc, Some(0)),
                (T::Toci, Some(10)),
                (T::Reference, Some(11)),
            ],
            &[2, 3, 4, 8, 9, 12],
        );
        assert_eq!(ok, vec![]);
    }

    #[test]
    fn annex_l_violations() {
        let one = |spec: &[(T, Option<usize>)], content: &[usize]| {
            let v = tree(spec, content);
            assert_eq!(v.len(), 1, "{v:?}");
            (v[0].clause, v[0].message.clone())
        };
        assert_eq!(one(&[(T::Document, None), (T::Li, Some(0))], &[]).1, "LI shall not occur in Document");
        assert_eq!(one(&[(T::Document, None)], &[0]).1, "content items shall not occur in Document");
        // Div inherits the rules of its parent (Table 365).
        let v = one(&[(T::Document, None), (T::Div, Some(0)), (T::Td, Some(1))], &[]);
        assert_eq!(v.1, "TD shall not occur in Document");
        let v = one(&[(T::Document, None), (T::Toc, Some(0)), (T::P, Some(1))], &[]);
        assert_eq!(v, ("ISO/TS 32005 7.2", "P shall not occur in TOC".into()));
        let table = [(T::Document, None), (T::Table, Some(0)), (T::THead, Some(1)), (T::THead, Some(1))];
        assert!(one(&table, &[]).1.contains("more than once"));
        assert!(one(&[(T::P, None)], &[]).1.contains("exactly one Document"));
    }

    /// Cells marked with an asterisk depend on how the parent is used.
    #[test]
    fn grouping_level_use() {
        // A Link at grouping level may enclose a paragraph ...
        let spec = [(T::Document, None), (T::Link, Some(0)), (T::P, Some(1))];
        assert_eq!(tree(&spec, &[2]), vec![]);
        // ... but not when it is inline in a paragraph or encloses content itself.
        let spec = [(T::Document, None), (T::P, Some(0)), (T::Link, Some(1)), (T::P, Some(2))];
        assert_eq!(tree(&spec, &[]).len(), 1);
        let spec = [(T::Document, None), (T::Link, Some(0)), (T::P, Some(1))];
        assert_eq!(tree(&spec, &[1]).len(), 1);
    }

    #[test]
    fn supplemental_rules() {
        let spec =
            [(T::Document, None), (T::Table, Some(0)), (T::Tr, Some(1)), (T::Caption, Some(1)), (T::Tr, Some(1))];
        assert_eq!(tree(&spec, &[])[0].clause, "14.8.4.8.4");
        let ruby = |kids: &[T]| {
            let mut spec = vec![(T::Document, None), (T::P, Some(0)), (T::Ruby, Some(1))];
            spec.extend(kids.iter().map(|&k| (k, Some(2))));
            tree(&spec, &[]).len()
        };
        assert_eq!(ruby(&[T::Rb, T::Rt]), 0);
        assert_eq!(ruby(&[T::Rb, T::Rp, T::Rt, T::Rp]), 0);
        assert_eq!(ruby(&[T::Rt, T::Rb]), 1);
        let spec = [(T::Document, None), (T::H, Some(0)), (T::Sect, Some(0)), (T::Heading(2), Some(2))];
        assert_eq!(tree(&spec, &[])[0].clause, "14.8.4.3");
        // A fragment has its own heading scheme.
        let spec = [(T::Document, None), (T::H, Some(0)), (T::DocumentFragment, Some(0)), (T::Heading(2), Some(2))];
        assert_eq!(tree(&spec, &[]), vec![]);
    }
}
