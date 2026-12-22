//! The basic PDF object types of ISO 32000-2 7.3.
//!
//! Streams (7.3.8) are not variants of [`Object`]: the specification requires
//! every stream to be an indirect object, so a stream can only appear as the
//! body of an [`IndirectObject`]. Direct objects refer to streams through
//! [`Object::Reference`].

use crate::error::{Error, ErrorKind, Result};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

/// Maximum generation number (7.5.4).
pub const MAX_GENERATION: u16 = 65_535;

/// An indirect object identifier: object number and generation number (7.3.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId {
    /// Positive object number.
    pub number: u32,
    /// Non-negative generation number, at most 65,535.
    pub generation: u16,
}

impl ObjectId {
    /// Creates an identifier. Object number 0 is reserved for the head of the
    /// free list (7.5.4) and is rejected, as are object numbers that do not fit
    /// the 10-digit cross-reference table field.
    pub fn new(number: u32, generation: u16) -> Result<Self> {
        if number == 0 {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, "object number shall be positive"));
        }
        if u64::from(number) > 9_999_999_999 {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, "object number too large"));
        }
        Ok(Self { number, generation })
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} R", self.number, self.generation)
    }
}

/// A name object (7.3.5): an atomic sequence of bytes without the null byte.
///
/// The stored bytes are the name *after* `#xx` escapes have been expanded; the
/// leading SOLIDUS is not part of the name.
#[derive(Clone)]
pub struct Name(NameBytes);

/// Names up to this length are stored without an allocation. That covers
/// almost all names, and a [`Name`] is not larger than a `Vec` with it.
const SHORT_NAME: usize = 22;

#[derive(Clone)]
enum NameBytes {
    /// The length and the bytes; the rest is 0.
    Short(u8, [u8; SHORT_NAME]),
    Long(Box<[u8]>),
}

impl Name {
    /// Creates a name from raw bytes. Fails if any byte is 0 (7.3.5).
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self> {
        Self::from_slice(&bytes.into())
    }

    /// Like [`Name::new`], for bytes that belong to something else.
    pub(crate) fn from_slice(bytes: &[u8]) -> Result<Self> {
        if bytes.contains(&0) {
            return Err(Error::new(ErrorKind::InvalidName, "a name shall not contain the null character"));
        }
        Ok(Self::store(bytes))
    }

    /// Creates a name from a string known at compile time not to contain NUL.
    ///
    /// NUL bytes are dropped rather than causing a panic; use [`Name::new`] for
    /// untrusted input.
    #[must_use]
    pub fn from_static(s: &'static str) -> Self {
        if s.as_bytes().contains(&0) {
            return Self::store(&s.bytes().filter(|&b| b != 0).collect::<Vec<u8>>());
        }
        Self::store(s.as_bytes())
    }

    fn store(bytes: &[u8]) -> Self {
        let mut short = [0; SHORT_NAME];
        match (short.get_mut(..bytes.len()), u8::try_from(bytes.len())) {
            (Some(part), Ok(length)) => {
                part.copy_from_slice(bytes);
                Self(NameBytes::Short(length, short))
            }
            _ => Self(NameBytes::Long(bytes.into())),
        }
    }

    /// The name's bytes, escapes expanded.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            NameBytes::Short(length, bytes) => bytes.get(..usize::from(*length)).unwrap_or_default(),
            NameBytes::Long(bytes) => bytes,
        }
    }

    /// The name interpreted as UTF-8 (7.3.5 recommends UTF-8 when a name is
    /// treated as text), if valid.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(self.as_bytes()).ok()
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for Name {}

impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Name {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl Hash for Name {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "/{}", String::from_utf8_lossy(self.as_bytes()))
    }
}

impl PartialEq<str> for Name {
    fn eq(&self, other: &str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl PartialEq<&str> for Name {
    fn eq(&self, other: &&str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

/// How a string object is (or should be) written: literal or hexadecimal (7.3.4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StringFormat {
    /// `( ... )` with escapes (7.3.4.2).
    #[default]
    Literal,
    /// `< ... >` (7.3.4.3).
    Hexadecimal,
}

/// A string object (7.3.4): a sequence of bytes.
///
/// The format is a serialization preference only; it is ignored for equality.
#[derive(Clone, Eq)]
pub struct PdfString {
    bytes: Vec<u8>,
    format: StringFormat,
}

impl PdfString {
    /// A string written in literal form.
    pub fn literal(bytes: impl Into<Vec<u8>>) -> Self {
        Self { bytes: bytes.into(), format: StringFormat::Literal }
    }

    /// A string written in hexadecimal form.
    pub fn hex(bytes: impl Into<Vec<u8>>) -> Self {
        Self { bytes: bytes.into(), format: StringFormat::Hexadecimal }
    }

    /// The string's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The preferred serialization format.
    #[must_use]
    pub fn format(&self) -> StringFormat {
        self.format
    }
}

impl PartialEq for PdfString {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl fmt::Debug for PdfString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({})", String::from_utf8_lossy(&self.bytes).escape_debug())
    }
}

/// A dictionary object (7.3.7).
///
/// Entries keep insertion order for reproducible output, although the order
/// carries no meaning. Keys are unique. A null value is equivalent to an
/// absent entry, so inserting [`Object::Null`] removes the key.
#[derive(Clone, Default, PartialEq)]
pub struct Dictionary {
    entries: Vec<(Name, Object)>,
}

impl Dictionary {
    /// An empty dictionary.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`, replacing any existing entry. A null value removes the entry.
    pub fn insert(&mut self, key: Name, value: impl Into<Object>) {
        let value = value.into();
        if value == Object::Null {
            self.remove(key.as_bytes());
            return;
        }
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
        } else {
            self.entries.push((key, value));
        }
    }

    /// Like [`Dictionary::insert`], for a key that is known to be new. It does
    /// not search the other entries, of which there can be many.
    pub(crate) fn append(&mut self, key: Name, value: Object) {
        if value != Object::Null {
            self.entries.push((key, value));
        }
    }

    /// Builder-style [`Dictionary::insert`] with a static key.
    #[must_use]
    pub fn with(mut self, key: &'static str, value: impl Into<Object>) -> Self {
        self.insert(Name::from_static(key), value);
        self
    }

    /// Sets a static key; convenience for [`Dictionary::insert`].
    pub fn set(&mut self, key: &'static str, value: impl Into<Object>) {
        self.insert(Name::from_static(key), value);
    }

    /// The value for `key`, if present.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Object> {
        self.get_bytes(key.as_bytes())
    }

    /// The value for a key given as bytes.
    #[must_use]
    pub fn get_bytes(&self, key: &[u8]) -> Option<&Object> {
        self.entries.iter().find(|(k, _)| k.as_bytes() == key).map(|(_, v)| v)
    }

    /// Removes `key` and returns its value.
    pub fn remove(&mut self, key: &[u8]) -> Option<Object> {
        let pos = self.entries.iter().position(|(k, _)| k.as_bytes() == key)?;
        Some(self.entries.remove(pos).1)
    }

    /// Removes all entries whose value is null, which are the same as missing
    /// ones (7.3.7).
    pub fn remove_null(&mut self) {
        self.entries.retain(|(_, value)| *value != Object::Null);
    }

    /// Whether `key` is present.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the dictionary has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over entries in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&Name, &Object)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    /// Iterates over entries in insertion order, with values that can be
    /// changed. Use [`Dictionary::remove`] instead of storing null.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&Name, &mut Object)> {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }

    /// The value of `key` if it is a name.
    #[must_use]
    pub fn get_name(&self, key: &str) -> Option<&Name> {
        match self.get(key) {
            Some(Object::Name(n)) => Some(n),
            _ => None,
        }
    }

    /// The value of `key` if it is an integer.
    #[must_use]
    pub fn get_integer(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            Some(Object::Integer(i)) => Some(*i),
            _ => None,
        }
    }

    /// The value of `key` if it is an indirect reference.
    #[must_use]
    pub fn get_reference(&self, key: &str) -> Option<ObjectId> {
        match self.get(key) {
            Some(Object::Reference(id)) => Some(*id),
            _ => None,
        }
    }

    /// The value of `key` if it is an array.
    #[must_use]
    pub fn get_array(&self, key: &str) -> Option<&[Object]> {
        match self.get(key) {
            Some(Object::Array(a)) => Some(a),
            _ => None,
        }
    }

    /// The value of `key` if it is a dictionary.
    #[must_use]
    pub fn get_dictionary(&self, key: &str) -> Option<&Dictionary> {
        match self.get(key) {
            Some(Object::Dictionary(d)) => Some(d),
            _ => None,
        }
    }

    /// Whether the `Type` entry equals `type_name`.
    #[must_use]
    pub fn has_type(&self, type_name: &str) -> bool {
        self.get_name("Type").is_some_and(|n| *n == type_name)
    }
}

impl fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.entries.iter().map(|(k, v)| (k, v))).finish()
    }
}

/// A direct PDF object (7.3.1), or a reference to an indirect object.
#[derive(Debug, Clone, PartialEq)]
pub enum Object {
    /// The null object (7.3.9).
    Null,
    /// A boolean (7.3.2).
    Boolean(bool),
    /// An integer (7.3.3). Stored as `i64`; Annex C notes typical 32-bit limits.
    Integer(i64),
    /// A real number (7.3.3). Always finite.
    Real(f64),
    /// A string (7.3.4).
    String(PdfString),
    /// A name (7.3.5).
    Name(Name),
    /// An array (7.3.6).
    Array(Vec<Object>),
    /// A dictionary (7.3.7).
    Dictionary(Dictionary),
    /// An indirect reference `n g R` (7.3.10).
    Reference(ObjectId),
}

impl Object {
    /// Creates a name object from a static string.
    #[must_use]
    pub fn name(s: &'static str) -> Self {
        Self::Name(Name::from_static(s))
    }

    /// The numeric value of an integer or real.
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Integer(i) => Some(*i as f64),
            Self::Real(r) => Some(*r),
            _ => None,
        }
    }

    /// The integer value, if this is an integer.
    #[must_use]
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(i) => Some(*i),
            _ => None,
        }
    }

    /// The name, if this is a name.
    #[must_use]
    pub fn as_name(&self) -> Option<&Name> {
        match self {
            Self::Name(n) => Some(n),
            _ => None,
        }
    }

    /// The dictionary, if this is a dictionary.
    #[must_use]
    pub fn as_dictionary(&self) -> Option<&Dictionary> {
        match self {
            Self::Dictionary(d) => Some(d),
            _ => None,
        }
    }

    /// The array, if this is an array.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Object]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    /// The reference, if this is a reference.
    #[must_use]
    pub fn as_reference(&self) -> Option<ObjectId> {
        match self {
            Self::Reference(id) => Some(*id),
            _ => None,
        }
    }

    /// A short type name for diagnostics.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean(_) => "boolean",
            Self::Integer(_) => "integer",
            Self::Real(_) => "real",
            Self::String(_) => "string",
            Self::Name(_) => "name",
            Self::Array(_) => "array",
            Self::Dictionary(_) => "dictionary",
            Self::Reference(_) => "reference",
        }
    }
}

impl From<bool> for Object {
    fn from(v: bool) -> Self {
        Self::Boolean(v)
    }
}
impl From<i64> for Object {
    fn from(v: i64) -> Self {
        Self::Integer(v)
    }
}
impl From<i32> for Object {
    fn from(v: i32) -> Self {
        Self::Integer(i64::from(v))
    }
}
impl From<u32> for Object {
    fn from(v: u32) -> Self {
        Self::Integer(i64::from(v))
    }
}
impl From<usize> for Object {
    fn from(v: usize) -> Self {
        Self::Integer(i64::try_from(v).unwrap_or(i64::MAX))
    }
}
impl From<f64> for Object {
    fn from(v: f64) -> Self {
        Self::Real(v)
    }
}
impl From<Name> for Object {
    fn from(v: Name) -> Self {
        Self::Name(v)
    }
}
impl From<PdfString> for Object {
    fn from(v: PdfString) -> Self {
        Self::String(v)
    }
}
impl From<Vec<Object>> for Object {
    fn from(v: Vec<Object>) -> Self {
        Self::Array(v)
    }
}
impl From<Dictionary> for Object {
    fn from(v: Dictionary) -> Self {
        Self::Dictionary(v)
    }
}
impl From<ObjectId> for Object {
    fn from(v: ObjectId) -> Self {
        Self::Reference(v)
    }
}

/// A stream object (7.3.8): a dictionary plus raw (possibly encoded) bytes.
///
/// The `Length` entry is managed by the serializer and always reflects
/// `data.len()` when written.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    /// The stream dictionary (direct).
    pub dict: Dictionary,
    /// The bytes between `stream` EOL and `endstream`, as stored in the file
    /// (that is, still encoded if the stream has filters).
    pub data: Vec<u8>,
}

impl Stream {
    /// Creates a stream with the given dictionary and data.
    #[must_use]
    pub fn new(dict: Dictionary, data: Vec<u8>) -> Self {
        Self { dict, data }
    }

    /// Whether the stream declares any filter (7.3.8.2, Table 5).
    #[must_use]
    pub fn has_filter(&self) -> bool {
        match self.dict.get("Filter") {
            None => false,
            Some(Object::Array(a)) => !a.is_empty(),
            Some(_) => true,
        }
    }

    /// Whether the stream data lives in an external file (`F` entry).
    #[must_use]
    pub fn is_external(&self) -> bool {
        self.dict.contains_key("F")
    }
}

/// The value of an indirect object: a direct object or a stream.
#[derive(Debug, Clone, PartialEq)]
pub enum IndirectBody {
    /// Any non-stream object.
    Object(Object),
    /// A stream; streams are always indirect (7.3.8.1).
    Stream(Stream),
}

impl IndirectBody {
    /// The object, if this is not a stream.
    #[must_use]
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(o) => Some(o),
            Self::Stream(_) => None,
        }
    }

    /// The stream, if this is a stream.
    #[must_use]
    pub fn as_stream(&self) -> Option<&Stream> {
        match self {
            Self::Stream(s) => Some(s),
            Self::Object(_) => None,
        }
    }

    /// The dictionary of a dictionary object or of a stream.
    #[must_use]
    pub fn dictionary(&self) -> Option<&Dictionary> {
        match self {
            Self::Object(Object::Dictionary(d)) => Some(d),
            Self::Stream(s) => Some(&s.dict),
            Self::Object(_) => None,
        }
    }
}

impl From<Object> for IndirectBody {
    fn from(o: Object) -> Self {
        Self::Object(o)
    }
}
impl From<Stream> for IndirectBody {
    fn from(s: Stream) -> Self {
        Self::Stream(s)
    }
}
impl From<Dictionary> for IndirectBody {
    fn from(d: Dictionary) -> Self {
        Self::Object(Object::Dictionary(d))
    }
}

/// An indirect object definition `n g obj ... endobj` (7.3.10).
#[derive(Debug, Clone, PartialEq)]
pub struct IndirectObject {
    /// The object identifier.
    pub id: ObjectId,
    /// The object's value.
    pub body: IndirectBody,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_number_must_be_positive() {
        assert_eq!(ObjectId::new(0, 0).unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert!(ObjectId::new(1, 65535).is_ok());
    }

    #[test]
    fn name_rejects_null() {
        assert_eq!(Name::new(b"a\0b".to_vec()).unwrap_err().kind, ErrorKind::InvalidName);
        assert!(Name::new(Vec::new()).is_ok(), "the empty name is valid (7.3.5)");
    }

    #[test]
    fn names_of_all_lengths_behave_the_same() {
        let hash = |name: &Name| {
            let mut state = std::hash::DefaultHasher::new();
            name.hash(&mut state);
            state.finish()
        };
        let text = "abcdefghijklmnopqrstuvwxyz".repeat(12);
        let names: Vec<Name> = (0..=300).map(|n| Name::new(&text.as_bytes()[..n]).unwrap()).collect();
        for (n, name) in names.iter().enumerate() {
            assert_eq!(name.as_bytes(), &text.as_bytes()[..n]);
            assert_eq!(name.as_str(), Some(&text[..n]));
            assert_eq!(name, &text[..n]);
            assert_eq!((name, hash(name)), (&name.clone(), hash(&name.clone())));
            assert_eq!(format!("{name:?}"), format!("/{}", &text[..n]));
        }
        // In the order of the bytes, as with slices, not of the lengths.
        assert!(names.is_sorted());
        assert!(names[40] < Name::from_static("b") && Name::from_static("b") > names[300]);
        assert_ne!(names[SHORT_NAME], names[SHORT_NAME + 1]);
        assert_eq!(Name::from_static("a\0b"), "ab");
        assert_eq!(Name::new(vec![0xFF; 3]).unwrap().as_str(), None);
        assert!(size_of::<Name>() <= size_of::<Vec<u8>>());
    }

    #[test]
    fn dictionary_null_value_equals_absent() {
        let mut d = Dictionary::new().with("A", 1).with("B", 2);
        d.set("A", Object::Null);
        assert!(!d.contains_key("A"));
        assert_eq!(d.len(), 1);
    }

    #[test]
    fn dictionary_keys_unique() {
        let mut d = Dictionary::new();
        d.set("K", 1);
        d.set("K", 2);
        assert_eq!(d.len(), 1);
        assert_eq!(d.get_integer("K"), Some(2));
    }

    #[test]
    fn string_equality_ignores_format() {
        assert_eq!(PdfString::literal(b"ab".to_vec()), PdfString::hex(b"ab".to_vec()));
    }

    #[test]
    fn stream_filter_detection() {
        let s = Stream::new(Dictionary::new(), vec![]);
        assert!(!s.has_filter());
        let s = Stream::new(Dictionary::new().with("Filter", Object::Array(vec![])), vec![]);
        assert!(!s.has_filter());
        let s = Stream::new(Dictionary::new().with("Filter", Object::name("FlateDecode")), vec![]);
        assert!(s.has_filter());
    }
}
