//! What the rest of the base promises and no test of TypeScript covers on its own: parsing for a pack, the
//! depth limit, the pack registry, the per-owner cache, stopping on a signal, single-file exclusion checks,
//! git through `GitOptions`, and the pinned grammar versions.

mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::{empty_dir, git, make_dir, make_repo, repo_root, write_files};
use xpl_core::{AnalysisCapabilities, Error, ExclusionReason, FileLanguage, FilePath};
use xpl_indexer::abort::{throw_if_aborted, AbortSignal, ABORT_MESSAGE};
use xpl_indexer::commit::{work_tree_status, StatusFileCache};
use xpl_indexer::files::{
    detect_git, discover_files, file_exclusion, is_index_input_file, read_source, run_git,
    DiscoverOptions, DiscoveredFile, GitOptions, MAX_FILE_BYTES,
};
use xpl_indexer::languages::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, LanguagePack, PackCache, PackRefs,
    PackageScope, RepoView,
};
use xpl_indexer::languages::{language_packs, pack_for, pack_for_file};
use xpl_indexer::parse::{
    parse_file, parse_with, with_parsed_file, ParserPool, MAX_TREE_DEPTH, STACK_OVERFLOW_MESSAGE,
};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::syntax::Node;
use xpl_indexer::syntax_errors::{find_syntax_errors, significant_syntax_errors};
use xpl_indexer::wasm::{grammar_crate, GrammarId, GRAMMAR_IDS, RUNTIME_CRATE};

/// A pack for JSON files that says how deep a tree it takes and which errors are in a type.
#[derive(Debug)]
struct Probe {
    depth: Option<usize>,
    in_type_from_row: usize,
}

impl ConfigurationReader for Probe {}

impl LanguagePack for Probe {
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::new()
    }
    fn id(&self) -> &'static str {
        "probe"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Json]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Json
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn refs(&self) -> PackRefs {
        PackRefs::None
    }
    fn extract(&self, _ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Ok(FileFacts::default())
    }
    fn classify_site(&self, _: &FileContext<'_>, _: i64, _: i64) -> Option<ClassifiedSite> {
        None
    }
    fn resolve_module(&self, _: &str, _: &str, _: &dyn RepoView) -> Vec<FilePath> {
        Vec::new()
    }
    fn error_in_type_position(&self, error: Node<'_>) -> bool {
        error.start_position().row >= self.in_type_from_row
    }
    fn max_tree_depth(&self) -> Option<usize> {
        self.depth
    }
}

static DEFAULT_DEPTH: Probe = Probe {
    depth: Some(MAX_TREE_DEPTH),
    in_type_from_row: 2,
};
static ANY_DEPTH: Probe = Probe {
    depth: None,
    in_type_from_row: usize::MAX,
};

// ─── parsing for a pack ─────────────────────────────────────────────────────────────────────────

#[test]
fn a_parsed_file_gives_the_pack_the_text_its_lines_and_the_tree() {
    let pool = ParserPool::new();
    let source = "{\r\n  \"a\": [1, \"é😀\"]\n}";
    let parsed = parse_with(
        &pool,
        &DEFAULT_DEPTH,
        "x/a.json",
        FileLanguage::Json,
        source,
    )
    .unwrap();
    let ctx = parsed.ctx();
    assert_eq!((ctx.file, ctx.language), ("x/a.json", FileLanguage::Json));
    assert_eq!(ctx.source, source);
    assert_eq!(ctx.lines, ["{", "  \"a\": [1, \"é😀\"]", "}"]);
    assert_eq!(ctx.tree.root_node().kind(), "document");
    assert_eq!(parsed.pack.id(), "probe");
    // one pool parses file after file with the same grammar
    let again = parse_with(&pool, &DEFAULT_DEPTH, "b.json", FileLanguage::Json, "[]").unwrap();
    assert_eq!(again.ctx().tree.root_node().text(), "[]");
    assert_eq!(ctx.tree.root_node().text(), source);
}

#[test]
fn a_file_without_a_pack_is_not_parsed() {
    let pool = ParserPool::new();
    assert!(parse_file(&pool, "notes.md", FileLanguage::Text, "# x")
        .unwrap()
        .is_none());
    let ran = with_parsed_file(&pool, "notes.md", FileLanguage::Text, "# x", |_, _| ()).unwrap();
    assert!(ran.is_none());
}

#[test]
fn a_tree_deeper_than_the_pack_takes_is_the_stack_overflow_typescript_reports() {
    let pool = ParserPool::new();
    let nested = |depth: usize| format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
    let shallow = nested(MAX_TREE_DEPTH - 10);
    assert!(parse_with(
        &pool,
        &DEFAULT_DEPTH,
        "a.json",
        FileLanguage::Json,
        &shallow
    )
    .is_ok());
    let deep = nested(20_000);
    let error = parse_with(&pool, &DEFAULT_DEPTH, "a.json", FileLanguage::Json, &deep)
        .err()
        .expect("too deep for the pack");
    assert_eq!(error.to_string(), STACK_OVERFLOW_MESSAGE);
    assert_eq!(error.to_string(), "Maximum call stack size exceeded");
    // a pack that walks without recursion says so, and gets the tree
    let parsed = parse_with(&pool, &ANY_DEPTH, "a.json", FileLanguage::Json, &deep).unwrap();
    assert!(parsed.ctx().tree.max_depth() > 20_000);
}

#[test]
fn a_pack_says_which_syntax_errors_are_harmless() {
    let pool = ParserPool::new();
    let source = "[\n  {\"a\": },\n  {\"b\": },\n  {\"c\": }\n]\n";
    let parsed = parse_with(&pool, &DEFAULT_DEPTH, "a.json", FileLanguage::Json, source).unwrap();
    let root = parsed.ctx().tree.root_node();
    let spots = |pack: Option<&dyn LanguagePack>| -> Vec<(i64, bool)> {
        find_syntax_errors(root, pack)
            .iter()
            .map(|spot| (spot.line, spot.in_type))
            .collect()
    };
    assert_eq!(spots(None), [(2, false), (3, false), (4, false)]);
    // the probe calls every error from the third line on one in a type
    let judged = find_syntax_errors(root, Some(&DEFAULT_DEPTH));
    assert_eq!(
        spots(Some(&DEFAULT_DEPTH)),
        [(2, false), (3, true), (4, true)]
    );
    // only the errors that are not in a type make the file one to warn about
    let file = significant_syntax_errors("a.json", &judged).expect("an error on line 2");
    assert_eq!(
        (file.file.as_str(), file.lines.as_slice()),
        ("a.json", [2].as_slice())
    );
}

#[test]
fn a_file_with_a_hundred_errors_reports_the_first_sixty_four() {
    // TypeScript on the same text: 64 spots, lines 2 to 65.
    let pool = ParserPool::new();
    let source = format!("[\n{}  1\n]\n", "  {\"a\": },\n".repeat(100));
    let parsed = parse_with(&pool, &ANY_DEPTH, "a.json", FileLanguage::Json, &source).unwrap();
    let spots = find_syntax_errors(parsed.ctx().tree.root_node(), None);
    let lines: Vec<i64> = spots.iter().map(|spot| spot.line).collect();
    assert_eq!(lines, (2..=65).collect::<Vec<i64>>());
}

// ─── the registry of packs ──────────────────────────────────────────────────────────────────────

#[test]
fn the_registry_lists_the_seven_packs_in_the_order_of_typescript() {
    let ids: Vec<&str> = language_packs().iter().map(|pack| pack.id()).collect();
    assert_eq!(
        ids,
        ["typescript", "python", "go", "java", "yaml", "json", "toml"]
    );
    // A language belongs to the pack that lists it, and to no other. A pack that is not ported yet lists
    // none, so this loop starts to check a pack on the day it lands.
    for pack in language_packs() {
        for &language in pack.languages() {
            assert_eq!(
                pack_for(language).map(|p| p.id()),
                Some(pack.id()),
                "{language}"
            );
            assert_eq!(
                pack_for_file("a.x", language).map(|p| p.id()),
                Some(pack.id())
            );
        }
    }
    assert!(pack_for(FileLanguage::Text).is_none());
    assert!(pack_for_file("README.md", FileLanguage::Text).is_none());
    assert!(pack_for_file("Makefile", FileLanguage::Text).is_none());
}

// ─── one value per type ─────────────────────────────────────────────────────────────────────────

#[test]
fn a_pack_cache_keeps_one_value_per_type_for_its_owner() {
    #[derive(Debug, PartialEq)]
    struct Roots(Vec<&'static str>);
    #[derive(Debug, PartialEq)]
    struct Count(usize);

    let cache = PackCache::default();
    assert!(cache.get::<Roots>().is_none());
    let mut made = 0;
    let roots = cache.get_or_init(|| {
        made += 1;
        Roots(vec!["src"])
    });
    let again = cache.get_or_init(|| {
        made += 1;
        Roots(vec!["other"])
    });
    assert_eq!(
        (&*roots, &*again, made),
        (&Roots(vec!["src"]), &Roots(vec!["src"]), 1)
    );
    // another type is another slot; `set` replaces
    assert!(cache.get::<Count>().is_none());
    cache.set(Count(1));
    cache.set(Count(2));
    assert_eq!(cache.get::<Count>().as_deref(), Some(&Count(2)));
    assert_eq!(cache.get::<Roots>().as_deref(), Some(&Roots(vec!["src"])));

    // a repository view and a tree each own one
    let view = SourceRepoView::new("/nowhere", &[], None);
    view.cache().set(Count(7));
    assert_eq!(view.cache().get::<Count>().as_deref(), Some(&Count(7)));
    let other = SourceRepoView::new("/nowhere", &[], None);
    assert!(other.cache().get::<Count>().is_none());
    let pool = ParserPool::new();
    let tree = pool.parse(GrammarId::Json, "{}").unwrap();
    tree.cache().set(Count(3));
    assert_eq!(tree.cache().get::<Count>().as_deref(), Some(&Count(3)));
}

// ─── stopping ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn an_aborted_signal_stops_discovery_and_git_with_the_error_of_an_abort_signal() {
    let signal = AbortSignal::new();
    assert!(!signal.aborted());
    assert!(signal.throw_if_aborted().is_ok());
    assert!(throw_if_aborted(Some(&signal)).is_ok());
    assert!(throw_if_aborted(None).is_ok());
    let dir = make_repo(&[("a.ts", "export {};\n")], true);
    let options = DiscoverOptions {
        signal: Some(signal.clone()),
        ..DiscoverOptions::default()
    };
    assert_eq!(discover_files(dir.path(), &options).unwrap().files.len(), 1);

    // a clone is the same signal
    signal.clone().abort();
    assert!(signal.aborted());
    assert_eq!(
        signal.throw_if_aborted().unwrap_err().to_string(),
        ABORT_MESSAGE
    );
    assert_eq!(ABORT_MESSAGE, "This operation was aborted");
    let Err(error) = discover_files(dir.path(), &options) else {
        panic!("discovery went on after the signal");
    };
    assert_eq!(error.to_string(), ABORT_MESSAGE);
    let stopped = GitOptions {
        signal: Some(signal),
        ..GitOptions::default()
    };
    assert_eq!(run_git(dir.path(), &["rev-parse", "HEAD"], &stopped), None);
    assert!(detect_git(dir.path(), Some(&stopped)).is_none());
}

// ─── git ────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn git_runs_where_and_how_the_options_say_and_failure_is_no_answer() {
    let dir = make_repo(&[("a.ts", "export {};\n")], true);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let plain = GitOptions::default();
    assert_eq!(
        run_git(dir.path(), &["rev-parse", "HEAD"], &plain).as_deref(),
        Some(format!("{head}\n").as_str())
    );
    assert_eq!(run_git(dir.path(), &["no-such-command"], &plain), None);
    let outside = empty_dir();
    assert_eq!(
        run_git(outside.path(), &["rev-parse", "HEAD"], &plain),
        None
    );
    assert!(detect_git(outside.path(), None).is_none());
    assert_eq!(
        run_git(&outside.join("missing"), &["version"], &plain),
        None
    );

    // global arguments point git at a repository that is not around the directory
    let elsewhere = GitOptions {
        args: vec![
            format!("--git-dir={}", dir.join(".git")),
            format!("--work-tree={}", dir.path()),
        ],
        ..GitOptions::default()
    };
    assert_eq!(
        run_git(outside.path(), &["rev-parse", "HEAD"], &elsewhere).as_deref(),
        Some(format!("{head}\n").as_str())
    );
    // the environment given is the whole environment
    let path = std::env::var("PATH").unwrap();
    let env = GitOptions {
        env: Some(vec![
            ("PATH".to_string(), path),
            ("GIT_DIR".to_string(), dir.join(".git")),
        ]),
        ..GitOptions::default()
    };
    assert_eq!(
        run_git(outside.path(), &["rev-parse", "HEAD"], &env).as_deref(),
        Some(format!("{head}\n").as_str())
    );
    let no_git = GitOptions {
        env: Some(vec![("PATH".to_string(), outside.path().to_string())]),
        ..GitOptions::default()
    };
    assert_eq!(run_git(dir.path(), &["rev-parse", "HEAD"], &no_git), None);
}

#[test]
fn the_status_of_a_work_tree_is_the_same_with_a_cache_of_file_checks_and_follows_the_files() {
    let dir = make_repo(&[("a.ts", "export {};\n")], true);
    write_files(dir.path(), &[("new.ts", "export const n = 1;\n")]);
    fs::write(dir.join("blob.bin"), [0u8, 1, 2]).unwrap();
    let mut cache = StatusFileCache::new();
    let plain = work_tree_status(dir.path(), None, None).unwrap();
    assert_eq!(plain.as_deref(), Some("?? new.ts"));
    let cached = work_tree_status(dir.path(), None, Some(&mut cache)).unwrap();
    assert_eq!(cached, plain);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache[&dir.join("blob.bin")].eligible, Some(false));
    assert_eq!(cache[&dir.join("new.ts")].eligible, Some(true));
    assert_eq!(
        work_tree_status(dir.path(), None, Some(&mut cache)).unwrap(),
        plain
    );
    // the binary file becomes text: its entry is checked again, because the file changed
    fs::write(dir.join("blob.bin"), "now text, and longer\n").unwrap();
    assert_eq!(
        work_tree_status(dir.path(), None, Some(&mut cache))
            .unwrap()
            .as_deref(),
        Some("?? blob.bin\0?? new.ts")
    );
    assert_eq!(cache[&dir.join("blob.bin")].eligible, Some(true));
    // outside git there is no status
    assert_eq!(
        work_tree_status(empty_dir().path(), None, None).unwrap(),
        None
    );
}

// ─── one file ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn one_file_is_excluded_for_the_reason_discovery_would_give() {
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("ok.ts", b"export {};\n".to_vec()),
        ("yarn.lock", b"x\n".to_vec()),
        ("image.bin", vec![1, 0, 2]),
        ("big.txt", vec![b'x'; MAX_FILE_BYTES as usize + 1]),
        ("x.patch.json", b"{}".to_vec()),
        (
            "page.html",
            br#"<script id="xpl-data" type="application/json">{"schema":"code-explainer/bundle@0"}"#.to_vec(),
        ),
        ("sub/dir/a.py", b"x = 1\n".to_vec()),
    ];
    let dir = make_dir(&files);
    symlink("ok.ts", dir.join("link.ts")).unwrap();
    let reason = |path: &str| file_exclusion(dir.path(), path);
    assert_eq!(reason("ok.ts"), None);
    assert_eq!(reason("sub/dir/a.py"), None);
    assert_eq!(reason("yarn.lock"), Some(ExclusionReason::Lockfile));
    assert_eq!(reason("image.bin"), Some(ExclusionReason::Binary));
    assert_eq!(reason("big.txt"), Some(ExclusionReason::Oversized));
    assert_eq!(reason("x.patch.json"), Some(ExclusionReason::Generated));
    assert_eq!(reason("page.html"), Some(ExclusionReason::Generated));
    assert_eq!(reason("link.ts"), Some(ExclusionReason::NonFile));
    assert_eq!(reason("sub"), Some(ExclusionReason::NonFile));
    assert_eq!(reason("gone.ts"), Some(ExclusionReason::Unreadable));
    assert_eq!(
        reason("node_modules/gone.ts"),
        Some(ExclusionReason::Dependency)
    );

    // the same question for git's clean-tree decision: yes, no, or cannot tell
    assert_eq!(is_index_input_file(&dir.join("ok.ts")), Some(true));
    assert_eq!(is_index_input_file(&dir.join("image.bin")), Some(false));
    assert_eq!(is_index_input_file(&dir.join("link.ts")), Some(false));
    assert_eq!(is_index_input_file(&dir.join("gone.ts")), None);
}

#[test]
fn a_source_is_the_text_discovery_kept_or_the_file_with_its_bom() {
    let dir = make_dir(&[("bom.ts", b"\xef\xbb\xbfconst a = 1;\r\n".as_slice())]);
    let discovered = discover_files(dir.path(), &DiscoverOptions::default()).unwrap();
    let file = &discovered.files[0];
    assert_eq!(file.text.as_deref(), Some("\u{feff}const a = 1;\r\n"));
    assert_eq!(read_source(file).unwrap(), "\u{feff}const a = 1;\r\n");
    // without the kept text the file is read, as it is then
    let unread = DiscoveredFile {
        text: None,
        ..file.clone()
    };
    fs::write(dir.join("bom.ts"), "changed").unwrap();
    assert_eq!(read_source(file).unwrap(), "\u{feff}const a = 1;\r\n");
    assert_eq!(read_source(&unread).unwrap(), "changed");
    fs::remove_file(dir.join("bom.ts")).unwrap();
    assert_eq!(
        read_source(&unread).unwrap_err().to_string(),
        format!(
            "ENOENT: no such file or directory, open '{}'",
            dir.join("bom.ts")
        )
    );
}

// ─── versions ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_crate_versions_the_cache_key_names_are_the_ones_cargo_links() {
    let lock = fs::read_to_string(repo_root().join("rust/Cargo.lock")).unwrap();
    let locked = |name: &str| -> Vec<&str> {
        let mut versions = Vec::new();
        let mut lines = lock.lines();
        while let Some(line) = lines.next() {
            if line == format!("name = \"{name}\"") {
                let version = lines.next().unwrap();
                versions.push(
                    version
                        .strip_prefix("version = \"")
                        .and_then(|v| v.strip_suffix('"'))
                        .unwrap(),
                );
            }
        }
        versions
    };
    assert_eq!(locked(RUNTIME_CRATE.name), [RUNTIME_CRATE.version]);
    for &id in GRAMMAR_IDS {
        let source = grammar_crate(id);
        assert_eq!(locked(source.name), [source.version], "{id}");
    }
}
