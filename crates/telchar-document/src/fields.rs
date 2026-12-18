//! Reading the field tree of interactive forms (ISO 32000-2 12.7.4).
//! [`crate::form_reader`] interprets the types and values.

use std::collections::BTreeSet;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, Result, decode_text_string};

/// Upper bound on form fields, guarding against malicious files.
const MAX_FIELDS: usize = 1_000_000;

/// A node of the field tree with its inherited attributes.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The fully qualified name (12.7.4.2).
    pub name: String,
    /// The field dictionary's identifier.
    pub id: ObjectId,
    /// The field dictionary as stored.
    pub dict: Dictionary,
    /// `FT`, possibly inherited.
    pub field_type: Option<Name>,
    /// `V`, possibly inherited.
    pub value: Option<Object>,
    /// `Ff`, possibly inherited.
    pub flags: i64,
    /// Whether the field has no child fields.
    pub terminal: bool,
    /// Its widget annotations.
    pub widgets: Vec<ObjectId>,
}

impl FormField {
    pub(crate) fn is_signature(&self) -> bool {
        self.terminal && self.field_type.as_ref().is_some_and(|t| *t == "Sig")
    }
}

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, message)
}

/// The interactive form dictionary of a catalog.
pub(crate) fn form(file: &PdfFile<'_>, catalog: &Dictionary) -> Result<Option<Dictionary>> {
    match catalog.get("AcroForm").map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => Ok(None),
        Some(Object::Dictionary(form)) => Ok(Some(form)),
        Some(_) => Err(bad("AcroForm shall be a dictionary (Table 29)")),
    }
}

/// All nodes of the field tree, parents before children.
pub(crate) fn fields(file: &PdfFile<'_>, catalog: &Dictionary) -> Result<Vec<FormField>> {
    struct Pending {
        id: ObjectId,
        parent: Option<ObjectId>,
        prefix: String,
        field_type: Option<Name>,
        value: Option<Object>,
        flags: i64,
    }
    let list = |dict: &Dictionary, key: &str| -> Result<Vec<ObjectId>> {
        match dict.get(key).map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(Vec::new()),
            Some(Object::Array(items)) => items
                .iter()
                .map(|o| {
                    o.as_reference().ok_or_else(|| bad(format!("{key} shall contain indirect references (12.7.4)")))
                })
                .collect(),
            Some(_) => Err(bad(format!("{key} shall be an array (12.7.4)"))),
        }
    };
    let Some(form) = form(file, catalog)? else { return Ok(Vec::new()) };
    let root = |id| Pending { id, parent: None, prefix: String::new(), field_type: None, value: None, flags: 0 };
    let mut pending: Vec<Pending> = list(&form, "Fields")?.into_iter().rev().map(root).collect();
    let mut visited = BTreeSet::new();
    let mut out: Vec<FormField> = Vec::new();
    while let Some(node) = pending.pop() {
        if !visited.insert(node.id) {
            return Err(bad(format!("field {} occurs twice in the field tree (12.7.4)", node.id)));
        }
        if visited.len() > MAX_FIELDS {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many form fields"));
        }
        let dict = file.get_dictionary(node.id)?;
        if dict.contains_key("Parent") && dict.get_reference("Parent") != node.parent {
            return Err(bad(format!("Parent of field {} does not match the field tree (Table 226)", node.id)));
        }
        let name = match dict.get("T").map(|o| file.resolve(o)).transpose()? {
            Some(Object::String(partial)) => {
                let partial = decode_text_string(partial.as_bytes())?.text;
                if node.prefix.is_empty() { partial } else { format!("{}.{partial}", node.prefix) }
            }
            _ => node.prefix,
        };
        let kids = list(&dict, "Kids")?;
        // Children without a partial name are widgets of this field.
        let mut children = Vec::new();
        let mut widgets = Vec::new();
        for kid in kids {
            if file.get_dictionary(kid)?.contains_key("T") { children.push(kid) } else { widgets.push(kid) }
        }
        if dict.get_name("Subtype").is_some_and(|s| *s == "Widget") {
            widgets.push(node.id);
        }
        let field_type = dict.get_name("FT").cloned().or(node.field_type);
        let value = dict.get("V").cloned().or(node.value);
        let flags = dict.get_integer("Ff").unwrap_or(node.flags);
        pending.extend(children.iter().rev().map(|&id| Pending {
            id,
            parent: Some(node.id),
            prefix: name.clone(),
            field_type: field_type.clone(),
            value: value.clone(),
            flags,
        }));
        out.push(FormField {
            name,
            id: node.id,
            terminal: children.is_empty(),
            dict,
            field_type,
            value,
            flags,
            widgets,
        });
    }
    Ok(out)
}

/// Which form fields a signature locks (Tables 236 and 259).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockedFields {
    /// All fields.
    All,
    /// The fields with these fully qualified names and their descendants.
    Only(Vec<String>),
    /// All fields except these and their descendants.
    AllExcept(Vec<String>),
}

impl LockedFields {
    /// The entries `Action` and `Fields`.
    pub(crate) fn write(&self, dict: &mut Dictionary) {
        let (action, names) = match self {
            Self::All => ("All", None),
            Self::Only(names) => ("Include", Some(names)),
            Self::AllExcept(names) => ("Exclude", Some(names)),
        };
        dict.set("Action", Object::name(action));
        if let Some(names) = names {
            let names = names.iter().map(|n| telchar_syntax::encode_text_string(n).into()).collect();
            dict.set("Fields", Object::Array(names));
        }
    }

    pub(crate) fn read(file: &PdfFile<'_>, dict: &Dictionary) -> Result<Self> {
        let names = || -> Result<Vec<String>> {
            let names = dict.get("Fields").map(|o| file.resolve(o)).transpose()?;
            let names =
                names.as_ref().and_then(Object::as_array).ok_or_else(|| bad("Fields is required (Table 236)"))?;
            let text = |o: &Object| match file.resolve(o)? {
                Object::String(s) => Ok(decode_text_string(s.as_bytes())?.text),
                _ => Err(bad("Fields shall contain text strings (Table 236)")),
            };
            names.iter().map(text).collect()
        };
        match dict.get_name("Action").map(Name::as_bytes) {
            Some(b"All") => Ok(Self::All),
            Some(b"Include") => Ok(Self::Only(names()?)),
            Some(b"Exclude") => Ok(Self::AllExcept(names()?)),
            _ => Err(bad("Action shall be All, Include or Exclude (Table 236)")),
        }
    }

    /// Whether the field with this name is locked.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        let listed = |names: &[String]| {
            names
                .iter()
                .any(|n| name.strip_prefix(n.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
        };
        match self {
            Self::All => true,
            Self::Only(names) => listed(names),
            Self::AllExcept(names) => !listed(names),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_names() {
        let names = vec!["a".to_owned(), "b.c".to_owned()];
        let only = LockedFields::Only(names.clone());
        assert!(only.contains("a") && only.contains("a.x") && only.contains("b.c"));
        assert!(!only.contains("ab") && !only.contains("b") && !only.contains("b.cd"));
        let except = LockedFields::AllExcept(names);
        assert!(!except.contains("a.x") && except.contains("ab"));
        assert!(LockedFields::All.contains("anything"));
    }
}
