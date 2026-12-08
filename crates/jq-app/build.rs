//! Reads the UI's text catalogs (`app/src/lib/i18n/{en,de}.ts`) into Rust, so the native UI words everything as the
//! web UI does and follows every change of them. The catalogs are object literals of string literals (`const
//! en = { 'key': 'text', … }`, comments allowed); anything else in them fails the build. Writes `$OUT_DIR/catalogs.rs` with one
//! `&[(&str, &str)]` per language.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

const LANGUAGES: [&str; 2] = ["en", "de"];

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../remote/src/lib/i18n");
    let mut out = String::new();
    let mut english: Vec<String> = Vec::new();
    for code in LANGUAGES {
        let path = dir.join(format!("{code}.ts"));
        println!("cargo::rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let pairs = parse(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if code == "en" {
            english = pairs.iter().map(|(key, _)| key.clone()).collect();
        } else if let Some(key) = english.iter().find(|key| !pairs.iter().any(|(other, _)| other == *key)) {
            panic!("{}: the key {key:?} of en.ts is missing", path.display());
        }
        writeln!(out, "pub static {}: &[(&str, &str)] = &[", code.to_uppercase()).unwrap();
        for (key, text) in &pairs {
            writeln!(out, "    ({key:?}, {text:?}),").unwrap();
        }
        out.push_str("];\n");
    }
    let target = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("catalogs.rs");
    fs::write(target, out).expect("write the catalogs");
}

/// The key/text pairs of the object literal after the first `= {`.
fn parse(source: &str) -> Result<Vec<(String, String)>, String> {
    let start = source.find("= {").ok_or("no object literal")? + 2;
    let mut chars = source[start + 1..].chars().peekable();
    let mut pairs = Vec::new();
    loop {
        skip_blank(&mut chars)?;
        match chars.peek() {
            Some('}') => return Ok(pairs),
            Some('\'' | '"') => {}
            other => return Err(format!("expected a key, found {other:?}")),
        }
        let key = string(&mut chars)?;
        skip_blank(&mut chars)?;
        if chars.next() != Some(':') {
            return Err(format!("expected ':' after {key:?}"));
        }
        skip_blank(&mut chars)?;
        let text = string(&mut chars)?;
        skip_blank(&mut chars)?;
        if chars.peek() == Some(&',') {
            chars.next();
        }
        pairs.push((key, text));
    }
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Skips white space and comments.
fn skip_blank(chars: &mut Chars) -> Result<(), String> {
    loop {
        match chars.peek() {
            Some(c) if c.is_whitespace() => {
                chars.next();
            }
            Some('/') => {
                chars.next();
                match chars.next() {
                    Some('/') => {
                        for c in chars.by_ref() {
                            if c == '\n' {
                                break;
                            }
                        }
                    }
                    Some('*') => {
                        let mut star = false;
                        loop {
                            match chars.next() {
                                Some('/') if star => break,
                                Some(c) => star = c == '*',
                                None => return Err("unterminated comment".into()),
                            }
                        }
                    }
                    other => return Err(format!("unexpected '/' before {other:?}")),
                }
            }
            _ => return Ok(()),
        }
    }
}

/// A single- or double-quoted string literal with its escapes resolved.
fn string(chars: &mut Chars) -> Result<String, String> {
    let quote = chars.next().ok_or("expected a string")?;
    let mut text = String::new();
    loop {
        match chars.next().ok_or("unterminated string")? {
            c if c == quote => return Ok(text),
            '\\' => match chars.next().ok_or("unterminated escape")? {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'u' => text.push(unicode(chars)?),
                c @ ('\\' | '\'' | '"') => text.push(c),
                c => return Err(format!("unsupported escape \\{c}")),
            },
            '\n' => return Err(format!("line break in {text:?}")),
            c => text.push(c),
        }
    }
}

/// The character of `\uXXXX` or `\u{X…}` (after the `u`).
fn unicode(chars: &mut Chars) -> Result<char, String> {
    let digits: String = if chars.peek() == Some(&'{') {
        chars.next();
        chars.by_ref().take_while(|&c| c != '}').collect()
    } else {
        chars.by_ref().take(4).collect()
    };
    u32::from_str_radix(&digits, 16)
        .ok()
        .and_then(char::from_u32)
        .ok_or_else(|| format!("bad escape \\u{digits}"))
}
