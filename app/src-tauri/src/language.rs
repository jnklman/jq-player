//! The Tauri command of the program's language (`jq_backend::language`).

pub use jq_backend::language::*;

/// The language setting and what it resolves to; asked for before any show is open.
#[tauri::command]
pub fn get_language() -> LanguageInfo {
    current()
}
