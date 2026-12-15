//! Values of the standard structure attributes (ISO 32000-2 14.8.5, Tables
//! 378 to 385, and WTPDF 8.2.5.14.2): types, defaults and inheritance.

use telchar_syntax::{Dictionary, Object};

/// What an attribute may have as its value.
enum Value {
    Names(&'static [&'static str]),
    AnyName,
    Number,
    NonNegative,
    Integer,
    /// An integer of at least 1.
    Count,
    Boolean,
    Text,
    Bytes,
    ByteList,
    Rectangle,
    /// Three numbers from 0 to 1.
    Color,
    /// A multiple of 90 from -180 to 360, or `Auto`.
    Angle,
    /// A number or one of these names.
    NumberOr(&'static [&'static str]),
    /// A number or an array of numbers.
    Numbers,
    /// One value, or an array of four, each of which can be null.
    Edges(&'static Value),
    /// One value, or an array of four.
    Four(&'static Value),
}

/// The value that is assumed if the attribute is missing.
#[derive(Clone, Copy)]
enum Assumed {
    /// None, or one that depends on other things.
    None,
    Name(&'static str),
    Integer(i64),
    False,
}

/// How an attribute passes to the children of an element (Table 377).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inheritance {
    No,
    Yes,
    /// Only to inline elements directly within inline elements.
    Inline,
}

struct Rule {
    owner: &'static str,
    key: &'static str,
    table: &'static str,
    value: Value,
    inheritance: Inheritance,
    default: Assumed,
}

const fn rule(
    owner: &'static str,
    key: &'static str,
    table: &'static str,
    value: Value,
    inheritance: Inheritance,
    default: Assumed,
) -> Rule {
    Rule { owner, key, table, value, inheritance, default }
}

const EDGE_STYLES: Value =
    Value::Names(&["None", "Hidden", "Dotted", "Dashed", "Solid", "Double", "Groove", "Ridge", "Inset", "Outset"]);

/// `Checked` and its deprecated spelling (Table 383).
const STATES: &[&str] = &["on", "off", "neutral"];

use Assumed as Of;
use Inheritance::{Inline, No, Yes};
use Value as V;

const ZERO: Of = Of::Integer(0);

#[rustfmt::skip]
const RULES: [Rule; 49] = [
    rule("Layout", "Placement", "Table 378", V::Names(&["Block", "Inline", "Before", "Start", "End"]), No, Of::None),
    rule("Layout", "WritingMode", "Table 378",
        V::Names(&["LrTb", "RlTb", "TbRl", "TbLr", "LrBt", "RlBt", "BtRl", "BtLr"]), Yes, Of::Name("LrTb")),
    rule("Layout", "BackgroundColor", "Table 378", V::Color, No, Of::None),
    rule("Layout", "BorderColor", "Table 378", V::Edges(&V::Color), Yes, Of::None),
    rule("Layout", "BorderStyle", "Table 378", V::Edges(&EDGE_STYLES), No, Of::Name("None")),
    rule("Layout", "BorderThickness", "Table 378", V::Edges(&V::NonNegative), Yes, ZERO),
    rule("Layout", "Padding", "Table 378", V::Four(&V::Number), No, ZERO),
    rule("Layout", "Color", "Table 378", V::Color, Yes, Of::None),
    rule("Layout", "SpaceBefore", "Table 379", V::Number, No, ZERO),
    rule("Layout", "SpaceAfter", "Table 379", V::Number, No, ZERO),
    rule("Layout", "StartIndent", "Table 379", V::Number, Yes, ZERO),
    rule("Layout", "EndIndent", "Table 379", V::Number, Yes, ZERO),
    rule("Layout", "TextIndent", "Table 379", V::Number, Yes, ZERO),
    rule("Layout", "TextAlign", "Table 379", V::Names(&["Start", "Center", "End", "Justify"]), Yes, Of::Name("Start")),
    rule("Layout", "BBox", "Table 379", V::Rectangle, No, Of::None),
    rule("Layout", "Width", "Table 379", V::NumberOr(&["Auto"]), No, Of::Name("Auto")),
    rule("Layout", "Height", "Table 379", V::NumberOr(&["Auto"]), No, Of::Name("Auto")),
    rule("Layout", "BlockAlign", "Table 379",
        V::Names(&["Before", "Middle", "After", "Justify"]), Yes, Of::Name("Before")),
    rule("Layout", "InlineAlign", "Table 379", V::Names(&["Start", "Center", "End"]), Yes, Of::Name("Start")),
    rule("Layout", "TBorderStyle", "Table 379", V::Edges(&EDGE_STYLES), Yes, Of::Name("None")),
    rule("Layout", "TPadding", "Table 379", V::Four(&V::Integer), Yes, ZERO),
    rule("Layout", "BaselineShift", "Table 380", V::Number, No, ZERO),
    rule("Layout", "LineHeight", "Table 380", V::NumberOr(&["Normal", "Auto"]), Yes, Of::Name("Normal")),
    rule("Layout", "TextPosition", "Table 380", V::Names(&["Sup", "Sub", "Normal"]), Yes, Of::Name("Normal")),
    rule("Layout", "TextDecorationColor", "Table 380", V::Color, Yes, Of::None),
    rule("Layout", "TextDecorationThickness", "Table 380", V::NonNegative, Yes, Of::None),
    rule("Layout", "TextDecorationType", "Table 380",
        V::Names(&["None", "Underline", "Overline", "LineThrough"]), Inline, Of::Name("None")),
    rule("Layout", "RubyAlign", "Table 380",
        V::Names(&["Start", "Center", "End", "Justify", "Distribute"]), Yes, Of::Name("Distribute")),
    rule("Layout", "RubyPosition", "Table 380",
        V::Names(&["Before", "After", "Warichu", "Inline"]), Yes, Of::Name("Before")),
    rule("Layout", "GlyphOrientationVertical", "Table 380", V::Angle, Yes, Of::Name("Auto")),
    rule("Layout", "ColumnCount", "Table 381", V::Count, No, Of::Integer(1)),
    rule("Layout", "ColumnGap", "Table 381", V::Numbers, No, Of::None),
    rule("Layout", "ColumnWidths", "Table 381", V::Numbers, No, Of::None),
    rule("List", "ListNumbering", "Table 382", V::Names(&[
        "None", "Unordered", "Description", "Disc", "Circle", "Square", "Ordered", "Decimal", "UpperRoman",
        "LowerRoman", "UpperAlpha", "LowerAlpha",
    ]), Yes, Of::Name("None")),
    rule("List", "ContinuedList", "Table 382", V::Boolean, No, Of::False),
    rule("List", "ContinuedFrom", "Table 382", V::Bytes, No, Of::None),
    rule("PrintField", "Role", "Table 383", V::Names(&["rb", "cb", "pb", "tv", "lb"]), No, Of::None),
    rule("PrintField", "Checked", "Table 383", V::Names(STATES), No, Of::Name("off")),
    rule("PrintField", "checked", "Table 383", V::Names(STATES), No, Of::Name("off")),
    rule("PrintField", "Desc", "Table 383", V::Text, No, Of::None),
    rule("Table", "RowSpan", "Table 384", V::Count, No, Of::Integer(1)),
    rule("Table", "ColSpan", "Table 384", V::Count, No, Of::Integer(1)),
    rule("Table", "Headers", "Table 384", V::ByteList, No, Of::None),
    rule("Table", "Scope", "Table 384", V::Names(&["Row", "Column", "Both"]), No, Of::None),
    rule("Table", "Summary", "Table 384", V::Text, No, Of::None),
    rule("Table", "Short", "Table 384", V::Text, No, Of::None),
    rule("Artifact", "Type", "Table 385", V::Names(&["Pagination", "Layout", "Page", "Inline"]), No, Of::None),
    rule("Artifact", "BBox", "Table 385", V::Rectangle, No, Of::None),
    rule("Artifact", "Subtype", "Table 385", V::AnyName, No, Of::None),
];

impl Value {
    fn accepts(&self, o: &Object) -> bool {
        let is = |names: &[&str]| o.as_name().is_some_and(|n| names.iter().any(|name| *n == **name));
        let number = o.as_number().filter(|v| v.is_finite());
        let four = |value: &Self, null: bool| {
            let each = |v: &Object| value.accepts(v) || null && *v == Object::Null;
            value.accepts(o) || o.as_array().is_some_and(|a| a.len() == 4 && a.iter().all(each))
        };
        match self {
            Self::Names(names) => is(names),
            Self::AnyName => o.as_name().is_some(),
            Self::Number => number.is_some(),
            Self::NonNegative => number.is_some_and(|v| v >= 0.0),
            Self::Integer => o.as_integer().is_some(),
            Self::Count => o.as_integer().is_some_and(|v| v >= 1),
            Self::Boolean => matches!(o, Object::Boolean(_)),
            Self::Text | Self::Bytes => matches!(o, Object::String(_)),
            Self::ByteList => o.as_array().is_some_and(|a| a.iter().all(|s| matches!(s, Object::String(_)))),
            Self::Rectangle => crate::geometry::Rect::from_object(o).is_ok(),
            Self::Color => {
                let component = |v: &Object| v.as_number().is_some_and(|v| (0.0..=1.0).contains(&v));
                o.as_array().is_some_and(|a| a.len() == 3 && a.iter().all(component))
            }
            Self::Angle => is(&["Auto"]) || o.as_integer().is_some_and(|v| (-180..=360).contains(&v) && v % 90 == 0),
            Self::NumberOr(names) => number.is_some() || is(names),
            Self::Numbers => {
                number.is_some()
                    || o.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|v| v.as_number().is_some()))
            }
            Self::Edges(value) => four(value, true),
            Self::Four(value) => four(value, false),
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Names(names) => format!("shall be {}", names.join(", ")),
            Self::AnyName => "shall be a name".into(),
            Self::Number => "shall be a number".into(),
            Self::NonNegative => "shall be a number that is not negative".into(),
            Self::Integer => "shall be an integer".into(),
            Self::Count => "shall be an integer of at least 1".into(),
            Self::Boolean => "shall be true or false".into(),
            Self::Text => "shall be a text string".into(),
            Self::Bytes => "shall be a byte string".into(),
            Self::ByteList => "shall be an array of byte strings".into(),
            Self::Rectangle => "shall be a rectangle".into(),
            Self::Color => "shall be an array of three numbers from 0.0 to 1.0".into(),
            Self::Angle => "shall be Auto or a multiple of 90 from -180 to 360".into(),
            Self::NumberOr(names) => format!("shall be a number or {}", names.join(" or ")),
            Self::Numbers => "shall be a number or an array of numbers".into(),
            Self::Edges(value) => format!("{}, or an array of four such values or null", value.describe()),
            Self::Four(value) => format!("{}, or an array of four such values", value.describe()),
        }
    }
}

fn find(owner: &str, key: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.owner == owner && r.key == key)
}

/// Whether children get the attribute from their parents.
pub(crate) fn inheritance(owner: &str, key: &str) -> Inheritance {
    find(owner, key).map_or(Inheritance::No, |r| r.inheritance)
}

/// The value of an attribute that is not given, if the standard has one that
/// does not depend on anything else.
pub(crate) fn default(owner: &str, key: &str) -> Option<Object> {
    match find(owner, key)?.default {
        Assumed::None => None,
        Assumed::Name(name) => Some(Object::name(name)),
        Assumed::Integer(v) => Some(Object::Integer(v)),
        Assumed::False => Some(Object::Boolean(false)),
    }
}

/// What is wrong with the values of an attribute object, with the clause.
/// The values shall be direct objects, except for `NS`.
pub(crate) fn problems(d: &Dictionary) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let owner = match d.get("O") {
        Some(Object::Name(owner)) => owner,
        Some(_) => return vec![("14.7.6.1", "the owner O of an attribute object shall be a name (Table 360)".into())],
        None => return vec![("14.7.6.1", "an attribute object shall have an owner O (Table 360)".into())],
    };
    let in_namespace = *owner == "NSO";
    match d.get("NS") {
        None if in_namespace => out.push(("14.7.6.1", "the owner NSO requires NS (Table 360)".into())),
        Some(Object::Reference(_)) if in_namespace => {}
        Some(_) if in_namespace => out.push(("14.7.6.1", "NS shall be an indirect reference (Table 360)".into())),
        Some(_) => out.push(("14.7.6.1", "NS is only permitted for the owner NSO (Table 360)".into())),
        None => {}
    }
    if *owner == "UserProperties" {
        user_properties(d, &mut out);
    }
    for rule in RULES.iter().filter(|r| *owner == r.owner) {
        if d.get(rule.key).is_some_and(|v| !rule.value.accepts(v)) {
            out.push(("14.8.5", format!("the attribute {} {} ({})", rule.key, rule.value.describe(), rule.table)));
        }
    }
    if *owner == "FENote"
        && let Some(note) = d.get("NoteType")
        && !Value::Names(&["Footnote", "Endnote", "None"]).accepts(note)
    {
        out.push(("WTPDF 8.2.5.14.2", "the attribute NoteType shall be Footnote, Endnote or None".into()));
    }
    out
}

/// Tables 361 and 362.
fn user_properties(d: &Dictionary, out: &mut Vec<(&'static str, String)>) {
    let mut push = |m: &str| out.push(("14.7.6.4", m.into()));
    let Some(Object::Array(properties)) = d.get("P") else {
        return push("user properties shall have an array P (Table 361)");
    };
    for property in properties {
        let Object::Dictionary(property) = property else {
            push("a user property shall be a dictionary (Table 361)");
            continue;
        };
        if !matches!(property.get("N"), Some(Object::String(_))) {
            push("a user property shall have a name N (Table 362)");
        }
        if property.get("V").is_none_or(|v| *v == Object::Null) {
            push("a user property shall have a value V (Table 362)");
        }
        if property.get("F").is_some_and(|f| !matches!(f, Object::String(_))) {
            push("F of a user property shall be a text string (Table 362)");
        }
        if property.get("H").is_some_and(|h| !matches!(h, Object::Boolean(_))) {
            push("H of a user property shall be true or false (Table 362)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(key: &'static str, value: impl Into<Object>) -> usize {
        problems(&Dictionary::new().with("O", Object::name("Layout")).with(key, value)).len()
    }

    #[test]
    fn values() {
        let numbers = |v: &[f64]| Object::Array(v.iter().map(|&v| Object::Real(v)).collect());
        for (key, good, bad) in [
            ("WritingMode", Object::name("TbRl"), Object::name("TbTb")),
            ("BackgroundColor", numbers(&[0.0, 0.5, 1.0]), numbers(&[0.0, 0.5, 1.1])),
            ("BorderColor", numbers(&[0.0, 0.5, 1.0]), numbers(&[0.0, 0.5, 1.0, 0.0])),
            (
                "BorderColor",
                Object::Array(vec![Object::Null, numbers(&[0.0, 0.0, 0.0]), Object::Null, Object::Null]),
                Object::Array(vec![Object::Null; 3]),
            ),
            ("BorderStyle", Object::name("Ridge"), Object::name("Wavy")),
            ("BorderThickness", numbers(&[0.0, 1.0, 2.0, 3.0]), numbers(&[-1.0, 1.0, 2.0, 3.0])),
            ("Padding", Object::Real(-1.5), Object::Array(vec![Object::Null; 4])),
            ("TPadding", Object::Integer(2), Object::Real(2.5)),
            ("Width", Object::name("Auto"), Object::name("Normal")),
            ("LineHeight", Object::name("Normal"), Object::Boolean(true)),
            ("GlyphOrientationVertical", Object::Integer(-90), Object::Integer(45)),
            ("GlyphOrientationVertical", Object::name("Auto"), Object::Integer(450)),
            ("ColumnCount", Object::Integer(2), Object::Integer(0)),
            ("ColumnWidths", numbers(&[100.0, 200.0]), Object::Array(Vec::new())),
            ("BBox", numbers(&[0.0, 0.0, 5.0, 5.0]), numbers(&[0.0, 0.0, 5.0])),
        ] {
            assert_eq!(layout(key, good), 0, "{key}");
            assert_eq!(layout(key, bad), 1, "{key}");
        }
        // Attributes of other owners are not looked at.
        assert_eq!(layout("RowSpan", 0), 0);
    }

    #[test]
    fn owners() {
        let count = |d: Dictionary| problems(&d).len();
        assert_eq!(count(Dictionary::new()), 1);
        assert_eq!(count(Dictionary::new().with("O", 1)), 1);
        assert_eq!(count(Dictionary::new().with("O", Object::name("NSO"))), 1);
        assert_eq!(count(Dictionary::new().with("O", Object::name("CSS-2")).with("color", 1)), 0);
        assert_eq!(count(Dictionary::new().with("O", Object::name("CSS-2")).with("NS", 1)), 1);
        assert_eq!(count(Dictionary::new().with("O", Object::name("UserProperties"))), 1);
        assert_eq!(default("Layout", "LineHeight"), Some(Object::name("Normal")));
        assert_eq!(default("Layout", "Color"), None);
        assert_eq!(default("CSS-2", "color"), None);
        assert_eq!(inheritance("Layout", "Color"), Inheritance::Yes);
        assert_eq!(inheritance("List", "ContinuedList"), Inheritance::No);
    }
}
