//! Port of `packages/core/test/helpers.ts`: what the test files share. Use it with `mod common;`.
//!
//! Two families, and every later test file uses both:
//!
//! - **Indexes.** [`make_world`] builds a `SymbolIndex` and its `IndexModel` from inline file contents and
//!   declared symbols and references ([`file`], [`sym`], [`reference`]). Hashes are computed with the real
//!   `hash_text` / `slice_lines`, so anchors made against a world resolve exactly like they would against a real
//!   index. [`jobrunner`] is the world most tests start from.
//! - **Explainers.** [`empty_explainer`], [`group`], [`concept`], [`edge`], [`graph_view`] and
//!   [`sequence_view`] build typed parts. TypeScript's `over` argument is struct update syntax:
//!   `Node { summary: Some("...".into()), ..group("grp:a", &["file:a.ts"]) }`. Turn the whole into the stored
//!   document with `Explainer::from_data(&data)`.
//!
//! A third family reads files: [`repo_root`] for fixtures and committed explainers, and [`cases`],
//! [`golden_indexes`] and [`expected`] for `tests/golden/`, where the TypeScript recorder stored real indexes and
//! what TypeScript answered about them.
//!
//! `anchor(world, input)` is in the block of `anchors.rs` at the end of this file.
//!
//! Add helpers freely. Do not change what an existing one builds: other test files assert on it.

// each test file is its own crate and uses a part of this
#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;

use indexmap::IndexMap;
use serde_json::Value;
use xpl_core::{
    hash_text, slice_lines, split_lines, Anchor, Concept, Edge, EdgeKind, ExplainerData,
    ExplainerIndex, ExplainerRepo, FileLanguage, GraphView, GraphViewType, IndexModel, IndexedFile,
    IndexedSymbol, Node, NodeKind, Origin, Provenance, Range, Reference, ReferenceKind, Resolution,
    Scope, SequenceStep, SequenceView, SequenceViewType, SymbolIndex, SymbolKind, EXPLAINER_SCHEMA,
    INDEX_SCHEMA,
};

#[derive(Clone, Debug)]
pub struct FileDecl {
    pub path: String,
    /// Full text. Default: `lines` filler lines.
    pub text: Option<String>,
    pub lines: Option<i64>,
    pub language: Option<FileLanguage>,
}

/// `{ path }`: ten filler lines of TypeScript, unless `text`, `lines` or `language` say otherwise.
pub fn file(path: &str) -> FileDecl {
    FileDecl {
        path: path.to_string(),
        text: None,
        lines: None,
        language: None,
    }
}

impl FileDecl {
    pub fn text(mut self, text: &str) -> FileDecl {
        self.text = Some(text.to_string());
        self
    }
    pub fn lines(mut self, lines: i64) -> FileDecl {
        self.lines = Some(lines);
        self
    }
    pub fn language(mut self, language: FileLanguage) -> FileDecl {
        self.language = Some(language);
        self
    }
}

#[derive(Clone, Debug)]
pub struct SymbolDecl {
    /// `"<file>#<symbol path>"`.
    pub id: String,
    pub kind: Option<SymbolKind>,
    /// 1-based inclusive lines.
    pub start: i64,
    pub end: i64,
    /// Parent symbol id; inferred from the path (`A.b` -> `A`) when that symbol is declared.
    pub parent: Option<String>,
}

/// `{ id, start, end }`. The kind defaults to "method" with a parent, else "function".
pub fn sym(id: &str, start: i64, end: i64) -> SymbolDecl {
    SymbolDecl {
        id: id.to_string(),
        kind: None,
        start,
        end,
        parent: None,
    }
}

impl SymbolDecl {
    pub fn kind(mut self, kind: SymbolKind) -> SymbolDecl {
        self.kind = Some(kind);
        self
    }
    pub fn parent(mut self, parent: &str) -> SymbolDecl {
        self.parent = Some(parent.to_string());
        self
    }
}

#[derive(Clone, Debug)]
pub struct RefDecl {
    /// A symbol id, or a module scope `"<file>#"`.
    pub from: String,
    pub to: String,
    pub kind: Option<ReferenceKind>,
    pub line: i64,
    pub end_line: Option<i64>,
    pub resolution: Option<Resolution>,
}

/// `{ from, to, line }`: a precise call on one line, unless `kind`, `end_line` or `resolution` say otherwise.
pub fn reference(from: &str, to: &str, line: i64) -> RefDecl {
    RefDecl {
        from: from.to_string(),
        to: to.to_string(),
        kind: None,
        line,
        end_line: None,
        resolution: None,
    }
}

impl RefDecl {
    pub fn kind(mut self, kind: ReferenceKind) -> RefDecl {
        self.kind = Some(kind);
        self
    }
    pub fn end_line(mut self, end_line: i64) -> RefDecl {
        self.end_line = Some(end_line);
        self
    }
    pub fn resolution(mut self, resolution: Resolution) -> RefDecl {
        self.resolution = Some(resolution);
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct WorldDecl {
    pub commit: Option<String>,
    pub files: Vec<FileDecl>,
    pub symbols: Vec<SymbolDecl>,
    pub refs: Vec<RefDecl>,
}

pub struct World {
    /// A copy of the index the model was built from. Changing it does not change `model`: build a new
    /// `IndexModel` from the changed index.
    pub index: SymbolIndex,
    pub model: IndexModel,
    /// Current file texts (replace an entry to simulate an edit, then rebuild the index).
    pub texts: IndexMap<String, String>,
}

impl World {
    /// TypeScript's `getText`: the text of a file, `None` for a file the world does not have.
    pub fn get_text(&self, file: &str) -> Option<&str> {
        self.texts.get(file).map(String::as_str)
    }
}

/// `total` lines; `overrides` sets given (1-based) lines, the rest are `// <n>` filler.
pub fn text_with(total: i64, overrides: &[(i64, &str)]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for n in 1..=total {
        let given = overrides.iter().find(|(line, _)| *line == n);
        lines.push(match given {
            Some((_, text)) => text.to_string(),
            None => format!("// {n}"),
        });
    }
    lines.join("\n")
}

/// The file and the symbol path of a symbol id, cut at the first "#".
pub fn split_id(id: &str) -> (&str, &str) {
    id.split_once('#')
        .expect("a symbol id of a test has a # in it")
}

pub fn make_world(decl: WorldDecl) -> World {
    let mut texts: IndexMap<String, String> = IndexMap::new();
    let files: Vec<IndexedFile> = decl
        .files
        .iter()
        .map(|f| {
            let text = f
                .text
                .clone()
                .unwrap_or_else(|| text_with(f.lines.unwrap_or(10), &[]));
            let entry = IndexedFile {
                path: f.path.clone(),
                language: f.language.unwrap_or(FileLanguage::Typescript),
                hash: hash_text(&text),
                lines: split_lines(&text).len() as i64,
            };
            texts.insert(f.path.clone(), text);
            entry
        })
        .collect();
    let declared: Vec<&str> = decl.symbols.iter().map(|s| s.id.as_str()).collect();
    let symbols: Vec<IndexedSymbol> = decl
        .symbols
        .iter()
        .map(|s| {
            let (file, path) = split_id(&s.id);
            let inferred_parent = path
                .rfind('.')
                .map(|dot| format!("{file}#{}", &path[..dot]))
                .filter(|parent| declared.contains(&parent.as_str()));
            let parent = s.parent.clone().or(inferred_parent);
            let range = Range::lines(s.start, s.end);
            let text = texts
                .get(file)
                .expect("the file of a declared symbol is declared too");
            IndexedSymbol {
                id: s.id.clone(),
                file: file.to_string(),
                path: path.to_string(),
                kind: s.kind.unwrap_or(if parent.is_some() {
                    SymbolKind::Method
                } else {
                    SymbolKind::Function
                }),
                range,
                hash: hash_text(&slice_lines(text, &range)),
                parent,
                provider: None,
            }
        })
        .collect();
    let refs: Vec<Reference> = decl
        .refs
        .iter()
        .map(|r| Reference {
            provider: None,
            from: r.from.clone(),
            to: r.to.clone(),
            kind: r.kind.unwrap_or(ReferenceKind::Call),
            site: Range {
                start_line: r.line,
                start_col: Some(5),
                end_line: r.end_line.unwrap_or(r.line),
                end_col: Some(30),
            },
            resolution: r.resolution.unwrap_or(Resolution::Precise),
        })
        .collect();
    let index = SymbolIndex {
        schema: INDEX_SCHEMA.to_string(),
        commit: decl.commit.unwrap_or_else(|| "c1".to_string()),
        tool: "test".to_string(),
        languages: IndexMap::new(),
        root: None,
        files,
        symbols,
        refs,
        providers: None,
        analysis: None,
        resources: None,
        pruned: None,
    };
    World {
        model: IndexModel::new(index.clone()),
        index,
        texts,
    }
}

// ─── The job runner world (shaped like the handoff example) ─────────────────────────────────────

/// `Runner.dispatch` is lines 42-88 of runner.ts, as in the handoff example. TypeScript's `RUNNER_TEXT`.
pub fn runner_text() -> String {
    text_with(
        100,
        &[
            (42, "  async dispatch(): Promise<void> {"),
            (46, "      const job = await this.queue.pop();"),
            (60, "        result = await worker.run("),
            (61, "          job, { timeoutMs: this.config.timeoutMs });"),
            (
                72,
                "      // Retry policy: exponential backoff up to maxRetries, then dead-letter.",
            ),
            (73, "      const attempts = job.attempts + 1;"),
            (74, "      if (attempts <= this.config.retry.maxRetries) {"),
            (
                75,
                "        const backoff = backoffDelay(attempts, this.config.retry);",
            ),
            (76, "        await this.queue.requeue("),
            (77, "          job,"),
            (78, "          backoff);"),
            (79, "      } else {"),
            (
                80,
                "        await this.queue.deadLetter(job, result.error);",
            ),
            (88, "  }"),
        ],
    )
}

/// TypeScript's `JOBRUNNER`. To change a part, as `jobrunner({ refs })` does:
/// `make_world(WorldDecl { refs: vec![...], ..jobrunner_decl() })`.
pub fn jobrunner_decl() -> WorldDecl {
    let dispatch = "src/runner.ts#Runner.dispatch";
    WorldDecl {
        commit: None,
        files: vec![
            file("src/runner.ts").text(&runner_text()),
            file("src/queue.ts").lines(60),
            file("src/worker.ts").lines(40),
            file("src/metrics.ts").lines(20),
            file("src/util/sleep.ts").lines(5),
            file("config/default.yaml")
                .lines(20)
                .language(FileLanguage::Yaml),
            file("test/retry.test.ts").lines(30),
        ],
        symbols: vec![
            sym("src/runner.ts#Runner", 10, 95).kind(SymbolKind::Class),
            sym("src/runner.ts#Runner.start", 20, 28),
            sym("src/runner.ts#Runner.stop", 30, 40),
            sym("src/runner.ts#Runner.dispatch", 42, 88),
            sym("src/runner.ts#Runner.log", 90, 93),
            sym("src/runner.ts#backoffDelay", 97, 100).kind(SymbolKind::Function),
            sym("src/queue.ts#Queue", 1, 58).kind(SymbolKind::Class),
            sym("src/queue.ts#Queue.pop", 5, 15),
            sym("src/queue.ts#Queue.requeue", 17, 30),
            sym("src/queue.ts#Queue.ack", 32, 40),
            sym("src/queue.ts#Queue.deadLetter", 42, 55),
            sym("src/worker.ts#Worker", 1, 38).kind(SymbolKind::Class),
            sym("src/worker.ts#Worker.run", 5, 36),
            sym("src/metrics.ts#onJobCompleted", 3, 15).kind(SymbolKind::Function),
            sym("src/util/sleep.ts#sleep", 1, 5).kind(SymbolKind::Function),
            sym("config/default.yaml#retry", 13, 16).kind(SymbolKind::Key),
            sym("config/default.yaml#retry.maxRetries", 14, 14).kind(SymbolKind::Key),
            sym("config/default.yaml#retry.backoffMs", 15, 15).kind(SymbolKind::Key),
        ],
        refs: vec![
            reference(dispatch, "src/queue.ts#Queue.pop", 46),
            reference(dispatch, "src/worker.ts#Worker.run", 60).end_line(61),
            reference(dispatch, "src/queue.ts#Queue.requeue", 76).end_line(78),
            reference(dispatch, "src/queue.ts#Queue.ack", 68),
            reference(dispatch, "src/queue.ts#Queue.deadLetter", 80),
            reference(dispatch, "src/util/sleep.ts#sleep", 48).resolution(Resolution::Heuristic),
            reference(dispatch, "src/runner.ts#backoffDelay", 75),
            reference("src/runner.ts#Runner.start", dispatch, 22),
            reference("src/runner.ts#", "src/queue.ts#Queue", 2).kind(ReferenceKind::Import),
            reference("src/runner.ts#", "src/worker.ts#Worker", 3).kind(ReferenceKind::Import),
            reference("src/worker.ts#Worker.run", "src/util/sleep.ts#sleep", 20),
            reference("src/metrics.ts#onJobCompleted", "src/queue.ts#Queue", 5)
                .kind(ReferenceKind::TypeRef),
        ],
    }
}

pub fn jobrunner() -> World {
    make_world(jobrunner_decl())
}

// ─── Explainer builders ─────────────────────────────────────────────────────────────────────────

/// TypeScript's `LLM`: `{ origin: "llm", commit: "c1" }`.
pub fn llm() -> Provenance {
    Provenance {
        origin: Origin::Llm,
        commit: Some("c1".to_string()),
        user_fields: None,
    }
}

/// TypeScript's `USER`: `{ origin: "user" }`.
pub fn user() -> Provenance {
    Provenance {
        origin: Origin::User,
        commit: None,
        user_fields: None,
    }
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

/// An explainer with nothing in it. `ExplainerData { nodes: vec![...], ..empty_explainer() }` adds parts;
/// `Explainer::from_data(&data)` is the stored document that `validate`, `apply` and the model take.
pub fn empty_explainer() -> ExplainerData {
    ExplainerData {
        schema: EXPLAINER_SCHEMA.to_string(),
        title: "Test".to_string(),
        repo: ExplainerRepo {
            name: "acme/jobrunner".to_string(),
            url: None,
            commit: "c1".to_string(),
        },
        index: ExplainerIndex {
            path: ".explainer/index-c1.json".to_string(),
            commit: "c1".to_string(),
        },
        scope: None,
        review: None,
        change: None,
        nodes: Vec::new(),
        edges: Vec::new(),
        concepts: Vec::new(),
        views: Vec::new(),
        tours: Vec::new(),
    }
}

pub fn group(id: &str, members: &[&str]) -> Node {
    Node {
        id: id.to_string(),
        kind: NodeKind::Group,
        label: id.strip_prefix("grp:").unwrap_or(id).to_string(),
        summary: None,
        detail: None,
        parent: Some("repo".to_string()),
        members: Some(ids(members)),
        role: None,
        tech: None,
        opens: None,
        sketch: None,
        anchors: Vec::new(),
        provenance: llm(),
    }
}

pub fn concept(id: &str, anchors: Vec<Anchor>) -> Concept {
    Concept {
        id: id.to_string(),
        label: id.strip_prefix("concept:").unwrap_or(id).to_string(),
        summary: None,
        detail: None,
        anchors,
        related: None,
        provenance: llm(),
    }
}

pub fn edge(id: &str, from: &str, to: &str, anchors: Vec<Anchor>) -> Edge {
    Edge {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        kind: EdgeKind::Emits,
        label: id.strip_prefix("edge:").unwrap_or(id).to_string(),
        summary: None,
        detail: None,
        via: None,
        anchors,
        provenance: llm(),
    }
}

fn repo_scope() -> Scope {
    Scope {
        root: "repo".to_string(),
        depth: 1,
        question: None,
        entry_points: None,
    }
}

pub fn graph_view(id: &str, include: &[&str]) -> GraphView {
    GraphView {
        id: id.to_string(),
        r#type: GraphViewType::Graph,
        title: id.to_string(),
        scope: repo_scope(),
        include: ids(include),
        edge_kinds: None,
        hidden: None,
        exclude_files: None,
        stubs: None,
        box_text: None,
        render: None,
        layout: None,
        provenance: llm(),
    }
}

pub fn sequence_view(id: &str, participants: &[&str], steps: Vec<SequenceStep>) -> SequenceView {
    SequenceView {
        id: id.to_string(),
        r#type: SequenceViewType::Sequence,
        title: id.to_string(),
        scope: repo_scope(),
        participants: ids(participants),
        steps,
        frames: None,
        layout: None,
        provenance: llm(),
    }
}

// ─── Files: the repository and tests/golden ─────────────────────────────────────────────────────

/// The root of the repository (where `fixtures/` and `.explainer/` are).
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// `tests/golden/`: real indexes and what TypeScript answered about them.
pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn golden_json(name: &str) -> Value {
    let path = golden_dir().join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// One section of `tests/golden/cases.json`: what `@xpl/core` answers without an index ("util", "text",
/// "glob", "languages", "ids", "constants").
pub fn cases(section: &str) -> Value {
    golden_json("cases.json")[section][0].clone()
}

/// Every index in `tests/golden/`, as `(name, text of the file)`: `("ts-jobrunner", "{...}\n")`. The seven
/// fixture indexes are committed. `("xpl", ...)`, the repository's own index, is there only where the
/// TypeScript recorder ran (it is about 20 MB and git ignores it).
pub fn golden_indexes() -> Vec<(String, String)> {
    let dir = golden_dir();
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".index.json").map(str::to_string))
        .collect();
    names.sort();
    assert!(names.len() >= 7, "the fixture indexes are committed");
    names
        .into_iter()
        .map(|name| {
            let path = dir.join(format!("{name}.index.json"));
            let text =
                fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (name, text)
        })
        .collect()
}

/// A golden index, parsed.
pub fn read_index(text: &str) -> SymbolIndex {
    serde_json::from_str(text).expect("a golden index parses")
}

/// `tests/golden/<name>.expected.json`: what `@xpl/core` answers about the index `<name>`.
pub fn expected(name: &str) -> Value {
    golden_json(&format!("{name}.expected.json"))
}

/// The strings of a JSON list.
pub fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item.as_str().expect("a string"))
        .collect()
}

// ─── Added with model.rs, stubs.rs, levels.rs, sequence.rs and flow.rs ──────────────────────────
//
// One block, so that it merges with what other porters add: explainers as the loose JSON the model reads,
// and `tests/golden/model.cases.json` and `<name>.model.json`.

/// TypeScript's `emptyExplainer(over)` as the stored document: [`empty_explainer`] with the keys of `over`
/// put over it. `Value::Null` in `over` removes the key (TypeScript's `nodes: undefined`).
pub fn explainer_with(over: Value) -> xpl_core::Explainer {
    let mut explainer = xpl_core::Explainer::from_data(&empty_explainer());
    if let Value::Object(over) = over {
        for (key, value) in over {
            if value.is_null() {
                xpl_core::util::delete_field(&mut explainer.0, &key);
            } else {
                xpl_core::util::set_field(&mut explainer.0, &key, value);
            }
        }
    }
    explainer
}

/// A typed part ([`group`], [`edge`], ...) as the JSON an explainer stores, to put into [`explainer_with`].
pub fn stored<T: serde::Serialize>(part: &T) -> Value {
    serde_json::to_value(part).expect("a typed part is JSON")
}

/// Two JSON values are the same text: the same values with the keys in the same order.
#[track_caller]
pub fn assert_same_json(actual: &Value, expected: &Value, what: &str) {
    let (actual, expected) = (actual.to_string(), expected.to_string());
    assert!(
        actual == expected,
        "{what}\n   rust: {actual}\n   ts:   {expected}"
    );
}

/// One section of `tests/golden/model.cases.json`: "loose" (JavaScript's conversions of loose JSON, labels,
/// stub policies and ghost keys), "index" (a small index), "wheres" (places in it), "models" (explainers with
/// malformed entries over that index, and what the TypeScript model answers) and "views" (sequence and flow
/// views of every shape).
pub fn model_cases(section: &str) -> Vec<Value> {
    golden_json("model.cases.json")[section]
        .as_array()
        .unwrap_or_else(|| panic!("model.cases.json has a list {section}"))
        .clone()
}

/// The small index of `model.cases.json`.
pub fn small_index() -> IndexModel {
    let index: SymbolIndex =
        serde_json::from_value(model_cases("index").remove(0)).expect("the small index");
    IndexModel::new(index)
}

/// A committed explainer, the golden index it is built over, and what the TypeScript model answers.
pub struct GoldenModel {
    pub name: String,
    pub explainer: xpl_core::Explainer,
    pub index: IndexModel,
    /// `tests/golden/<name>.model.json`.
    pub answers: Value,
}

/// The explainers of the ts, py and go fixtures, and xpl's own where the TypeScript recorder built its
/// index and `xpl.model.json` (git ignores both).
pub fn golden_models() -> Vec<GoldenModel> {
    let dir = golden_dir();
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.model.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.model.json"));
        let path = answers["explainer"][0].as_str().expect("a path");
        let text =
            fs::read_to_string(repo_root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            Some(hash_text(&text).as_str()),
            answers["explainer"][1].as_str(),
            "{path} changed after {name}.model.json was written: update the golden (rust/PORTING.md, \"Tests\")"
        );
        let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
        found.push(GoldenModel {
            explainer: xpl_core::Explainer::from_value(value).expect("an explainer is an object"),
            index: IndexModel::new(read_index(&index_text)),
            answers,
            name,
        });
    }
    assert!(
        found.len() >= 3,
        "the model answers of the fixtures are committed"
    );
    found
}

/// One section of `tests/golden/feedback.cases.json`: what feedback.ts answers. Every entry is its
/// arguments, then `{ "ok": result }` or `{ "error": message }`.
pub fn feedback_cases(section: &str) -> Vec<Value> {
    golden_json("feedback.cases.json")[section]
        .as_array()
        .unwrap_or_else(|| panic!("feedback.cases.json has a list {section}"))
        .clone()
}

// ─── Added with anchors.rs, change.rs, implementations.rs, review.rs and query.rs ───────────────
//
// One block, so that it merges with what other porters add: `anchor(world, input)`, text caches over a
// world, and `tests/golden/regexp.cases.json`, `source.cases.json` and `<name>.source.json`.

/// A text cache over the current texts of a world: TypeScript's `new TextCache(world.getText)`.
pub fn world_texts(world: &World) -> xpl_core::TextCache<'_> {
    xpl_core::TextCache::new(|file| world.texts.get(file).cloned())
}

/// TypeScript's `anchor(world, input)`: the anchor `make_anchor` builds, or a panic with its message.
#[track_caller]
pub fn anchor(world: &World, input: Value) -> Anchor {
    let texts = world_texts(world);
    match xpl_core::make_anchor(&input, &world.model, &texts, &Default::default()) {
        Ok(anchor) => anchor,
        Err(error) => panic!("anchor({input}): {error}"),
    }
}

/// One list of `tests/golden/<file>`: every golden file of this block is an object of lists.
pub fn golden_list(file: &str, section: &str) -> Vec<Value> {
    golden_json(file)[section]
        .as_array()
        .unwrap_or_else(|| panic!("{file} has a list {section}"))
        .clone()
}

/// An index a golden file carries, as a model.
pub fn model_of(index: &Value) -> IndexModel {
    IndexModel::new(serde_json::from_value::<SymbolIndex>(index.clone()).expect("an index"))
}

/// The text of a file in the JSON object of texts a golden file carries (`{ "src/a.ts": "..." }`).
pub fn text_in(texts: &Value, file: &str) -> Option<String> {
    texts.get(file).and_then(Value::as_str).map(str::to_string)
}

/// What TypeScript threw where the golden file expected an answer (`{ "throws": message }`, written by
/// `safe()` in the TypeScript recorder).
pub fn thrown(answer: &Value) -> Option<&str> {
    match answer.as_object() {
        Some(object) if object.len() == 1 => object.get("throws").and_then(Value::as_str),
        _ => None,
    }
}

/// Compares many answers and reports every one that differs, not only the first.
#[derive(Default)]
pub struct Differences {
    seen: usize,
    wrong: Vec<String>,
}

impl Differences {
    /// The same values, whatever the order of the keys (what `toEqual` checks).
    pub fn same(&mut self, what: impl FnOnce() -> String, actual: &Value, expected: &Value) {
        self.seen += 1;
        if actual != expected {
            self.wrong.push(format!(
                "{}\n   rust: {actual}\n   ts:   {expected}",
                what()
            ));
        }
    }

    /// The same text: the same values with the keys in the same order.
    pub fn same_text(&mut self, what: impl FnOnce() -> String, actual: &Value, expected: &Value) {
        self.seen += 1;
        let (actual_text, expected_text) = (actual.to_string(), expected.to_string());
        if actual_text != expected_text {
            self.wrong.push(format!(
                "{}\n   rust: {actual}\n   ts:   {expected}",
                what()
            ));
        }
    }

    #[track_caller]
    pub fn finish(self) {
        assert!(self.seen > 0, "nothing was compared");
        assert!(
            self.wrong.is_empty(),
            "{} of {} answers differ from TypeScript:\n{}",
            self.wrong.len(),
            self.seen,
            self.wrong.join("\n")
        );
    }
}

/// A real index with what TypeScript answers about it (`tests/golden/<name>.source.json`), the texts of its
/// files, and the committed explainer of that repository where there is one.
pub struct GoldenSource {
    pub name: String,
    pub index: IndexModel,
    pub explainer: Option<xpl_core::Explainer>,
    answers: Value,
    texts: std::collections::HashMap<String, String>,
}

impl GoldenSource {
    /// One list of the answers.
    pub fn list(&self, section: &str) -> Vec<Value> {
        self.answers[section]
            .as_array()
            .unwrap_or_else(|| panic!("{}.source.json has a list {section}", self.name))
            .clone()
    }

    /// What a reader of the TypeScript recorder answers for a file: `real` is the text the index was built from, `none`
    /// has no text, and `shifted` is the real text one line further down, behind a line that is not ASCII.
    pub fn read(&self, reader: &str, file: &str) -> Option<String> {
        let text = self.texts.get(file);
        match reader {
            "real" => text.cloned(),
            "none" => None,
            "shifted" => text.map(|text| format!("// é😀 moved\n{text}")),
            other => panic!("no reader {other}"),
        }
    }

    /// A text cache over one of the readers.
    pub fn texts<'a>(&'a self, reader: &'a str) -> xpl_core::TextCache<'a> {
        xpl_core::TextCache::new(move |file| self.read(reader, file))
    }
}

/// The real indexes that have a `<name>.source.json`: the seven fixtures, and xpl's own where the
/// TypeScript recorder built it (git ignores it) and the files are still the ones it read.
///
/// The files are read from this checkout, or from the one `XPL_REPO` names.
pub fn golden_sources() -> Vec<GoldenSource> {
    let dir = golden_dir();
    let checkout = std::env::var_os("XPL_REPO").map_or_else(repo_root, PathBuf::from);
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.source.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.source.json"));
        let index = read_index(&index_text);
        let root = checkout.join(answers["root"][0].as_str().expect("a directory"));
        let texts: std::collections::HashMap<String, String> = index
            .files
            .iter()
            .filter_map(|file| {
                // as Node reads a file: bytes that are not UTF-8 become U+FFFD
                let text =
                    String::from_utf8_lossy(&fs::read(root.join(&file.path)).ok()?).into_owned();
                (hash_text(&text) == file.hash).then(|| (file.path.clone(), text))
            })
            .collect();
        let explainer = answers["explainer"][0].as_array().map(|entry| {
            let path = entry[0].as_str().expect("a path");
            let text =
                fs::read_to_string(checkout.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
            (hash_text(&text).as_str() == entry[1].as_str().expect("a hash")).then(|| {
                serde_json::from_str::<Value>(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
            })
        });
        let same_files = answers["readable"][0].as_u64() == Some(texts.len() as u64);
        if !same_files || explainer == Some(None) {
            // xpl's own files change with every commit; a fixture changes only together with its index
            assert_eq!(name, "xpl", "fixtures/{name} changed after {name}.source.json was written: update the golden (rust/PORTING.md, \"Tests\")");
            eprintln!(
                "xpl.source.json is left out: {} of the {} files it was written from are the same here",
                texts.len(),
                answers["readable"][0]
            );
            continue;
        }
        found.push(GoldenSource {
            index: IndexModel::new(index),
            explainer: explainer.flatten().map(|value| {
                xpl_core::Explainer::from_value(value).expect("an explainer is an object")
            }),
            answers,
            texts,
            name,
        });
    }
    assert!(
        found.len() >= 7,
        "the source answers of the fixtures are committed"
    );
    eprintln!(
        "compared with TypeScript on {}",
        found
            .iter()
            .map(|source| source.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    found
}

// ─── Added with graph.rs, focus.rs, prune.rs, related_files.rs and source_files.rs ──────────────
//
// One block, so that it merges with what other porters add: values a golden file carries as a hash,
// `tests/golden/graph.cases.json` and `<name>.graph.json`.

/// The hash a golden file carries in place of a long value (`carry()` in the TypeScript recorder writes
/// `{ "digest": [...sizes, hash] }`), or `None` for a value it carries whole.
pub fn carried_digest(expected: &Value) -> Option<&str> {
    match expected.as_object() {
        Some(object) if object.len() == 1 => object.get("digest")?.as_array()?.last()?.as_str(),
        _ => None,
    }
}

impl Differences {
    /// The same text as the value a golden file carries: whole, or as the hash of its JSON text.
    ///
    /// To read a value whose hash differs, set `XPL_GOLDEN_DUMP` to a directory: the Rust value is written
    /// there, under the hash it has.
    pub fn carried(&mut self, what: impl FnOnce() -> String, actual: &Value, expected: &Value) {
        let Some(hash) = carried_digest(expected) else {
            return self.same_text(what, actual, expected);
        };
        self.seen += 1;
        let text = actual.to_string();
        let own = hash_text(&text);
        if own != hash {
            if let Some(dir) = std::env::var_os("XPL_GOLDEN_DUMP") {
                let name = own.replace(':', "-");
                let _ = fs::write(PathBuf::from(dir).join(format!("{name}.json")), &text);
            }
            self.wrong.push(format!(
                "{}\n   rust: {own} for {} bytes\n   ts:   {expected}",
                what(),
                text.len()
            ));
        }
    }

    /// How many answers were compared so far.
    pub fn seen(&self) -> usize {
        self.seen
    }
}

/// A committed explainer over its golden index, with what graph.ts answers about it
/// (`tests/golden/<name>.graph.json`) and the texts of the files that are still the ones the index saw.
pub struct GoldenGraphs {
    pub name: String,
    pub explainer: xpl_core::Explainer,
    pub index: IndexModel,
    pub answers: Value,
    pub texts: std::collections::HashMap<String, String>,
}

/// The explainers of the ts, py and go fixtures, and xpl's own when its index and `xpl.graph.json` were
/// built on this machine (git ignores both) and the explainer is still the one they were written from.
///
/// The files are read from this checkout, or from the one `XPL_REPO` names.
pub fn golden_graphs() -> Vec<GoldenGraphs> {
    let dir = golden_dir();
    let checkout = std::env::var_os("XPL_REPO").map_or_else(repo_root, PathBuf::from);
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.graph.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.graph.json"));
        let path = answers["explainer"][0].as_str().expect("a path");
        let text =
            fs::read_to_string(checkout.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        if Some(hash_text(&text).as_str()) != answers["explainer"][1].as_str() {
            assert_eq!(
                name, "xpl",
                "{path} changed after {name}.graph.json was written: update the golden (rust/PORTING.md, \"Tests\")"
            );
            eprintln!("xpl.graph.json is left out: {path} is not the file it was written from");
            continue;
        }
        let index = read_index(&index_text);
        let root = checkout.join(answers["root"][0].as_str().expect("a directory"));
        let texts = index
            .files
            .iter()
            .filter_map(|file| {
                let text =
                    String::from_utf8_lossy(&fs::read(root.join(&file.path)).ok()?).into_owned();
                (hash_text(&text) == file.hash).then(|| (file.path.clone(), text))
            })
            .collect();
        let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
        found.push(GoldenGraphs {
            explainer: xpl_core::Explainer::from_value(value).expect("an explainer is an object"),
            index: IndexModel::new(index),
            answers,
            texts,
            name,
        });
    }
    assert!(
        found.len() >= 3,
        "the graph answers of the fixtures are committed"
    );
    found
}

// Explainer parts as the JSON a file stores, for the tests that pass TypeScript's `over` argument with keys
// the typed builders do not have, and `derive()`, the helper most tests of graph.ts start from.

/// `{ ...base, ...over }`: the keys of `over` put over `base`. `Value::Null` in `over` removes the key
/// (TypeScript's `key: undefined`).
pub fn with_over(base: Value, over: Value) -> Value {
    let mut out = match base {
        Value::Object(map) => map,
        other => panic!("{other} is no object"),
    };
    if let Value::Object(over) = over {
        for (key, value) in over {
            if value.is_null() {
                xpl_core::util::delete_field(&mut out, &key);
            } else {
                xpl_core::util::set_field(&mut out, &key, value);
            }
        }
    }
    Value::Object(out)
}

/// TypeScript's `graphView(id, include, over)` as stored JSON.
pub fn view_json(id: &str, include: &[&str], over: Value) -> Value {
    with_over(stored(&graph_view(id, include)), over)
}

/// TypeScript's `group(id, members, over)` as stored JSON.
pub fn group_json(id: &str, members: &[&str], over: Value) -> Value {
    with_over(stored(&group(id, members)), over)
}

/// TypeScript's `edge(id, from, to, anchors, over)` as stored JSON.
pub fn edge_json(id: &str, from: &str, to: &str, anchors: Vec<Anchor>, over: Value) -> Value {
    with_over(stored(&edge(id, from, to, anchors)), over)
}

/// The `id` of every entry of a JSON list: TypeScript's `ids(xs)`.
pub fn ids_of(list: &Value) -> Vec<&str> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|entry| entry["id"].as_str().expect("an id"))
        .collect()
}

/// The entry of a JSON list with this id: `xs.find((x) => x.id === id)`.
pub fn by_id<'v>(list: &'v Value, id: &str) -> Option<&'v Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .find(|entry| entry["id"] == id)
}

/// `expect(actual).toMatchObject(expected)`: every key of `expected` is in `actual` with a matching value;
/// lists match entry by entry.
#[track_caller]
pub fn assert_match(actual: &Value, expected: &Value) {
    fn matches(actual: &Value, expected: &Value) -> bool {
        match (actual, expected) {
            (Value::Object(actual), Value::Object(expected)) => expected
                .iter()
                .all(|(key, value)| actual.get(key).is_some_and(|own| matches(own, value))),
            (Value::Array(actual), Value::Array(expected)) => {
                actual.len() == expected.len()
                    && actual.iter().zip(expected).all(|(a, e)| matches(a, e))
            }
            _ => actual == expected,
        }
    }
    assert!(
        matches(actual, expected),
        "{actual}\n   does not match\n{expected}"
    );
}

/// What TypeScript's `derive(include, over, ex, world)` returns: the view, the explainer that holds it, and
/// the graph `derive_graph` made of it, as JSON.
pub struct Derived {
    pub view: Value,
    pub explainer: xpl_core::Explainer,
    pub world: World,
    pub graph: Value,
}

impl Derived {
    pub fn model(&self) -> xpl_core::ExplainerModel<'_> {
        xpl_core::ExplainerModel::new(&self.explainer, &self.world.model)
    }

    /// The node, edge, stub or ghost of the graph with this id.
    #[track_caller]
    pub fn get(&self, part: &str, id: &str) -> &Value {
        by_id(&self.graph[part], id).unwrap_or_else(|| panic!("no {id} in {}", self.graph[part]))
    }
}

/// A graph as JSON: what `JSON.stringify` makes of TypeScript's. Panics with what TypeScript throws.
#[track_caller]
pub fn graph_of(
    view: &Value,
    model: &xpl_core::ExplainerModel<'_>,
    opts: &xpl_core::DeriveOptions<'_>,
) -> Value {
    match xpl_core::derive_graph(view, model, opts) {
        Ok(graph) => serde_json::to_value(&graph).expect("a graph is JSON"),
        Err(error) => panic!("deriveGraph: {error}"),
    }
}

/// TypeScript's `derive(include, over, ex, world)`: the view `view:v` in an explainer with the parts `ex`.
#[track_caller]
pub fn derive_in(world: World, include: &[&str], over: Value, ex: Value) -> Derived {
    let view = view_json("view:v", include, over);
    let parts = with_over(serde_json::json!({ "views": [view.clone()] }), ex);
    let explainer = explainer_with(parts);
    let graph = {
        let model = xpl_core::ExplainerModel::new(&explainer, &world.model);
        graph_of(&view, &model, &Default::default())
    };
    Derived {
        view,
        explainer,
        world,
        graph,
    }
}

/// [`derive_in`] the job runner.
#[track_caller]
pub fn derive(include: &[&str], over: Value, ex: Value) -> Derived {
    derive_in(jobrunner(), include, over, ex)
}

// ─── Added with validate.rs ─────────────────────────────────────────────────────────────────────
//
// One block, so that it merges with what other porters add: `tests/golden/validate.cases.json` (every call of
// `validateExplainer` the TypeScript tests of core make, and mutations of some) and `<name>.validate.json`.

/// `value` with the changes of a golden file made (`changed()` in the TypeScript recorder): `["s", path, value]` sets,
/// `["d", path]` deletes (a list item is cut out), `["p", path, items]` appends to a list.
pub fn changed(value: &Value, ops: &Value) -> Value {
    let mut root = value.clone();
    for op in ops.as_array().expect("a list of changes") {
        let kind = op[0].as_str().expect("a kind of change");
        let path = op[1].as_array().expect("a path");
        let Some((last, parents)) = path.split_last() else {
            root = op[2].clone();
            continue;
        };
        let mut at = &mut root;
        for seg in parents {
            at = match seg {
                Value::String(key) => at.get_mut(key.as_str()),
                seg => at.get_mut(seg.as_u64().expect("a position") as usize),
            }
            .unwrap_or_else(|| panic!("{seg} is in the value"));
        }
        match (kind, at, last) {
            ("s", Value::Object(map), Value::String(key)) => {
                map.insert(key.clone(), op[2].clone());
            }
            ("s", Value::Array(list), n) => {
                list[n.as_u64().expect("a position") as usize] = op[2].clone()
            }
            ("d", Value::Object(map), Value::String(key)) => {
                map.shift_remove(key);
            }
            ("d", Value::Array(list), n) => {
                list.remove(n.as_u64().expect("a position") as usize);
            }
            ("p", at, last) => {
                let list = match last {
                    Value::String(key) => at.get_mut(key.as_str()),
                    n => at.get_mut(n.as_u64().expect("a position") as usize),
                };
                list.and_then(Value::as_array_mut)
                    .expect("a list to append to")
                    .extend(op[2].as_array().expect("items").iter().cloned());
            }
            (kind, at, last) => panic!("cannot {kind} {last} in {at}"),
        }
    }
    root
}

/// One call of `validateExplainer` that a TypeScript test made.
pub struct ValidateCall {
    /// The test file and the name of the test (`describe > it`).
    pub file: String,
    pub test: String,
    pub explainer: Value,
    /// A position in [`ValidateCalls::indexes`].
    pub index: usize,
    pub opts: xpl_core::ValidateOptions,
    /// The current texts it read (`None`: there was none), and the texts of other commits (`commit\0file`), when
    /// it could read them.
    pub texts: std::collections::HashMap<String, Option<String>>,
    pub at: Option<std::collections::HashMap<String, Option<String>>>,
    pub issues: Value,
}

impl ValidateCall {
    /// A text cache that reads what the call read; every other file has no text.
    pub fn texts(&self) -> xpl_core::TextCache<'_> {
        let current = move |file: &str| self.texts.get(file).cloned().flatten();
        match &self.at {
            None => xpl_core::TextCache::new(current),
            Some(at) => {
                xpl_core::TextCache::with_text_at(current, move |commit: &str, file: &str| {
                    at.get(&format!("{commit}\0{file}")).cloned().flatten()
                })
            }
        }
    }
}

pub struct ValidateCalls {
    pub indexes: Vec<IndexModel>,
    pub calls: Vec<ValidateCall>,
    /// `[call, changes, strict issues, lenient issues or 0]`.
    pub mutations: Vec<Value>,
}

/// `tests/golden/validate.cases.json`, read.
pub fn validate_calls() -> ValidateCalls {
    let cases = golden_json("validate.cases.json");
    let texts: Vec<&str> = strings(&cases["texts"]);
    let read = |numbers: &Value| -> std::collections::HashMap<String, Option<String>> {
        numbers
            .as_object()
            .expect("files and texts")
            .iter()
            .map(|(file, n)| {
                let text = n.as_u64().map(|n| texts[n as usize].to_string());
                (file.clone(), text)
            })
            .collect()
    };
    let mut calls: Vec<ValidateCall> = Vec::new();
    for call in cases["calls"].as_array().expect("calls") {
        let base = call[2].as_i64().expect("a base");
        let explainer = if base < 0 {
            call[3].clone()
        } else {
            changed(&calls[base as usize].explainer, &call[3])
        };
        let opts = &call[5];
        calls.push(ValidateCall {
            file: call[0].as_str().expect("a file").to_string(),
            test: call[1].as_str().unwrap_or("(outside a test)").to_string(),
            explainer,
            index: call[4].as_u64().expect("an index") as usize,
            opts: xpl_core::ValidateOptions {
                mode: opts["mode"]
                    .as_str()
                    .map(|mode| xpl_core::ValidateMode::parse(mode).expect("a mode")),
                assume_ids: match &opts["assumeIds"] {
                    Value::Null => Vec::new(),
                    ids => strings(ids).into_iter().map(str::to_string).collect(),
                },
            },
            texts: read(&call[6]),
            at: (!call[7].is_null()).then(|| read(&call[7])),
            issues: call[8].clone(),
        });
    }
    ValidateCalls {
        indexes: cases["indexes"]
            .as_array()
            .expect("indexes")
            .iter()
            .map(model_of)
            .collect(),
        calls,
        mutations: cases["mutations"].as_array().expect("mutations").clone(),
    }
}

/// What `validateExplainer` answers as the TypeScript recorder writes it: the issues, or `{ "throws": message }`.
pub fn validate_answer(
    explainer: &Value,
    index: &IndexModel,
    texts: &xpl_core::TextCache<'_>,
    mode: Option<xpl_core::ValidateMode>,
    assume_ids: &[String],
) -> Value {
    let opts = xpl_core::ValidateOptions {
        mode,
        assume_ids: assume_ids.to_vec(),
    };
    match xpl_core::validate_json(explainer, index, texts, &opts) {
        Ok(issues) => serde_json::to_value(issues).expect("issues are JSON"),
        Err(error) => serde_json::json!({ "throws": error.message }),
    }
}

/// A committed explainer over its golden index, with what validate.ts answers about it
/// (`tests/golden/<name>.validate.json`) and the texts of the files that are still the ones the index saw.
pub struct GoldenValidation {
    pub name: String,
    pub explainer: Value,
    pub index: IndexModel,
    pub answers: Value,
    pub texts: std::collections::HashMap<String, String>,
}

impl GoldenValidation {
    /// What a reader of the TypeScript recorder answers for a file: `real`, `none` or `shifted`, as [`GoldenSource::read`].
    pub fn texts<'a>(&'a self, reader: &'a str) -> xpl_core::TextCache<'a> {
        xpl_core::TextCache::new(move |file| {
            let text = self.texts.get(file);
            match reader {
                "real" => text.cloned(),
                "none" => None,
                "shifted" => text.map(|text| format!("// é😀 moved\n{text}")),
                other => panic!("no reader {other}"),
            }
        })
    }
}

/// The explainers of the ts, py and go fixtures, and xpl's own when its index and `xpl.validate.json` were
/// built on this machine (git ignores both) and the explainer and its files are still the ones they were
/// written from. The files are read from this checkout, or from the one `XPL_REPO` names.
pub fn golden_validations() -> Vec<GoldenValidation> {
    let dir = golden_dir();
    let checkout = std::env::var_os("XPL_REPO").map_or_else(repo_root, PathBuf::from);
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.validate.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.validate.json"));
        let path = answers["explainer"][0].as_str().expect("a path");
        let text =
            fs::read_to_string(checkout.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let index = read_index(&index_text);
        let root = checkout.join(answers["root"][0].as_str().expect("a directory"));
        let texts: std::collections::HashMap<String, String> = index
            .files
            .iter()
            .filter_map(|file| {
                let text =
                    String::from_utf8_lossy(&fs::read(root.join(&file.path)).ok()?).into_owned();
                (hash_text(&text) == file.hash).then(|| (file.path.clone(), text))
            })
            .collect();
        let same = Some(hash_text(&text).as_str()) == answers["explainer"][1].as_str()
            && answers["readable"][0].as_u64() == Some(texts.len() as u64);
        if !same {
            assert_eq!(
                name, "xpl",
                "{path} or its files changed after {name}.validate.json was written: update the golden (rust/PORTING.md, \"Tests\")"
            );
            eprintln!("xpl.validate.json is left out: {path} or its files are not the ones it was written from");
            continue;
        }
        found.push(GoldenValidation {
            explainer: serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}")),
            index: IndexModel::new(index),
            answers,
            texts,
            name,
        });
    }
    assert!(
        found.len() >= 3,
        "the validation answers of the fixtures are committed"
    );
    let names: Vec<&str> = found.iter().map(|source| source.name.as_str()).collect();
    eprintln!("compared with TypeScript on {}", names.join(", "));
    found
}

// ─── Added with apply.rs and user_edits.rs ──────────────────────────────────────────────────────
//
// One block, so that it merges with what other porters add: `tests/golden/apply.cases.json` (every call of
// `applyPatch` and `applyUserEdits` that the TypeScript tests of core, cli and the viewer make; `apply.all.json`
// holds them all and is ignored by git, `apply.cases.json` all of core's and a sample of the rest) and
// `<name>.apply.json` (patches on the committed explainers).

/// One call of `applyPatch` or `applyUserEdits` that a TypeScript test made.
pub struct RecordedApply {
    /// The test file and the name of the test (`describe > it`).
    pub file: String,
    pub test: String,
    pub explainer: Value,
    /// The patch (`applyPatch`) or the edits (`applyUserEdits`); `{ "undefined": true }` for `undefined`.
    pub input: Value,
    /// A position in [`RecordedApplies::indexes`].
    pub index: usize,
    /// `applyPatch` only: the actor as given (`null` when there was none).
    pub actor: Value,
    pub texts: std::collections::HashMap<String, Option<String>>,
    pub at: Option<std::collections::HashMap<String, Option<String>>>,
    /// `{ ok, ex, issues, changed }` (`ex`: the changes from `explainer`) or `{ throws }`; for `applyUserEdits`
    /// `{ ex, inverse }` or `{ throws, conflict }`.
    pub result: Value,
}

impl RecordedApply {
    /// A text cache that reads what the call read; every other file has no text.
    pub fn texts(&self) -> xpl_core::TextCache<'_> {
        let current = move |file: &str| self.texts.get(file).cloned().flatten();
        match &self.at {
            None => xpl_core::TextCache::new(current),
            Some(at) => {
                xpl_core::TextCache::with_text_at(current, move |commit: &str, file: &str| {
                    at.get(&format!("{commit}\0{file}")).cloned().flatten()
                })
            }
        }
    }
}

pub struct RecordedApplies {
    pub indexes: Vec<IndexModel>,
    pub calls: Vec<RecordedApply>,
    pub user_edits: Vec<RecordedApply>,
}

/// `tests/golden/<name>` (`apply.cases.json` or `apply.all.json`), read; `None` when the file is not there.
pub fn recorded_applies(name: &str) -> Option<RecordedApplies> {
    if !golden_dir().join(name).exists() {
        return None;
    }
    let cases = golden_json(name);
    let texts: Vec<&str> = strings(&cases["texts"]);
    let read = |numbers: &Value| -> std::collections::HashMap<String, Option<String>> {
        numbers
            .as_object()
            .expect("files and texts")
            .iter()
            .map(|(file, n)| {
                let text = n.as_u64().map(|n| texts[n as usize].to_string());
                (file.clone(), text)
            })
            .collect()
    };
    let list = |section: &str, actor_at: Option<usize>| -> Vec<RecordedApply> {
        let mut out: Vec<RecordedApply> = Vec::new();
        for call in cases[section].as_array().expect("calls") {
            let base = call[2].as_i64().expect("a base");
            let explainer = if base < 0 {
                call[3].clone()
            } else {
                changed(&out[base as usize].explainer, &call[3])
            };
            let rest = if actor_at.is_some() { 7 } else { 6 };
            out.push(RecordedApply {
                file: call[0].as_str().expect("a file").to_string(),
                test: call[1].as_str().unwrap_or("(outside a test)").to_string(),
                explainer,
                input: call[4].clone(),
                index: call[5].as_u64().expect("an index") as usize,
                actor: actor_at.map_or(Value::Null, |at| call[at].clone()),
                texts: read(&call[rest]),
                at: (!call[rest + 1].is_null()).then(|| read(&call[rest + 1])),
                result: call[rest + 2].clone(),
            });
        }
        out
    };
    Some(RecordedApplies {
        indexes: cases["indexes"]
            .as_array()
            .expect("indexes")
            .iter()
            .map(model_of)
            .collect(),
        calls: list("calls", Some(6)),
        user_edits: list("userEdits", None),
    })
}

/// What `applyPatch` answers as the TypeScript recorder writes it: `{ ok, ex, issues, changed }` with the explainer whole
/// (the caller turns the golden file's changes into a whole explainer to compare), or `{ throws }`.
pub fn apply_answer(
    explainer: &Value,
    patch: &Value,
    index: &IndexModel,
    texts: &xpl_core::TextCache<'_>,
    actor: xpl_core::Actor,
) -> Value {
    let explainer =
        xpl_core::Explainer::from_value(explainer.clone()).expect("an explainer is an object");
    let opts = xpl_core::ApplyOptions { actor };
    match xpl_core::apply_patch(&explainer, patch, index, texts, &opts) {
        Ok(result) => serde_json::json!({
            "ok": result.ok,
            "ex": result.explainer.into_value(),
            "issues": result.issues,
            "changed": result.changed,
        }),
        Err(error) => serde_json::json!({ "throws": error.message }),
    }
}

/// Compares an answer of [`apply_answer`] with what a golden file carries for the same call on `given`: the
/// explainer as changes from `given` or as the hash of its text, the issues whole or as a hash.
pub fn same_apply(
    found: &mut Differences,
    what: &dyn Fn() -> String,
    given: &Value,
    actual: &Value,
    expected: &Value,
) {
    if expected.get("throws").is_some() || actual.get("throws").is_some() {
        return found.same_text(what, actual, expected);
    }
    found.same_text(
        || format!("{} (ok)", what()),
        &actual["ok"],
        &expected["ok"],
    );
    found.same_text(
        || format!("{} (changed)", what()),
        &actual["changed"],
        &expected["changed"],
    );
    found.carried(
        || format!("{} (issues)", what()),
        &actual["issues"],
        &expected["issues"],
    );
    if carried_digest(&expected["ex"]).is_some() {
        found.carried(
            || format!("{} (explainer)", what()),
            &actual["ex"],
            &expected["ex"],
        );
    } else {
        let whole = changed(given, &expected["ex"]);
        found.same_text(|| format!("{} (explainer)", what()), &actual["ex"], &whole);
    }
}

/// A committed explainer over its golden index, with what apply.ts answers about patches on it
/// (`tests/golden/<name>.apply.json`) and the texts of the files that are still the ones the index saw.
pub struct GoldenApply {
    pub name: String,
    pub explainer: Value,
    pub index: IndexModel,
    pub answers: Value,
    pub texts: std::collections::HashMap<String, String>,
}

impl GoldenApply {
    /// What a reader of the TypeScript recorder answers for a file: `real` or `shifted`.
    pub fn texts<'a>(&'a self, reader: &'a str) -> xpl_core::TextCache<'a> {
        xpl_core::TextCache::new(move |file| {
            let text = self.texts.get(file);
            match reader {
                "real" => text.cloned(),
                "shifted" => text.map(|text| format!("// é😀 moved\n{text}")),
                other => panic!("no reader {other}"),
            }
        })
    }
}

/// The explainers of the ts, py and go fixtures, and xpl's own when its index and `xpl.apply.json` were built
/// on this machine (git ignores both) and the explainer and its files are still the ones they were written from.
pub fn golden_applies() -> Vec<GoldenApply> {
    let dir = golden_dir();
    let checkout = std::env::var_os("XPL_REPO").map_or_else(repo_root, PathBuf::from);
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.apply.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.apply.json"));
        let path = answers["explainer"][0].as_str().expect("a path");
        let text =
            fs::read_to_string(checkout.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let index = read_index(&index_text);
        let root = checkout.join(answers["root"][0].as_str().expect("a directory"));
        let texts: std::collections::HashMap<String, String> = index
            .files
            .iter()
            .filter_map(|file| {
                let text =
                    String::from_utf8_lossy(&fs::read(root.join(&file.path)).ok()?).into_owned();
                (hash_text(&text) == file.hash).then(|| (file.path.clone(), text))
            })
            .collect();
        let same = Some(hash_text(&text).as_str()) == answers["explainer"][1].as_str()
            && answers["readable"][0].as_u64() == Some(texts.len() as u64);
        if !same {
            assert_eq!(
                name, "xpl",
                "{path} or its files changed after {name}.apply.json was written: update the golden (rust/PORTING.md, \"Tests\")"
            );
            eprintln!("xpl.apply.json is left out: {path} or its files are not the ones it was written from");
            continue;
        }
        found.push(GoldenApply {
            explainer: serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}")),
            index: IndexModel::new(index),
            answers,
            texts,
            name,
        });
    }
    assert!(
        found.len() >= 3,
        "the apply answers of the fixtures are committed"
    );
    let names: Vec<&str> = found.iter().map(|source| source.name.as_str()).collect();
    eprintln!("compared with TypeScript on {}", names.join(", "));
    found
}

// ─── Added with readiness.rs and bundle.rs ──────────────────────────────────────────────────────
//
// One block, so that it merges with what other porters add: `tests/golden/readiness.cases.json` and
// `<name>.readiness.json`.

/// `value` with every `{"$v": n}` replaced by `values[n]`, itself expanded (the TypeScript recorder, `readyShare`).
pub fn unshare(value: &Value, values: &[Value], memo: &mut Vec<Option<Value>>) -> Value {
    match value {
        Value::Object(map) if map.len() == 1 && map.contains_key("$v") => {
            let n = map["$v"].as_u64().expect("a position") as usize;
            if memo.len() < values.len() {
                memo.resize(values.len(), None);
            }
            if let Some(done) = &memo[n] {
                return done.clone();
            }
            let done = unshare(&values[n], values, memo);
            memo[n] = Some(done.clone());
            done
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), unshare(item, values, memo)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| unshare(item, values, memo))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `tests/golden/readiness.cases.json`, with the shared values put back in place.
pub fn readiness_cases() -> Value {
    let cases = golden_json("readiness.cases.json");
    let values = cases["values"].as_array().expect("values").clone();
    let mut memo = Vec::new();
    let mut out = serde_json::Map::new();
    for (key, part) in cases.as_object().expect("an object") {
        if key != "values" {
            out.insert(key.clone(), unshare(part, &values, &mut memo));
        }
    }
    Value::Object(out)
}

/// `ReadinessOptions` as the TypeScript recorder passes them (`{ scope, sourceWarning?, decisionNote?, requireReview? }`).
pub fn readiness_options(options: &Value) -> xpl_core::ReadinessOptions {
    let text = |key: &str| options.get(key).and_then(Value::as_str).map(str::to_string);
    xpl_core::ReadinessOptions {
        scope: xpl_core::ReadinessScope::parse(options["scope"].as_str().expect("a scope"))
            .expect("a known scope"),
        source_warning: text("sourceWarning"),
        decision_note: text("decisionNote"),
        require_review: options.get("requireReview") == Some(&Value::Bool(true)),
    }
}

/// A committed explainer over its golden index, with what readiness.ts and bundle.ts answer about it
/// (`tests/golden/<name>.readiness.json`) and the texts of the files that are still the ones the index saw.
pub struct GoldenReadiness {
    pub name: String,
    pub explainer: xpl_core::Explainer,
    pub index: SymbolIndex,
    pub model: IndexModel,
    pub answers: Value,
    pub texts: std::collections::HashMap<String, String>,
}

impl GoldenReadiness {
    /// What a reader of the TypeScript recorder answers for a file: `real`, `none` or `shifted`.
    pub fn read(&self, reader: &str, file: &str) -> Option<String> {
        let text = self.texts.get(file);
        match reader {
            "real" => text.cloned(),
            "none" => None,
            "shifted" => text.map(|text| format!("// é😀 moved\n{text}")),
            other => panic!("no reader {other}"),
        }
    }
}

/// The explainers of the ts, py and go fixtures, and xpl's own when its index and `xpl.readiness.json` were
/// built on this machine (git ignores both) and the explainer and its files are still the ones they were
/// written from. The files are read from this checkout, or from the one `XPL_REPO` names.
pub fn golden_readiness() -> Vec<GoldenReadiness> {
    let dir = golden_dir();
    let checkout = std::env::var_os("XPL_REPO").map_or_else(repo_root, PathBuf::from);
    let mut found = Vec::new();
    for (name, index_text) in golden_indexes() {
        if !dir.join(format!("{name}.readiness.json")).exists() {
            continue;
        }
        let answers = golden_json(&format!("{name}.readiness.json"));
        let path = answers["explainer"][0].as_str().expect("a path");
        let text =
            fs::read_to_string(checkout.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let index = read_index(&index_text);
        let root = checkout.join(answers["root"][0].as_str().expect("a directory"));
        let texts: std::collections::HashMap<String, String> = index
            .files
            .iter()
            .filter_map(|file| {
                let text =
                    String::from_utf8_lossy(&fs::read(root.join(&file.path)).ok()?).into_owned();
                (hash_text(&text) == file.hash).then(|| (file.path.clone(), text))
            })
            .collect();
        let same = Some(hash_text(&text).as_str()) == answers["explainer"][1].as_str()
            && answers["readable"][0].as_u64() == Some(texts.len() as u64);
        if !same {
            assert_eq!(
                name, "xpl",
                "{path} or its files changed after {name}.readiness.json was written: update the golden (rust/PORTING.md, \"Tests\")"
            );
            eprintln!("xpl.readiness.json is left out: {path} or its files are not the ones it was written from");
            continue;
        }
        found.push(GoldenReadiness {
            explainer: serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}")),
            model: IndexModel::new(index.clone()),
            index,
            answers,
            texts,
            name,
        });
    }
    assert!(
        found.len() >= 3,
        "the readiness answers of the fixtures are committed"
    );
    let names: Vec<&str> = found.iter().map(|source| source.name.as_str()).collect();
    eprintln!("compared with TypeScript on {}", names.join(", "));
    found
}
