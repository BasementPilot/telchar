//! Natural languages (ISO 32000-2 14.9.2): language identifiers, which are
//! tags of BCP 47, and multi-language text arrays (14.9.2.4).

use telchar_syntax::{Error, ErrorKind, Object, Result, decode_text_string, encode_text_string};

/// Tags registered before RFC 4646 that do not have its form. The other old
/// tags, such as `zh-min-nan`, do.
const IRREGULAR: [&str; 17] = [
    "en-gb-oed",
    "i-ami",
    "i-bnn",
    "i-default",
    "i-enochian",
    "i-hak",
    "i-klingon",
    "i-lux",
    "i-mingo",
    "i-navajo",
    "i-pwn",
    "i-tao",
    "i-tay",
    "i-tsu",
    "sgn-be-fr",
    "sgn-be-nl",
    "sgn-ch-de",
];

/// Whether `text` has the form of a language tag of BCP 47 (RFC 5646, 2.1),
/// such as `en`, `de-CH` or `zh-Hant-TW`.
///
/// Whether its parts are registered is not checked: the registry of IANA
/// grows, and a file does not become invalid when it is read later.
#[must_use]
pub fn is_language_tag(text: &str) -> bool {
    let tag = text.to_ascii_lowercase();
    if IRREGULAR.contains(&tag.as_str()) {
        return true;
    }
    let alphabetic = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let subtags: Vec<&str> = tag.split('-').collect();
    if subtags.iter().any(|s| !(1..=8).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return false;
    }
    let mut rest = subtags.iter().copied().peekable();
    if subtags[0] != "x" {
        let Some(language) = rest.next().filter(|s| s.len() >= 2 && alphabetic(s)) else { return false };
        if language.len() <= 3 {
            // Extended languages.
            for _ in 0..3 {
                rest.next_if(|s| s.len() == 3 && alphabetic(s));
            }
        }
        // Script and region.
        rest.next_if(|s| s.len() == 4 && alphabetic(s));
        rest.next_if(|s| (s.len() == 2 && alphabetic(s)) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit())));
        let mut variants = Vec::new();
        while let Some(variant) = rest.next_if(|s| s.len() >= 5 || (s.len() == 4 && s.as_bytes()[0].is_ascii_digit())) {
            variants.push(variant);
        }
        let mut singletons = Vec::new();
        while let Some(singleton) = rest.next_if(|s| s.len() == 1 && *s != "x") {
            singletons.push(singleton);
            if rest.next_if(|s| s.len() >= 2).is_none() {
                return false;
            }
            while rest.next_if(|s| s.len() >= 2).is_some() {}
        }
        // Neither may occur twice (RFC 5646, 2.2.5 and 2.2.6).
        for list in [&mut variants, &mut singletons] {
            let count = list.len();
            list.sort_unstable();
            list.dedup();
            if list.len() != count {
                return false;
            }
        }
    }
    match rest.next() {
        None => true,
        // Everything after x is for private use.
        Some("x") => rest.next().is_some(),
        Some(_) => false,
    }
}

/// Whether `text` is a language identifier (14.9.2.2): a language tag, or
/// empty for an unknown language.
#[must_use]
pub fn is_language_identifier(text: &str) -> bool {
    text.is_empty() || is_language_tag(text)
}

/// An error unless `text` is a language identifier.
pub(crate) fn require_identifier(text: &str) -> Result<()> {
    if is_language_identifier(text) {
        return Ok(());
    }
    let message = format!("'{text}' is not a language tag such as en or de-CH (14.9.2.2, BCP 47)");
    Err(Error::new(ErrorKind::InvalidDocument, message))
}

/// A multi-language text array (14.9.2.4): the same text in several
/// languages.
///
/// ```
/// use telchar_document::MultiLanguageText;
///
/// let text = MultiLanguageText::new("default text").with("en-US", "My vacation").with("fr", "mes vacances");
/// assert_eq!(text.find("EN"), Some("My vacation"));
/// assert_eq!(text.find("fr-CH"), Some("default text"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MultiLanguageText {
    /// Language identifiers and texts. The empty identifier stands for the
    /// default text.
    pub entries: Vec<(String, String)>,
}

impl MultiLanguageText {
    /// Text for all languages that are not added.
    #[must_use]
    pub fn new(default: impl Into<String>) -> Self {
        Self { entries: vec![(String::new(), default.into())] }
    }

    /// Adds the text in a language.
    #[must_use]
    pub fn with(mut self, language: impl Into<String>, text: impl Into<String>) -> Self {
        self.entries.push((language.into(), text.into()));
        self
    }

    /// The text for a language: that with the same identifier, or else the
    /// first with an identifier that begins with it, or else the default
    /// text. The case does not matter.
    #[must_use]
    pub fn find(&self, language: &str) -> Option<&str> {
        select(self.entries.iter().map(|(l, t)| (l.as_str(), t)), language, "").map(String::as_str)
    }

    /// The array for the file.
    pub fn to_object(&self) -> Result<Object> {
        self.check()?;
        let strings = self.entries.iter().flat_map(|(language, text)| [language, text]);
        Ok(Object::Array(strings.map(|s| Object::String(encode_text_string(s))).collect()))
    }

    /// Reads an array whose items are direct objects.
    pub fn from_object(object: &Object) -> Result<Self> {
        let bad =
            || Error::new(ErrorKind::InvalidDocument, "a multi-language text array has pairs of strings (14.9.2.4)");
        let text = |o: &Object| match o {
            Object::String(s) => decode_text_string(s.as_bytes()).map(|t| t.text),
            _ => Err(bad()),
        };
        let (pairs, []) = object.as_array().ok_or_else(bad)?.as_chunks::<2>() else { return Err(bad()) };
        let entries = pairs.iter().map(|[l, t]| Ok((text(l)?, text(t)?))).collect::<Result<_>>()?;
        let read = Self { entries };
        read.check()?;
        Ok(read)
    }

    fn check(&self) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for (language, _) in &self.entries {
            require_identifier(language)?;
            if !seen.insert(language.to_ascii_lowercase()) {
                let message =
                    format!("the language '{language}' occurs twice in a multi-language text array (14.9.2.4)");
                return Err(Error::new(ErrorKind::InvalidDocument, message));
            }
        }
        Ok(())
    }
}

/// The matching of 14.9.2.4. `default` is the identifier of the default text.
pub(crate) fn select<'l, T>(
    entries: impl Iterator<Item = (&'l str, T)> + Clone,
    language: &str,
    default: &str,
) -> Option<T> {
    let begins = |entry: &str| {
        entry.len() > language.len()
            && entry.as_bytes()[language.len()] == b'-'
            && entry.as_bytes()[..language.len()].eq_ignore_ascii_case(language.as_bytes())
    };
    let find = |matches: &dyn Fn(&str) -> bool| entries.clone().find(|(l, _)| matches(l)).map(|(_, value)| value);
    let found =
        if language.is_empty() { None } else { find(&|l| l.eq_ignore_ascii_case(language)).or_else(|| find(&begins)) };
    found.or_else(|| find(&|l| l.eq_ignore_ascii_case(default)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of RFC 5646, Appendix A.
    #[test]
    fn language_tags() {
        for good in [
            "de",
            "i-enochian",
            "zh-Hant",
            "sr-Latn-RS",
            "zh-cmn-Hans-CN",
            "cmn-Hans-CN",
            "sl-rozaj",
            "sl-rozaj-biske",
            "de-CH-1901",
            "hy-Latn-IT-arevela",
            "es-419",
            "de-CH-x-phonebk",
            "az-Arab-x-AZE-derbend",
            "x-whatever",
            "qaa-Qaaa-QM-x-southern",
            "en-US-u-islamcal",
            "zh-CN-a-myext-x-private",
            "en-a-myext-b-another",
            "zxx",
            "zh-min-nan",
            "EN-us",
            "en-GB-oed",
        ] {
            assert!(is_language_tag(good), "{good}");
        }
        for bad in [
            "",
            "de-419-DE",
            "a-DE",
            "ar-a-aaa-b-bbb-a-ccc",
            "sl-rozaj-rozaj",
            "english language",
            "en_US",
            "en-",
            "-en",
            "e",
            "x",
            "de-x",
            "en-a",
            "en-a-x-b",
            "123",
            "abcdefghi",
            "dé",
        ] {
            assert!(!is_language_tag(bad), "{bad}");
        }
        assert!(is_language_identifier(""));
        assert!(require_identifier("en US").unwrap_err().message.contains("en US"));
    }

    /// The example and the rules of 14.9.2.4.
    #[test]
    fn multi_language_text() {
        let text = MultiLanguageText { entries: vec![] }.with("en-US", "My vacation").with("fr", "mes vacances");
        assert_eq!(text.find("en"), Some("My vacation"));
        assert_eq!(text.find("en-GB"), None);
        let text = text.with("", "default text");
        for (language, found) in
            [("EN-us", "My vacation"), ("fr", "mes vacances"), ("f", "default text"), ("", "default text")]
        {
            assert_eq!(text.find(language), Some(found), "{language}");
        }
        assert_eq!(MultiLanguageText::from_object(&text.to_object().unwrap()).unwrap(), text);
        assert!(text.clone().with("FR", "encore").to_object().is_err());
        assert!(text.with("no tag", "").to_object().is_err());
        assert!(MultiLanguageText::from_object(&Object::Array(vec![1.into(), 2.into()])).is_err());
        assert!(MultiLanguageText::from_object(&Object::Array(vec![Object::String(encode_text_string(""))])).is_err());
        assert!(MultiLanguageText::from_object(&Object::Null).is_err());
    }
}
