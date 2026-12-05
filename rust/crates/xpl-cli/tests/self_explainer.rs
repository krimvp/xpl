//! xpl's own explainer (`.explainer/xpl.explainer.json`) must keep up with the code: a change that moves code
//! under one of its anchors has to re-explain it in the same commit (skill: "After the code changed"), or
//! `xpl bundle xpl` refuses and the page points at the wrong code.
//!
//! The index is built in memory with `precise: "off"` and no extraction cache: anchors hash the text of symbols
//! and lines, which does not depend on how references are resolved, so the heuristic index classifies them as
//! `xpl status` does. Nothing is written to `.explainer/`.

use xpl_cli::lint::lint_explainer;
use xpl_cli::node_path::join;
use xpl_cli::repo::{read_explainer_file, WorkingTree};
use xpl_core::{
    reresolve_explainer, validate_explainer, ExplainerModel, IndexModel, IssueSeverity,
    ResolveOptions, ValidateMode, ValidateOptions,
};
use xpl_indexer::{build_index, BuildIndexOptions};

const FIX: &str =
    "run `xpl index`, `xpl resolve xpl --write` and re-explain what `xpl status xpl` lists";

#[test]
fn xpl_explainer_matches_the_code_and_validates_strictly() {
    let root = join(&[env!("CARGO_MANIFEST_DIR"), "..", "..", ".."]);
    let explainer = read_explainer_file(&join(&[&root, ".explainer", "xpl.explainer.json"]))
        .unwrap_or_else(|error| panic!("{}", error.message));

    let mut opts = BuildIndexOptions::new(&root);
    opts.precise = Some("off");
    opts.cache = false;
    let index = IndexModel::new(build_index(opts).expect("index the repository").index);
    let texts = WorkingTree::new(&root).texts;

    let model = ExplainerModel::new(&explainer, &index);
    let findings: Vec<String> = lint_explainer(&explainer, Some(&model))
        .expect("lint")
        .findings
        .iter()
        .map(|f| {
            format!(
                "{} {} {}: {}",
                f.rule.as_str(),
                f.element_id,
                f.field,
                f.message
            )
        })
        .collect();
    assert_eq!(
        findings,
        Vec::<String>::new(),
        "`xpl lint xpl` has findings: keep the tours concise and the prose specific"
    );

    let (_, report) = reresolve_explainer(&explainer, &index, &texts, &ResolveOptions::default())
        .expect("resolve the anchors");
    let stale: Vec<String> = report
        .drifted
        .iter()
        .map(|d| format!("drifted: {}", d.element_id))
        .chain(report.drifted_other.iter().map(|d| {
            format!(
                "drifted ({}): {}",
                d.origin
                    .as_ref()
                    .map_or("no origin".to_string(), ToString::to_string),
                d.element_id
            )
        }))
        .chain(
            report
                .missing
                .iter()
                .map(|m| format!("missing: {} {}", m.element_id, m.path)),
        )
        .collect();
    assert_eq!(
        stale,
        Vec::<String>::new(),
        ".explainer/xpl.explainer.json does not match the code; {FIX}"
    );

    let errors: Vec<String> = validate_explainer(
        &explainer,
        &index,
        &texts,
        &ValidateOptions {
            mode: Some(ValidateMode::Strict),
            ..ValidateOptions::default()
        },
    )
    .expect("validate")
    .iter()
    .filter(|issue| issue.severity == IssueSeverity::Error)
    .map(|issue| format!("{}: {}", issue.path, issue.message))
    .collect();
    assert_eq!(
        errors,
        Vec::<String>::new(),
        "`xpl validate xpl` fails; {FIX}"
    );
}
