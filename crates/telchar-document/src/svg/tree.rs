//! The elements of an SVG image with their attributes, and the rules of its
//! style sheets (CSS) applied to them.

use super::values::{split_list, split_outside};
use super::{err, unsupported};
use crate::xml::{Token, XmlReader};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_syntax::{Error, ErrorKind, Result};

const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";

/// Upper bounds against malicious files.
const MAX_DEPTH: usize = 80;
const MAX_NODES: usize = 1_000_000;
/// Elements times rules.
const MAX_MATCHES: usize = 50_000_000;
/// Elements that parts of selectors are compared with.
const MAX_STEPS: usize = 200_000_000;
/// Bytes of properties that rules give to elements.
const MAX_PROPERTIES: usize = 1 << 29;
/// Rules such as `@media` in each other.
const MAX_BLOCKS: usize = 20;

/// The attributes that are also properties of CSS.
const PRESENTATION: [&str; 63] = [
    "alignment-baseline",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flood-color",
    "flood-opacity",
    "font",
    "font-family",
    "font-feature-settings",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-weight",
    "isolation",
    "letter-spacing",
    "lighting-color",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "mask-type",
    "mix-blend-mode",
    "opacity",
    "overflow",
    "paint-order",
    "shape-rendering",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-align",
    "text-anchor",
    "text-decoration",
    "text-decoration-line",
    "text-orientation",
    "text-overflow",
    "text-rendering",
    "text-transform",
    "transform",
    "transform-origin",
    "vector-effect",
    "visibility",
    "white-space",
    "word-spacing",
    "writing-mode",
];

/// The properties that `font` sets.
const FONT: [&str; 4] = ["font-family", "font-size", "font-style", "font-weight"];

#[derive(Debug, Clone, Default)]
pub(super) struct Node {
    /// The name of the element; empty for text.
    pub(super) tag: String,
    attributes: Vec<(String, String)>,
    /// Properties of style sheets and presentation attributes.
    properties: BTreeMap<String, String>,
    pub(super) children: Vec<usize>,
    pub(super) parent: Option<usize>,
    pub(super) text: String,
}

impl Node {
    pub(super) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    /// A property that was given for this element itself.
    pub(super) fn property(&self, name: &str) -> Option<&str> {
        self.properties.get(name).map(String::as_str)
    }

    /// A value that can be an attribute or a property, such as `x`.
    pub(super) fn value(&self, name: &str) -> Option<&str> {
        self.property(name).filter(|value| *value != "auto").or_else(|| self.attribute(name))
    }

    pub(super) fn properties(&self) -> impl Iterator<Item = (&str, &str)> {
        self.properties.iter().map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// The properties with names of the author, such as `--main`.
    pub(super) fn custom(&self) -> impl Iterator<Item = (&String, &String)> {
        self.properties.iter().filter(|(name, _)| name.starts_with("--"))
    }

    /// The id that `href` refers to.
    pub(super) fn href(&self) -> Option<&str> {
        self.attribute("href").map(str::trim)
    }
}

/// All elements; the first one is the root.
#[derive(Debug, Clone, Default)]
pub(super) struct Tree {
    pub(super) nodes: Vec<Node>,
    /// The length of the file in bytes.
    pub(super) length: usize,
    ids: BTreeMap<String, usize>,
}

impl Tree {
    pub(super) fn parse(text: &str) -> Result<Self> {
        let size = text.len();
        let (text, entities) = prolog(text)?;
        let mut reader =
            XmlReader::new(&text, "SVG image", "SVG").with_prefixes().with_depth(MAX_DEPTH).with_entities(entities);
        let mut tree = Self { length: size, ..Self::default() };
        let mut open: Vec<usize> = Vec::new();
        // The namespaces that are known in each open element.
        let mut spaces: Vec<Rc<BTreeMap<String, String>>> = vec![Rc::default()];
        // How many elements of other namespaces are open.
        let mut foreign = 0usize;
        while let Some(token) = reader.next()? {
            match token {
                Token::Start(name, attributes) => {
                    if foreign > 0 {
                        foreign += 1;
                        continue;
                    }
                    let mut known = spaces.last().cloned().unwrap_or_default();
                    for (key, value) in &attributes {
                        if key == "xmlns" {
                            Rc::make_mut(&mut known).insert(String::new(), value.clone());
                        } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                            Rc::make_mut(&mut known).insert(prefix.to_owned(), value.clone());
                        }
                    }
                    let (prefix, local) = name.split_once(':').unwrap_or(("", &name));
                    let space = known.get(prefix).map(String::as_str);
                    // Images inside of web pages have no namespace.
                    if space != Some(SVG) && !(prefix.is_empty() && space.is_none()) {
                        if tree.nodes.is_empty() {
                            return Err(err(format!("the root element is {name}, not svg")));
                        }
                        foreign = 1;
                        continue;
                    }
                    let node = Node { tag: local.to_owned(), attributes: own(attributes, &known), ..Node::default() };
                    let number = tree.add(node, open.last().copied())?;
                    open.push(number);
                    spaces.push(known);
                }
                Token::End if foreign > 0 => foreign -= 1,
                Token::End => {
                    open.pop();
                    spaces.pop();
                }
                Token::Text(text) if foreign == 0 => {
                    // Parts of one text can come one after the other.
                    let parent = open.last().copied();
                    let before = parent.and_then(|parent| tree.nodes[parent].children.last().copied());
                    match before.filter(|before| tree.nodes[*before].tag.is_empty()) {
                        Some(before) => tree.nodes[before].text.push_str(&text),
                        None => {
                            tree.add(Node { text, ..Node::default() }, parent)?;
                        }
                    }
                }
                Token::Text(_) => {}
            }
        }
        match tree.nodes.first() {
            Some(root) if root.tag == "svg" => {}
            _ => return Err(err("the root element is not svg")),
        }
        tree.apply_styles()?;
        Ok(tree)
    }

    fn add(&mut self, mut node: Node, parent: Option<usize>) -> Result<usize> {
        if self.nodes.len() >= MAX_NODES {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many elements"));
        }
        let number = self.nodes.len();
        if let Some(id) = node.attribute("id") {
            self.ids.entry(id.to_owned()).or_insert(number);
        }
        node.parent = parent;
        self.nodes.push(node);
        if let Some(parent) = parent {
            self.nodes[parent].children.push(number);
        }
        Ok(number)
    }

    pub(super) fn find(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// The children that are elements.
    pub(super) fn elements(&self, node: usize) -> impl Iterator<Item = usize> {
        self.nodes[node].children.iter().copied().filter(|child| !self.nodes[*child].tag.is_empty())
    }

    /// The text of all children.
    pub(super) fn text(&self, node: usize) -> String {
        self.nodes[node].children.iter().map(|child| self.nodes[*child].text.as_str()).collect()
    }

    /// Finds the properties of every element (CSS 2.2, 6.4).
    fn apply_styles(&mut self) -> Result<()> {
        let mut rules = Vec::new();
        for i in 0..self.nodes.len() {
            if self.nodes[i].tag == "style"
                && matches!(self.nodes[i].attribute("type"), None | Some("" | "text/css"))
                && matches!(self.nodes[i].attribute("media"), None | Some("" | "all" | "screen"))
            {
                read_sheet(&self.text(i), &mut rules, 0)?;
            }
        }
        // Later rules with the same weight win.
        rules.sort_by_key(|rule: &Rule| rule.selector.weight);
        if rules.len().saturating_mul(self.nodes.len()) > MAX_MATCHES {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many rules of style sheets"));
        }
        let places = Places::new(self);
        let mut copied = 0usize;
        for i in 0..self.nodes.len() {
            let mut properties = BTreeMap::new();
            let mut important = BTreeMap::new();
            for (name, value) in &self.nodes[i].attributes {
                if PRESENTATION.contains(&name.as_str()) {
                    properties.insert(name.clone(), value.trim().to_owned());
                }
            }
            let mut set = |declarations: &[Declaration]| {
                for one in declarations {
                    let to = if one.important { &mut important } else { &mut properties };
                    copied = copied.saturating_add(one.name.len() + one.value.len());
                    if copied > MAX_PROPERTIES {
                        return;
                    }
                    if one.is_unknown && to.contains_key(&one.name) {
                        continue;
                    }
                    // It sets all of these, also what stands before it.
                    if one.name == "font" {
                        FONT.iter().for_each(|part| drop(to.remove(*part)));
                    }
                    to.insert(one.name.clone(), one.value.clone());
                }
            };
            if !self.nodes[i].tag.is_empty() {
                for rule in &rules {
                    if rule.selector.matches(self, &places, i) {
                        set(&rule.declarations);
                    }
                }
            }
            if let Some(style) = self.nodes[i].attribute("style") {
                set(&declarations(&without_comments(style)));
            }
            if copied > MAX_PROPERTIES || places.steps.get() == 0 {
                return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: the style sheets need too much time"));
            }
            if important.contains_key("font") {
                FONT.iter().for_each(|part| drop(properties.remove(*part)));
            }
            properties.extend(important);
            self.nodes[i].properties = properties;
        }
        Ok(())
    }
}

/// The attributes without prefixes; those of other namespaces do not count.
fn own(attributes: Vec<(String, String)>, known: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut links = Vec::new();
    for (key, value) in attributes {
        match key.split_once(':') {
            None => out.push((key, value)),
            Some(("xml", _)) => out.push((key, value)),
            Some((prefix, name)) => {
                // Some programs leave out the declaration of `xlink`.
                let is_link = known.get(prefix).map_or(prefix == "xlink", |space| space == XLINK);
                if is_link && name == "href" {
                    links.push((name.to_owned(), value));
                }
            }
        }
    }
    if !out.iter().any(|(key, _)| key == "href") {
        out.extend(links);
    }
    out
}

/// Removes the document type declaration, and reads the entities in it.
fn prolog(text: &str) -> Result<(String, BTreeMap<String, String>)> {
    let mut entities = BTreeMap::new();
    let mut at = 0;
    loop {
        let rest = &text[at..];
        let skipped = rest.len() - rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}').len();
        at += skipped;
        let rest = &text[at..];
        let end =
            |mark: &str| rest.find(mark).map(|end| end + mark.len()).ok_or_else(|| err("the file ends too early"));
        if rest.starts_with("<?") {
            let length = end("?>")?;
            if rest.starts_with("<?xml-stylesheet") {
                return Err(unsupported("style sheets in other files"));
            }
            at += length;
        } else if rest.starts_with("<!--") {
            at += end("-->")?;
        } else if rest.starts_with("<!DOCTYPE") {
            let (head, tail) = (rest.find('>'), rest.find('['));
            let length = match (head, tail) {
                (Some(end), None) => end + 1,
                (Some(end), Some(open)) if end < open => end + 1,
                (_, Some(open)) => {
                    let close = rest[open..].find(']').ok_or_else(|| err("the file ends too early"))? + open;
                    read_entities(&rest[open + 1..close], &mut entities)?;
                    close + rest[close..].find('>').ok_or_else(|| err("the file ends too early"))? + 1
                }
                _ => return Err(err("the file ends too early")),
            };
            at += length;
        } else {
            return Ok((rest.to_owned(), entities));
        }
    }
}

fn read_entities(text: &str, entities: &mut BTreeMap<String, String>) -> Result<()> {
    for part in text.split("<!ENTITY").skip(1) {
        let part = part.trim_start();
        let found = part.split_once(char::is_whitespace).and_then(|(name, rest)| {
            let rest = rest.trim_start();
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            Some((name, rest[1..].split_once(quote)?.0))
        });
        let Some((name, value)) = found else { return Err(unsupported("entities that are not a plain text")) };
        if name == "%" || value.contains(['<', '&', '%']) {
            return Err(unsupported("entities that are not a plain text"));
        }
        entities.insert(name.to_owned(), value.to_owned());
    }
    Ok(())
}

struct Declaration {
    name: String,
    value: String,
    important: bool,
    /// Whether it may be right, but is not known, so that one before it counts.
    is_unknown: bool,
}

struct Rule {
    selector: Selector,
    declarations: Vec<Declaration>,
}

/// What is between two parts of a selector.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Relation {
    Inside,
    Child,
    /// Directly after it.
    Next,
    After,
}

/// Conditions for one element.
#[derive(Debug, Default)]
struct Conditions {
    tag: Option<String>,
    /// Attributes with how their value is compared: `=`, `~`, `^`, `$`, `*`,
    /// `|`, or only there (space).
    attributes: Vec<(String, char, String)>,
    is_root: bool,
    is_first: bool,
    is_last: bool,
    /// Such as `:hover`: never in a picture.
    never: bool,
}

/// Where elements are among their siblings.
struct Places {
    /// The element before each one.
    before: Vec<Option<usize>>,
    is_last: Vec<bool>,
    /// How many comparisons are left.
    steps: Cell<usize>,
}

impl Places {
    fn new(tree: &Tree) -> Self {
        let mut out = Self {
            before: vec![None; tree.nodes.len()],
            is_last: vec![false; tree.nodes.len()],
            steps: Cell::new(MAX_STEPS),
        };
        for parent in 0..tree.nodes.len() {
            let mut last = None;
            for child in tree.elements(parent) {
                out.before[child] = last;
                last = Some(child);
            }
            if let Some(last) = last {
                out.is_last[last] = true;
            }
        }
        out
    }
}

#[derive(Debug)]
struct Selector {
    /// From the element itself outwards.
    parts: Vec<(Relation, Conditions)>,
    weight: (u32, u32, u32),
}

impl Conditions {
    fn matches(&self, tree: &Tree, places: &Places, at: usize) -> bool {
        let node = &tree.nodes[at];
        !self.never
            && self.tag.as_ref().is_none_or(|tag| *tag == node.tag)
            && (!self.is_root || node.parent.is_none())
            && (!self.is_first || places.before[at].is_none())
            && (!self.is_last || node.parent.is_none() || places.is_last[at])
            && self.attributes.iter().all(|(name, how, wanted)| {
                node.attribute(name).is_some_and(|value| match how {
                    '=' => value == wanted,
                    '~' => value.split_whitespace().any(|word| word == wanted),
                    '^' => !wanted.is_empty() && value.starts_with(wanted.as_str()),
                    '$' => !wanted.is_empty() && value.ends_with(wanted.as_str()),
                    '*' => !wanted.is_empty() && value.contains(wanted.as_str()),
                    '|' => value.strip_prefix(wanted.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('-')),
                    _ => true,
                })
            })
    }
}

impl Selector {
    fn matches(&self, tree: &Tree, places: &Places, at: usize) -> bool {
        self.matches_from(tree, places, at, 0)
    }

    fn matches_from(&self, tree: &Tree, places: &Places, at: usize, part: usize) -> bool {
        let Some((relation, conditions)) = self.parts.get(part) else { return true };
        // The caller sees that there are no steps left.
        let left = places.steps.get().saturating_sub(1);
        places.steps.set(left);
        if left == 0 || !conditions.matches(tree, places, at) {
            return false;
        }
        if part + 1 == self.parts.len() {
            return true;
        }
        let parent = tree.nodes[at].parent;
        let before = places.before[at];
        let matches = |at: usize| self.matches_from(tree, places, at, part + 1);
        match relation {
            Relation::Child => parent.is_some_and(matches),
            Relation::Inside => std::iter::successors(parent, |at| tree.nodes[*at].parent).any(matches),
            Relation::Next => before.is_some_and(matches),
            Relation::After => std::iter::successors(before, |at| places.before[*at]).any(matches),
        }
    }

    /// `None` if it is wrong: then the rule does not count.
    fn parse(text: &str) -> Result<Option<Self>> {
        let mut out = Self { parts: Vec::new(), weight: (0, 0, 0) };
        let mut rest = text.trim();
        let mut current = Conditions::default();
        let mut is_empty = true;
        while let Some(c) = rest.chars().next() {
            if c.is_whitespace() || matches!(c, '>' | '+' | '~') {
                let after = rest.trim_start();
                let (relation, after) = match after.chars().next() {
                    Some('>') => (Relation::Child, &after[1..]),
                    Some('+') => (Relation::Next, &after[1..]),
                    Some('~') => (Relation::After, &after[1..]),
                    _ => (Relation::Inside, after),
                };
                if is_empty {
                    return Ok(None);
                }
                out.parts.push((relation, std::mem::take(&mut current)));
                is_empty = true;
                rest = after.trim_start();
                continue;
            }
            let after = &rest[c.len_utf8()..];
            is_empty = false;
            match c {
                '*' => rest = after,
                '#' | '.' => {
                    let (name, after) = name_of(after);
                    if name.is_empty() {
                        return Ok(None);
                    }
                    let (attribute, how) = if c == '#' { ("id", '=') } else { ("class", '~') };
                    if c == '#' {
                        out.weight.0 += 1;
                    } else {
                        out.weight.1 += 1;
                    }
                    current.attributes.push((attribute.to_owned(), how, name.to_owned()));
                    rest = after;
                }
                '[' => {
                    let Some((inside, after)) = after.split_once(']') else { return Ok(None) };
                    let (name, how, value) = match inside.split_once('=') {
                        None => (inside, ' ', ""),
                        Some((name, value)) => match name.chars().last() {
                            Some(how) if "~^$*|".contains(how) => (&name[..name.len() - 1], how, value),
                            _ => (name, '=', value),
                        },
                    };
                    let value = value.trim().trim_matches(['"', '\'']);
                    current.attributes.push((name.trim().to_owned(), how, value.to_owned()));
                    out.weight.1 += 1;
                    rest = after;
                }
                ':' => {
                    let (name, after) = name_of(after.trim_start_matches(':'));
                    out.weight.1 += 1;
                    match name {
                        "root" => current.is_root = true,
                        "first-child" => current.is_first = true,
                        "last-child" => current.is_last = true,
                        "hover" | "active" | "focus" | "focus-visible" | "focus-within" | "visited" | "target"
                        | "before" | "after" | "selection" | "first-line" | "first-letter" => current.never = true,
                        _ => return Err(unsupported(&format!("the selector :{name}"))),
                    }
                    rest = after;
                }
                _ => {
                    let (name, after) = name_of(rest);
                    if name.is_empty() {
                        return Ok(None);
                    }
                    current.tag = Some(name.to_owned());
                    out.weight.2 += 1;
                    rest = after;
                }
            }
        }
        if is_empty {
            return Ok(None);
        }
        // The relation belongs to the part after it.
        out.parts.push((Relation::Inside, current));
        let relations: Vec<Relation> = out.parts.iter().map(|part| part.0).collect();
        out.parts.reverse();
        let count = relations.len();
        for (i, part) in out.parts.iter_mut().enumerate() {
            part.0 = if i + 1 < count { relations[count - 2 - i] } else { Relation::Inside };
        }
        Ok(Some(out))
    }
}

fn name_of(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()));
    text.split_at(end.unwrap_or(text.len()))
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        out.push(' ');
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

fn declarations(text: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for part in split_outside(text, ';') {
        let Some((name, value)) = part.split_once(':') else { continue };
        let name = name.trim();
        // Names of the author distinguish capitals.
        let name = if name.starts_with("--") { name.to_owned() } else { name.to_ascii_lowercase() };
        let value = value.trim();
        let (value, important) = match value.rsplit_once('!') {
            Some((value, word)) if word.trim().eq_ignore_ascii_case("important") => (value.trim_end(), true),
            _ => (value, false),
        };
        let mut add = |name: &str, value: &str| {
            let is_right = super::style::is_right(name, value);
            if let Ok(false) = is_right {
                return;
            }
            let (name, value) = (name.to_owned(), value.to_owned());
            out.push(Declaration { name, value, important, is_unknown: is_right.is_err() });
        };
        match name.as_str() {
            "marker" => ["marker-start", "marker-mid", "marker-end"].iter().for_each(|name| add(name, value)),
            "text-decoration-line" => add("text-decoration", value),
            _ => add(&name, value),
        }
    }
    out
}

fn read_sheet(text: &str, rules: &mut Vec<Rule>, depth: usize) -> Result<()> {
    if depth > MAX_BLOCKS {
        return Err(Error::new(
            ErrorKind::LimitExceeded,
            "SVG image: the rules of a style sheet are nested too deeply",
        ));
    }
    let text = without_comments(text).replace("<!--", " ").replace("-->", " ");
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        if let Some(rule) = rest.strip_prefix('@') {
            let (name, _) = name_of(rule);
            let end = rule.find(['{', ';']).unwrap_or(rule.len());
            let head = rule[name.len()..end].trim().to_ascii_lowercase();
            let is_block = rule[end..].starts_with('{');
            let (inside, after) =
                if is_block { block(&rule[end + 1..]) } else { ("", rule.get(end + 1..).unwrap_or("")) };
            match name {
                // Fonts are given by the application; animations are an
                // error where an element names one.
                "charset" | "namespace" | "font-face" | "keyframes" | "-webkit-keyframes" | "page" => {}
                "media" => match head.as_str() {
                    "all" | "screen" | "(prefers-color-scheme: light)" | "(prefers-color-scheme:light)" => {
                        read_sheet(inside, rules, depth + 1)?;
                    }
                    "print" | "(prefers-color-scheme: dark)" | "(prefers-color-scheme:dark)" => {}
                    _ => return Err(unsupported(&format!("the rule @media {head}"))),
                },
                _ => return Err(unsupported(&format!("the rule @{name}"))),
            }
            rest = after.trim_start();
            continue;
        }
        let Some((head, body)) = rest.split_once('{') else { break };
        let (inside, after) = block(body);
        if inside.contains('{') {
            return Err(unsupported("rules of style sheets within others"));
        }
        for selector in split_list(head) {
            if let Some(selector) = Selector::parse(selector)? {
                rules.push(Rule { selector, declarations: declarations(inside) });
            }
        }
        rest = after.trim_start();
    }
    Ok(())
}

/// What is before the brace that closes a block, and after it.
fn block(text: &str) -> (&str, &str) {
    let mut depth = 1;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return (&text[..at], &text[at + 1..]);
        }
    }
    (text, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fills(xml: &str) -> Vec<String> {
        let tree = Tree::parse(xml).unwrap();
        let of = |node: &Node| node.property("fill").unwrap_or("-").to_owned();
        tree.nodes.iter().filter(|node| node.attribute("t").is_some()).map(of).collect()
    }

    #[test]
    fn rules_by_weight() {
        let sheet = "rect{fill:#001} .k{fill:#002} #i{fill:#003} g > rect{fill:#004} g rect.k{fill:#005} /* x */ a,rect[x='1']{fill:#006}\
                     circle + rect{fill:#007} rect:hover{fill:#008} path{fill:#009!important}";
        let body = "<rect t='' fill='#012'/><rect t='' class='j k'/><rect t='' class='k' id='i'/><g><rect t=''/>\
                    <rect t='' class='k'/></g><rect t='' x='1'/><circle/><rect t=''/><path t='' style='fill:#010'/>\
                    <rect t='' style='fill: #011; stroke: url(a;b)'/><line t='' fill='#012'/>";
        let found = fills(&format!("<svg xmlns='{SVG}'><style>{sheet}</style>{body}</svg>"));
        assert_eq!(found, ["#001", "#002", "#003", "#004", "#005", "#006", "#007", "#009", "#011", "#012"]);
    }

    #[test]
    fn namespaces_and_entities() {
        let xml = "<?xml version='1.0'?>\n<!DOCTYPE svg PUBLIC 'a' 'b' [\n<!ENTITY s 'http://www.w3.org/2000/svg'>\
                   <!ENTITY c \"red\">]>\n<v:svg xmlns:v='&s;' xmlns:o='other' xmlns:x='http://www.w3.org/1999/xlink'>\
                   <o:rect t=''><v:rect t=''/></o:rect><v:use t='' x:href='#k' o:x='5' fill='&c;'/></v:svg>";
        assert_eq!(fills(xml), ["red"]);
        let tree = Tree::parse(xml).unwrap();
        let node = tree.nodes.last().unwrap();
        assert_eq!((node.href(), node.attribute("x")), (Some("#k"), None));
        // Many entities in each other are not possible.
        assert!(Tree::parse("<!DOCTYPE svg [<!ENTITY a 'x'><!ENTITY b '&a;&a;'>]><svg/>").is_err());
        assert!(Tree::parse("<?xml-stylesheet href='a.css'?><svg/>").is_err());
        assert!(Tree::parse("<html xmlns='http://www.w3.org/1999/xhtml'/>").is_err());
        assert!(Tree::parse("<g/>").is_err() && Tree::parse("").is_err());
    }

    #[test]
    fn rules_that_are_not_known() {
        let read = |sheet: &str| Tree::parse(&format!("<svg><style>{sheet}</style></svg>"));
        assert!(read("@media print{a{fill:a}} @font-face{src:x} ..a{} a>{} {}").is_ok());
        for sheet in ["@import 'a.css';", "@media (width: 5px){}", "a:nth-child(2){fill:a}", "a{b{fill:a}}"] {
            assert_eq!(read(sheet).unwrap_err().kind, ErrorKind::Unsupported("SVG"), "{sheet}");
        }
    }
}
