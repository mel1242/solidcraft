//! The part of YAML Unity writes its text assets in: blocks by indentation, lists, one-line maps
//! (`{fileID: 0}`), and plain or quoted scalars that may go on over lines.

use crate::{Error, Result};

const MAX_LEVELS: usize = 64;
/// Most values in one file: a scene of a hundred thousand objects has a few million.
const MAX_VALUES: usize = 40_000_000;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Yaml {
    Text(String),
    Map(Vec<(String, Yaml)>),
    List(Vec<Yaml>),
}

static NOTHING: Yaml = Yaml::Text(String::new());

impl Yaml {
    /// The value of `key`; an empty text when there is none.
    pub fn get(&self, key: &str) -> &Yaml {
        match self {
            Yaml::Map(items) => items.iter().find(|(k, _)| k == key).map_or(&NOTHING, |(_, v)| v),
            _ => &NOTHING,
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Yaml::Text(t) => t,
            _ => "",
        }
    }

    pub fn list(&self) -> &[Yaml] {
        match self {
            Yaml::List(items) => items,
            _ => &[],
        }
    }

    pub fn map(&self) -> &[(String, Yaml)] {
        match self {
            Yaml::Map(items) => items,
            _ => &[],
        }
    }

    pub fn number(&self) -> Option<f64> {
        self.text().parse().ok().filter(|x: &f64| x.is_finite())
    }

    pub fn real(&self, key: &str, default: f64) -> f64 {
        self.get(key).number().unwrap_or(default)
    }

    pub fn int(&self) -> Option<i64> {
        self.text().parse().ok()
    }

    pub fn size(&self, key: &str) -> usize {
        self.get(key).text().parse().unwrap_or(0)
    }

    /// The numbers under `keys`; a missing one is `default`.
    pub fn reals<const N: usize>(&self, keys: [&str; N], default: f64) -> [f64; N] {
        keys.map(|k| self.real(k, default))
    }
}

/// One object of a text asset: its class, its id in the file, and its fields.
#[derive(Clone, Debug)]
pub(super) struct Object {
    pub class: u32,
    pub id: i64,
    /// The type name's fields, without the name.
    pub fields: Yaml,
}

/// Whether `bytes` are a text asset.
pub(super) fn is_text(bytes: &[u8]) -> bool {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).starts_with(b"%YAML")
}

struct Lines<'a> {
    /// Each line's indentation and what follows it.
    lines: Vec<(usize, &'a str)>,
    at: usize,
    values: usize,
}

fn lines_of(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end_matches(['\r', ' ']);
            let body = line.trim_start_matches(' ');
            (!body.is_empty() && !body.starts_with('#')).then_some((line.len() - body.len(), body))
        })
        .collect()
}

/// The objects of a text asset, in the order of the file.
pub(super) fn objects(bytes: &[u8]) -> Result<Vec<Object>> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    // Each object starts at a line of its own: `--- !u!4 &400000`, maybe with `stripped` after it.
    let mut starts: Vec<usize> = text.match_indices("\n--- !u!").map(|(at, _)| at + 1).collect();
    if text.starts_with("--- !u!") {
        starts.insert(0, 0);
    }
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(text.len());
        let part = text.get(start..end).unwrap_or_default();
        let (head, body) = part.split_once('\n').unwrap_or((part, ""));
        let mut words = head.trim_start_matches("--- !u!").split_whitespace();
        let class = words.next().and_then(|w| w.parse().ok());
        let id = words.next().and_then(|w| w.trim_start_matches('&').parse().ok());
        let (Some(class), Some(id)) = (class, id) else { continue };
        let fields = match parse(body)? {
            Yaml::Map(mut named) if named.len() == 1 => named.pop().map_or_else(|| NOTHING.clone(), |(_, v)| v),
            other => other,
        };
        out.push(Object { class, id, fields });
    }
    Ok(out)
}

/// A whole text as one value (a `.meta` file).
pub(super) fn parse(text: &str) -> Result<Yaml> {
    let mut lines = Lines { lines: lines_of(text), at: 0, values: 0 };
    let Some(&(indent, _)) = lines.lines.first() else { return Ok(NOTHING.clone()) };
    lines.block(indent, 0)
}

fn too_deep() -> Error {
    Error::Limit("a Unity file is nested too deeply or holds too much".into())
}

/// Where a line's key ends: at the first `: ` or closing `:` outside quotes.
fn key_end(line: &str) -> Option<usize> {
    let mut quote = None;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') if i == 0 => quote = Some(b),
            (None, b':') if matches!(bytes.get(i + 1), None | Some(b' ')) => return Some(i),
            _ => {}
        }
    }
    None
}

impl<'a> Lines<'a> {
    fn peek(&self) -> Option<(usize, &'a str)> {
        self.lines.get(self.at).copied()
    }

    fn block(&mut self, indent: usize, level: usize) -> Result<Yaml> {
        self.values += 1;
        if level > MAX_LEVELS || self.values > MAX_VALUES {
            return Err(too_deep());
        }
        match self.peek() {
            Some((_, line)) if line == "-" || line.starts_with("- ") => self.list(indent, level),
            Some(_) => self.map(indent, level),
            None => Ok(NOTHING.clone()),
        }
    }

    fn list(&mut self, indent: usize, level: usize) -> Result<Yaml> {
        let mut out = Vec::new();
        while let Some((at, line)) = self.peek() {
            let Some(rest) = line.strip_prefix('-').filter(|r| at == indent && (r.is_empty() || r.starts_with(' '))) else { break };
            let item = rest.trim_start();
            let inner = at + line.len() - item.len();
            if item.is_empty() {
                self.at += 1;
                out.push(match self.peek() {
                    Some((next, _)) if next > indent => self.block(next, level + 1)?,
                    _ => NOTHING.clone(),
                });
            } else if !item.starts_with(['{', '[', '"', '\'']) && key_end(item).is_some() {
                // A map whose first key stands on the item's own line.
                if let Some(slot) = self.lines.get_mut(self.at) {
                    *slot = (inner, item);
                }
                out.push(self.map(inner, level + 1)?);
            } else {
                self.at += 1;
                out.push(self.inline(item, indent, level)?);
            }
        }
        Ok(Yaml::List(out))
    }

    fn map(&mut self, indent: usize, level: usize) -> Result<Yaml> {
        let mut out = Vec::new();
        while let Some((at, line)) = self.peek() {
            if at != indent || line.starts_with("- ") || line == "-" {
                break;
            }
            let Some(end) = key_end(line) else {
                // Not a field: skip what can't be read rather than the whole file.
                self.at += 1;
                continue;
            };
            let key = scalar(line.get(..end).unwrap_or_default());
            let rest = line.get(end + 1..).unwrap_or_default().trim_start();
            self.at += 1;
            let value = if rest.is_empty() {
                match self.peek() {
                    Some((next, _)) if next > indent => self.block(next, level + 1)?,
                    // A list may stand at its key's own indentation.
                    Some((next, line)) if next == indent && (line.starts_with("- ") || line == "-") => self.block(next, level + 1)?,
                    _ => NOTHING.clone(),
                }
            } else {
                self.inline(rest, indent, level)?
            };
            out.push((key, value));
        }
        // Deeper lines left over belong to nothing this knows.
        while self.peek().is_some_and(|(at, _)| at > indent) {
            self.at += 1;
        }
        Ok(Yaml::Map(out))
    }

    /// A value on its key's line, with the lines it goes on over.
    fn inline(&mut self, first: &'a str, indent: usize, level: usize) -> Result<Yaml> {
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err(too_deep());
        }
        let open = first.starts_with(['{', '[']);
        let quote = first.chars().next().filter(|c| matches!(c, '"' | '\''));
        // Each line is looked through once, as a value may go on over very many.
        let mut depth = brackets(first);
        let mut ended = quote.map_or(depth <= 0, |q| closed(first.get(1..).unwrap_or_default(), q));
        let mut text = std::borrow::Cow::Borrowed(first);
        while let Some((at, line)) = self.peek() {
            // A plain scalar goes on over lines indented more than its key.
            let more = if open || quote.is_some() { !ended } else { at > indent };
            if !more {
                break;
            }
            let text = text.to_mut();
            text.push(' ');
            text.push_str(line);
            depth += brackets(line);
            ended = quote.map_or(depth <= 0, |q| closed(line, q));
            self.at += 1;
        }
        if open {
            let mut flow = Flow { rest: &text, values: 0 };
            return flow.value(level);
        }
        Ok(Yaml::Text(scalar(&text)))
    }
}

/// Whether a line of a quoted scalar, after the quote that opens it, has the one that closes it.
fn closed(line: &str, quote: char) -> bool {
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && quote == '"' {
            chars.next();
        } else if c == quote {
            if quote == '\'' && chars.peek() == Some(&'\'') {
                chars.next();
                continue;
            }
            return true;
        }
    }
    false
}

/// How many more brackets a line opens than it closes.
fn brackets(line: &str) -> i64 {
    line.bytes().fold(0, |d, b| d + i64::from(matches!(b, b'{' | b'[')) - i64::from(matches!(b, b'}' | b']')))
}

/// A scalar without its quotes.
fn scalar(text: &str) -> String {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) else { return text.to_string() };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') | None => {}
            Some('x') => push_code(&mut out, &mut chars, 2),
            Some('u') => push_code(&mut out, &mut chars, 4),
            Some('U') => push_code(&mut out, &mut chars, 8),
            Some(other) => out.push(other),
        }
    }
    out
}

/// Adds the letter whose code the next `digits` hexadecimal digits give. A letter outside the
/// first plane is written as two codes, one after the other.
fn push_code(out: &mut String, chars: &mut std::str::Chars<'_>, digits: usize) {
    let take = |chars: &mut std::str::Chars<'_>| -> Option<u32> {
        let text: String = chars.by_ref().take(digits).collect();
        u32::from_str_radix(&text, 16).ok()
    };
    let Some(first) = take(chars) else { return };
    let mut code = first;
    if (0xd800..0xdc00).contains(&first) {
        let mut ahead = chars.clone();
        if ahead.next() == Some('\\')
            && ahead.next() == Some('u')
            && let Some(second) = take(&mut ahead).filter(|c| (0xdc00..0xe000).contains(c))
        {
            code = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
            *chars = ahead;
        }
    }
    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
}

/// A map or list on one line.
struct Flow<'a> {
    rest: &'a str,
    values: usize,
}

impl<'a> Flow<'a> {
    fn eat(&mut self, c: char) -> bool {
        self.rest = self.rest.trim_start();
        match self.rest.strip_prefix(c) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// The text up to one of `ends`, outside quotes.
    fn until(&mut self, ends: &[char]) -> &'a str {
        self.rest = self.rest.trim_start();
        let quote = self.rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let mut from = 0;
        if quote.is_some() {
            from = self.rest.char_indices().skip(1).find(|(_, c)| Some(*c) == quote).map_or(self.rest.len(), |(i, _)| i + 1);
        }
        let end = self.rest.get(from..).and_then(|r| r.find(ends)).map_or(self.rest.len(), |i| from + i);
        let (text, rest) = self.rest.split_at(end);
        self.rest = rest;
        text
    }

    /// Past the comma after an item; past one letter where the item took none, so that a stray sign
    /// can't stop a list from ending.
    fn next(&mut self, before: usize) {
        if !self.eat(',') && self.rest.len() == before {
            let mut chars = self.rest.chars();
            chars.next();
            self.rest = chars.as_str();
        }
    }

    fn value(&mut self, level: usize) -> Result<Yaml> {
        self.values += 1;
        if level > MAX_LEVELS || self.values > MAX_VALUES {
            return Err(too_deep());
        }
        if self.eat('{') {
            let mut out = Vec::new();
            while !self.eat('}') && !self.rest.is_empty() {
                let before = self.rest.len();
                let key = scalar(self.until(&[':', ',', '}']));
                let value = if self.eat(':') { self.value(level + 1)? } else { NOTHING.clone() };
                out.push((key, value));
                self.next(before);
            }
            return Ok(Yaml::Map(out));
        }
        if self.eat('[') {
            let mut out = Vec::new();
            while !self.eat(']') && !self.rest.is_empty() {
                let before = self.rest.len();
                out.push(self.value(level + 1)?);
                self.next(before);
            }
            return Ok(Yaml::List(out));
        }
        let text = self.until(&[',', '}', ']']);
        Ok(Yaml::Text(scalar(text)))
    }
}
