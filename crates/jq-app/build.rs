//! Reads the UI's text catalogs (`locales/{en,de}.txt`) into Rust. One `key = text` per line; `#` starts a comment
//! line; `\n` in a text is a line break; `{name}` is filled in from an argument, and a text with plural forms has the
//! keys `key.one` and `key.other`. English is authoritative: German must have every key of it, with the same
//! placeholders, and no other; no key may come twice, and a `.one` form needs its `.other`. Writes
//! `$OUT_DIR/catalogs.rs` with one `&[(&str, &str)]` per language.
//!
//! The web remote's page takes the texts it uses from the same files (`remote/scripts/catalogs.mjs`).
//!
//! On Windows it also gives the program file its icon and version information, as the Tauri builds had them
//! (`windows_resources`).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

const LANGUAGES: [&str; 2] = ["en", "de"];

fn main() {
    catalogs();
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

/// The icon (resource 1, which GPUI loads for the windows and the taskbar; Explorer, shortcuts and "Installed apps"
/// show the file's first icon) and the version information (`0.6.0-beta.1` → `0.6.0.0`, as the installers number
/// it). GPUI's own resource file holds the manifest.
fn windows_resources() {
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/icons/icon.ico");
    println!("cargo::rerun-if-changed={}", icon.display());
    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let release = version.split(['-', '+']).next().unwrap_or(&version);
    let mut numbers: Vec<u16> = release.split('.').map(|n| n.parse().expect("a numeric version")).collect();
    numbers.resize(4, 0);
    let numeric = numbers.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let authors = env::var("CARGO_PKG_AUTHORS").expect("CARGO_PKG_AUTHORS").replace(':', ", ");
    let quoted = |text: &str| text.replace('"', "\"\"");
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "{company}"
      VALUE "FileDescription", "jQ Player"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "jq-player"
      VALUE "LegalCopyright", "Copyright © 2026 {company}"
      VALUE "OriginalFilename", "jq-player.exe"
      VALUE "ProductName", "jQ Player"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = quoted(&icon.display().to_string().replace('\\', "/")),
        company = quoted(&authors),
        version = quoted(&version),
    );
    let file = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("jq-player.rc");
    fs::write(&file, rc).expect("write the resource file");
    embed_resource::compile(&file, embed_resource::NONE).manifest_optional().expect("compile the resources");
}

fn catalogs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let mut out = String::new();
    let mut english: Vec<(String, String)> = Vec::new();
    for code in LANGUAGES {
        let path = dir.join(format!("{code}.txt"));
        println!("cargo::rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let pairs = parse(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if let Some((key, _)) = pairs.iter().find(|(key, _)| {
            key.strip_suffix(".one")
                .is_some_and(|base| !pairs.iter().any(|(other, _)| *other == format!("{base}.other")))
        }) {
            panic!("{}: {key:?} has no `.other` form", path.display());
        }
        if code == "en" {
            english = pairs.clone();
        } else {
            for (key, text) in &english {
                let Some((_, own)) = pairs.iter().find(|(other, _)| other == key) else {
                    panic!("{}: the key {key:?} of en.txt is missing", path.display());
                };
                if placeholders(own) != placeholders(text) {
                    panic!("{}: {key:?} has other placeholders than in en.txt", path.display());
                }
            }
            let known: HashSet<&str> = english.iter().map(|(key, _)| key.as_str()).collect();
            if let Some((key, _)) = pairs.iter().find(|(key, _)| !known.contains(key.as_str())) {
                panic!("{}: the key {key:?} is not in en.txt", path.display());
            }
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

/// The names of a text's `{name}` placeholders, sorted.
fn placeholders(text: &str) -> Vec<&str> {
    let mut names: Vec<&str> = text
        .split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect();
    names.sort_unstable();
    names
}

/// The key/text pairs of a catalog, in order.
fn parse(source: &str) -> Result<Vec<(String, String)>, String> {
    let mut pairs = Vec::new();
    let mut seen = HashSet::new();
    for (number, line) in source.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, text) = line.split_once(" = ").ok_or_else(|| format!("line {}: no ` = `", number + 1))?;
        if key.is_empty() || key.contains(char::is_whitespace) {
            return Err(format!("line {}: bad key {key:?}", number + 1));
        }
        if !seen.insert(key.to_owned()) {
            return Err(format!("line {}: the key {key:?} comes twice", number + 1));
        }
        pairs.push((key.to_owned(), text.replace("\\n", "\n")));
    }
    Ok(pairs)
}
