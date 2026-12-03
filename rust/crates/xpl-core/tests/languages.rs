//! `languages.rs` against TypeScript's answers (`tests/golden/cases.json`). TypeScript has no test file
//! for `languages.ts`.

mod common;

use xpl_core::{
    code_language_name, code_languages, is_code_language, symbol_kind_word, FileLanguage,
};

#[test]
fn every_file_language_has_the_display_name_typescript_gives_it() {
    let cases = common::cases("languages");
    let names = cases["names"].as_array().expect("names");
    assert_eq!(
        names.len(),
        FileLanguage::ALL.len(),
        "every FileLanguage needs a decision"
    );
    for (case, language) in names.iter().zip(FileLanguage::ALL) {
        assert_eq!(language.as_str(), case[0]);
        assert_eq!(
            code_language_name(*language),
            case[1].as_str(),
            "{language}"
        );
    }
    let code: Vec<&str> = code_languages()
        .into_iter()
        .map(FileLanguage::as_str)
        .collect();
    assert_eq!(code, common::strings(&cases["codeLanguages"][0]));
    for case in cases["isCode"].as_array().expect("isCode") {
        let language = case[0].as_str().expect("a language");
        assert_eq!(is_code_language(language), case[1] == true, "{language:?}");
    }
}

#[test]
fn a_symbol_kind_reads_as_struct_or_field_exactly_where_typescript_says_so() {
    let cases = common::cases("languages");
    let inputs = &cases["kindWordInputs"][0];
    let languages = inputs["languages"].as_array().expect("languages");
    let kinds = common::strings(&inputs["kinds"]);
    let words = cases["kindWords"].as_array().expect("kindWords");
    let mut with_a_word = 0;
    for language in languages {
        for kind in &kinds {
            // a parent kind is none, or any kind
            for parent in std::iter::once(None).chain(kinds.iter().map(|kind| Some(*kind))) {
                let wanted = words
                    .iter()
                    .find(|w| w[0] == *language && w[1] == *kind && w[2].as_str() == parent)
                    .map(|w| w[3].as_str().expect("a word"));
                assert_eq!(
                    symbol_kind_word(language.as_str(), kind, parent),
                    wanted,
                    "symbolKindWord({language}, {kind}, {parent:?})"
                );
                with_a_word += usize::from(wanted.is_some());
            }
        }
    }
    assert_eq!(with_a_word, words.len());
    assert!(with_a_word > 40);
}
