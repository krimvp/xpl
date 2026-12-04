//! Where TypeScript's stack overflows, the port returns the same error and the process lives on.
//!
//! Measured with Node 22 and its default stack on hand-written facts: `resolveHeuristic` resolves at most a
//! chain of 1,180 classes that each extend a member of the next, and `resolveRequests` follows at most a
//! chain of 1,864 mounts (fewer before V8 has compiled the code). The port's limits are above both, so it
//! answers every input TypeScript answers.

mod common;

use common::{on_big_stack, sp, TestPack};
use serde_json::{json, Value};
use xpl_core::{split_lines, AnalysisCapabilities, Error, FileLanguage, Reference, SymbolKind};
use xpl_indexer::http::{resolve_requests, HttpSites};
use xpl_indexer::languages::types::SymbolDraft;
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::resolve::heuristic::{resolve_heuristic, ResolverFile, ResolverInput};
use xpl_indexer::symbols::{assemble_symbols, SymbolLookup};
use xpl_indexer::{SiteDraft, SiteKind, Span};

/// One file of `n` classes: class `Ck` extends `C(k+1).X`, so the bases of `C0` are found through every
/// other class.
fn class_chain(n: usize) -> Result<Vec<Reference>, Error> {
    let pack: &'static TestPack = Box::leak(Box::new(TestPack {
        id: "t",
        languages: &[FileLanguage::Typescript],
        capabilities: AnalysisCapabilities::default(),
    }));
    let mut drafts = Vec::new();
    let mut sites = Vec::new();
    for k in 0..n {
        let line = k as i64 + 1;
        drafts.push(SymbolDraft::new(
            format!("C{k}"),
            SymbolKind::Class,
            Span::new(line, 1, line, 20),
        ));
        sites.push(SiteDraft::new(
            SiteKind::Extends,
            "X",
            vec![format!("C{}", k + 1)],
            sp(line),
        ));
    }
    let text = "x\n".repeat(n + 1);
    let entries = assemble_symbols("a.ts", &split_lines(&text), &drafts).entries;
    let files = [ResolverFile {
        path: "a.ts".to_string(),
        language: FileLanguage::Typescript,
        pack,
        sites,
        imports: Vec::new(),
        type_facts: Vec::new(),
        exports: Vec::new(),
        data: None,
    }];
    let repo = SourceRepoView::new("/r", &["a.ts".to_string()], None);
    resolve_heuristic(&ResolverInput {
        files: &files,
        resolve_files: None,
        entries: &entries,
        lookup: &SymbolLookup::new(&entries),
        repo: &repo,
        on_name_match: None,
    })
}

/// Router `rk` is mounted under router `r(k+1)`, `n` times; one route on `r0` and one request for it.
fn mount_chain(n: usize) -> Result<Vec<Reference>, Error> {
    let mounts: Vec<Value> = (0..n)
        .map(|k| {
            json!({
                "prefix": "/p",
                "router": format!("r{k}"),
                "parent": { "name": format!("r{}", k + 1), "site": sp(3) }
            })
        })
        .collect();
    let sites: Vec<HttpSites> = serde_json::from_value(json!([{
        "file": "a.ts",
        "routes": [{
            "method": "GET",
            "path": "/x",
            "handler": { "symbol": "h" },
            "router": { "name": "r0", "site": sp(1) }
        }],
        "requests": [{ "method": "GET", "path": "/x", "site": sp(2) }],
        "mounts": mounts
    }]))
    .expect("http sites");
    resolve_requests(&sites, &[], &[])
}

fn message(result: Result<Vec<Reference>, Error>) -> String {
    result.expect_err("an error").to_string()
}

#[test]
fn the_longest_class_chain_typescript_resolves_resolves() {
    let refs = on_big_stack(|| class_chain(1180)).expect("references");
    assert_eq!(refs, Vec::new());
}

#[test]
fn a_class_chain_past_the_limit_is_typescripts_stack_overflow_not_a_crash() {
    let error = message(on_big_stack(|| class_chain(20_000)));
    assert_eq!(error, "Maximum call stack size exceeded");
}

#[test]
fn the_longest_mount_chain_typescript_follows_is_followed() {
    let refs = on_big_stack(|| mount_chain(1864)).expect("references");
    assert_eq!(refs, Vec::new());
}

#[test]
fn a_mount_chain_past_the_limit_is_typescripts_stack_overflow_not_a_crash() {
    let error = message(on_big_stack(|| mount_chain(10_000)));
    assert_eq!(error, "Maximum call stack size exceeded");
}
