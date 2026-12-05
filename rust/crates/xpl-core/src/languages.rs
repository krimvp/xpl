//! Which file languages are code, and their display names.

use crate::schema::FileLanguage;

/// Code display names; `None` classifies config and other text. Every FileLanguage needs a decision.
///
/// TypeScript's `CODE_LANGUAGE_NAMES[language]`.
pub fn code_language_name(language: FileLanguage) -> Option<&'static str> {
    match language {
        FileLanguage::Typescript => Some("TypeScript"),
        FileLanguage::Tsx => Some("TypeScript"),
        FileLanguage::Javascript => Some("JavaScript"),
        FileLanguage::Python => Some("Python"),
        FileLanguage::Go => Some("Go"),
        FileLanguage::Java => Some("Java"),
        FileLanguage::Rust => Some("Rust"),
        FileLanguage::Ruby => Some("Ruby"),
        FileLanguage::Php => Some("PHP"),
        FileLanguage::Yaml => None,
        FileLanguage::Json => None,
        FileLanguage::Toml => None,
        FileLanguage::Text => None,
    }
}

/// TypeScript's `CODE_LANGUAGES.has(language)`: is this the name of a language of code (not config or text)?
/// Takes the name, because callers hold the keys of `SymbolIndex.languages`.
pub fn is_code_language(language: &str) -> bool {
    FileLanguage::parse(language).is_some_and(|language| code_language_name(language).is_some())
}

/// TypeScript's `CODE_LANGUAGES`: the languages of code, in the order of `FileLanguage`.
pub fn code_languages() -> Vec<FileLanguage> {
    FileLanguage::ALL
        .iter()
        .copied()
        .filter(|language| code_language_name(*language).is_some())
        .collect()
}

/// The reader's word for a symbol's kind where the index's kind is not the language's own word: a Go struct is
/// indexed as `class` and reads "struct"; a variable declared inside a type (`class`, `interface`, an object
/// `type`) is a "field".
/// `None` when the indexed kind is already the word. The index and the CSS keep the indexed kind.
pub fn symbol_kind_word(
    language: Option<&str>,
    kind: &str,
    parent_kind: Option<&str>,
) -> Option<&'static str> {
    if kind == "class" && language == Some("go") {
        return Some("struct");
    }
    if kind == "variable" && ["class", "interface", "type"].contains(&parent_kind.unwrap_or("")) {
        return Some("field");
    }
    None
}
