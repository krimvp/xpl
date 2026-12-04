//! Port of `packages/indexer/src/scip/resolvers.ts`.
//!
//! The precise providers: one per SCIP indexer, so a failing tool only costs its own languages their precise
//! references (`buildIndex` falls back to the heuristic ones for it, or throws in `precise: "require"` mode).
//!
//! Each provider: run the tool -> decode `index.scip` -> map to references (`mapScip`).
//!
//! Rust: `readConfiguration` cannot fail here (`ConfigurationReader::read_configuration` returns nothing),
//! but the TypeScript one throws on a quoted go.mod or go.work token that `JSON.parse` rejects. The port
//! stops reading there and leaves the message in the view's cache as a `ScipConfigurationError`, for the
//! caller to turn into the failure TypeScript has.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use xpl_core::util::{is_js_whitespace, js_entries};
use xpl_core::{split_lines, AnalysisCapabilities, Error, FileLanguage, Resolution};

use crate::analysis::{relationship_output, PRECISE_SUPPORT};
use crate::files::read_utf8;
use crate::hash::FileHasher;
use crate::languages::types::{ConfigurationReader, RepoView};
use crate::providers::{
    file_of_id, IndexProvider, ProviderInput, ProviderOutput, RelationshipResult,
};

use super::map::{map_scip, MapInput, ScipSource};
use super::node::json_parse_string;
use super::node::path;
use super::run::{
    default_timeout_ms, go_modules, go_tokens, in_skipped_dir, process_env, python_project_name,
    run_command, run_scip_go, run_scip_python, run_scip_typescript, typescript_projects,
    CommandRunner, Env, RunError, ScipRunConfig, ScipRunOutput, SCIP_GO_VERSION,
    SCIP_PYTHON_VERSION, SCIP_TYPESCRIPT_VERSION,
};

#[derive(Clone, Default)]
pub struct ScipOptions {
    /// Per-tool timeout in ms (default 10 minutes, or `XPL_SCIP_TIMEOUT_MS`).
    pub timeout_ms: Option<f64>,
    /// How to run the tools (default: spawn processes).
    pub run: Option<CommandRunner>,
    /// Directory for temp directories (default: the OS temp directory).
    pub temp_root: Option<String>,
    /// Environment of the tools (default: `process.env`).
    pub env: Option<Env>,
}

/// Rust only: the message of the error `readConfiguration` throws in TypeScript, left in `repo.cache()`.
pub struct ScipConfigurationError(pub String);

/// Example files named in the "not indexed" warning.
const UNCOVERED_EXAMPLES: usize = 5;

/// `scip-typescript@0.4.0` from the index metadata, else the pinned default.
fn tool_name(sources: &[ScipSource], fallback: &str) -> String {
    match sources.first().map(|s| &s.index.metadata) {
        Some(meta) if !meta.tool_name.is_empty() && !meta.tool_version.is_empty() => {
            format!("{}@{}", meta.tool_name, meta.tool_version)
        }
        _ => fallback.to_string(),
    }
}

/// Files the tool left out: their references stay heuristic, which is worth telling the user.
fn warn_uncovered(input: &ProviderInput<'_>, tool: &str, files: &[String]) {
    let uncovered: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|f| !in_skipped_dir(f))
        .collect();
    if uncovered.is_empty() {
        return;
    }
    let shown = uncovered[..uncovered.len().min(UNCOVERED_EXAMPLES)].join(", ");
    let more = if uncovered.len() > UNCOVERED_EXAMPLES {
        format!(", and {} more", uncovered.len() - UNCOVERED_EXAMPLES)
    } else {
        String::new()
    };
    (input.warn)(&format!(
        "{tool} did not describe {} file(s) (excluded by build constraints or by the tool's own configuration, or unreadable?); their references stay heuristic: {shown}{more}",
        uncovered.len()
    ));
}

fn finish(
    input: &ProviderInput<'_>,
    run: &ScipRunOutput,
    fallback_tool: &str,
) -> RelationshipResult {
    for warning in &run.warnings {
        (input.warn)(warning);
    }
    let result = map_scip(MapInput {
        root: input.root,
        languages: input.languages,
        files: input.files,
        lookup: input.lookup,
        read_text: input.read_text,
        classify: input.classify,
        warn: input.warn,
        sources: &run.sources,
    });
    let tool = tool_name(&run.sources, fallback_tool);
    warn_uncovered(input, &tool, &result.uncovered);
    let out_of_range = result.stats.out_of_range;
    let malformed = result.stats.malformed;
    let classify_errors = result.stats.classify_errors;
    if classify_errors > 0 {
        let languages: Vec<&str> = input.languages.iter().map(|l| l.as_str()).collect();
        (input.warn)(&format!(
            "{tool}: the {} language pack failed on {classify_errors} occurrence(s); they use fallback kinds",
            languages.join("/")
        ));
    }
    if out_of_range + malformed > 0 && result.misplaced.is_empty() {
        (input.warn)(&format!(
            "{tool}: {} occurrence(s) do not fit the files they describe and were ignored (did the files change while indexing?)",
            out_of_range + malformed
        ));
    }
    // A file whose positions point outside it (`//line` directives of generated Go code: the tool reports the
    // source the code was generated from) is not described: it keeps its heuristic references.
    let misplaced: IndexSet<&str> = result.misplaced.iter().map(String::as_str).collect();
    if !misplaced.is_empty() {
        let shown: Vec<&str> = misplaced.iter().take(5).copied().collect();
        (input.warn)(&format!(
            "{tool}: {} file(s) have positions outside their text (changed while indexing, or `//line` directives of generated code); they keep heuristic references: {}{}",
            misplaced.len(),
            shown.join(", "),
            if misplaced.len() > 5 { ", ..." } else { "" }
        ));
    }
    RelationshipResult {
        resolution: Resolution::Precise,
        refs: if misplaced.is_empty() {
            result.refs.clone()
        } else {
            result
                .refs
                .iter()
                .filter(|r| !misplaced.contains(file_of_id(&r.from)))
                .cloned()
                .collect()
        },
        coverage: None,
        tool,
        described_files: Some(
            result
                .described
                .iter()
                .filter(|f| !misplaced.contains(f.as_str()))
                .cloned()
                .collect(),
        ),
        blind: Some(result.blind.clone()),
    }
}

/// Tools read disk, so check the supplied snapshot before and after the run, including config files.
fn checked_run(
    input: &ProviderInput<'_>,
    run: impl FnOnce() -> Result<ScipRunOutput, RunError>,
) -> Result<ScipRunOutput, Error> {
    let check = || -> Result<(), Error> {
        for file in input.files {
            let mut parts: Vec<&str> = vec![input.root];
            parts.extend(file.path.split('/'));
            let changed = || Error::new(format!("source changed while indexing: {}", file.path));
            let Ok(bytes) = fs::read(path::join(&parts)) else {
                return Err(changed());
            };
            let text = read_utf8(&bytes);
            if FileHasher::new(&split_lines(&text)).hash_file() != file.hash {
                return Err(changed());
            }
        }
        Ok(())
    };
    check()?;
    let result = run()?;
    check()?;
    Ok(result)
}

fn run_config(options: &ScipOptions, input: &ProviderInput<'_>) -> ScipRunConfig {
    ScipRunConfig {
        signal: input.signal.cloned(),
        timeout_ms: options.timeout_ms.unwrap_or_else(|| match &options.env {
            Some(env) => default_timeout_ms(env),
            None => default_timeout_ms(&process_env()),
        }),
        run: options.run.clone().unwrap_or_else(|| Arc::new(run_command)),
        temp_root: options.temp_root.clone(),
        env: options.env.clone(),
    }
}

/// `relative(repo.root, target).split("\\").join("/")`.
fn from_root(repo: &dyn RepoView, target: &str) -> String {
    path::relative(repo.root(), target).replace('\\', "/")
}

// ─── `new WeakSet<RepoView>()` ────────────────────────────────────────────────────────────────────

/// The provider instances that have read a view's configuration. TypeScript keeps one `WeakSet<RepoView>` in
/// each provider; here each view keeps the numbers of the providers.
#[derive(Default)]
struct Configured(RefCell<HashSet<usize>>);

static NEXT_INSTANCE: AtomicUsize = AtomicUsize::new(0);

fn new_instance() -> usize {
    NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed)
}

/// `if (configured.has(repo)) return true; configured.add(repo); return false`.
fn already_configured(repo: &dyn RepoView, instance: usize) -> bool {
    let configured = repo.cache().get_or_init(Configured::default);
    let fresh = configured.0.borrow_mut().insert(instance);
    !fresh
}

// ─── Stand-ins for `languages/ts-modules.ts` ──────────────────────────────────────────────────────
//
// `resolvers.ts` imports `parseJsonc` and `readProjectConfiguration` from `../languages/ts-modules.js`, which
// another port owns. Until `crate::languages::ts_modules` has them, these two are the same functions, ported
// here. Replace them with the real ones when the two branches meet.

/// Parse JSON with comments and trailing commas (tsconfig style). `None` if it is not valid.
fn parse_jsonc(text: &str) -> Option<Value> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out: Vec<u8> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let c = bytes[i];
        if c == b'"' {
            let mut j = i + 1;
            while j < n && bytes[j] != b'"' {
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            out.extend_from_slice(&bytes[i..(j + 1).min(n)]);
            i = j + 1;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = match text.get(i + 2..).and_then(|rest| rest.find("*/")) {
                Some(end) => i + 2 + end + 2,
                None => n,
            };
        } else {
            out.push(c);
            i += 1;
        }
    }
    // A backslash before a character of several bytes can cut it; JavaScript cuts a surrogate pair there.
    let out = String::from_utf8_lossy(&out);
    // .replace(/,(\s*[}\]])/g, "$1")
    let mut cleaned = String::with_capacity(out.len());
    let mut rest: &str = &out;
    while let Some(comma) = rest.find(',') {
        cleaned.push_str(&rest[..comma]);
        let after = &rest[comma + 1..];
        let closing = after.trim_start_matches(is_js_whitespace);
        if !(closing.starts_with('}') || closing.starts_with(']')) {
            cleaned.push(',');
            rest = after;
            continue;
        }
        let end = after.len() - closing.len() + 1;
        cleaned.push_str(&after[..end]);
        rest = &after[end..];
    }
    cleaned.push_str(rest);
    // .replace(/^\uFEFF/, "")
    let cleaned = cleaned.strip_prefix('\u{FEFF}').unwrap_or(&cleaned);
    serde_json::from_str(cleaned).ok()
}

/// One step of `readProjectConfiguration` that is left to do for a configuration file.
enum ConfigurationStep {
    /// An `extends` entry: the exact path, then with `.json`.
    Extends(String),
    /// A `references` entry.
    Reference(String),
}

/// scip-typescript@0.4.0 src/main.ts delegates these local probes to TypeScript's config loader.
///
/// Rust: the recursion of the TypeScript is a stack here, in the same order.
fn read_project_configuration(
    repo: &dyn RepoView,
    path: &str,
    seen: &mut IndexSet<String>,
) -> bool {
    // What the function does before it recurses: `None` when the file is missing, else what is left to do.
    let enter = |path: &str, seen: &mut IndexSet<String>| -> Option<Vec<ConfigurationStep>> {
        if seen.contains(path) {
            return Some(Vec::new());
        }
        let text = repo.read_text(path)?;
        seen.insert(path.to_string());
        let Some(Value::Object(config)) = parse_jsonc(&text) else {
            return Some(Vec::new());
        };
        let target_of = |entry: &str| -> String {
            if path::is_absolute(entry) {
                path::relative(repo.root(), entry)
            } else {
                path::normalize(&path::join(&[&path::dirname(path), entry]))
            }
        };
        let mut steps: Vec<ConfigurationStep> = Vec::new();
        // TypeScript 5.9.3 lib/typescript.js getExtendsConfigPath: exact local path, then .json;
        // a local extends is never a directory's tsconfig. Package extends are external dependencies.
        let extended: Vec<&Value> = match config.get("extends") {
            Some(Value::Array(entries)) => entries.iter().collect(),
            Some(entry) => vec![entry],
            None => Vec::new(),
        };
        for entry in extended {
            let Value::String(entry) = entry else {
                continue;
            };
            if !(entry.starts_with("./") || entry.starts_with("../") || path::is_absolute(entry)) {
                continue;
            }
            steps.push(ConfigurationStep::Extends(target_of(entry)));
        }
        // src/main.ts indexSingleProject: reference directories select tsconfig.json;
        // a reference naming a JSON file selects that file, without probing a sibling <dir>.json.
        if let Some(Value::Array(references)) = config.get("references") {
            for reference in references {
                let Some(Value::String(reference)) =
                    reference.as_object().and_then(|r| r.get("path"))
                else {
                    continue;
                };
                let target = target_of(reference);
                steps.push(ConfigurationStep::Reference(if target.ends_with(".json") {
                    target
                } else {
                    format!("{target}/tsconfig.json")
                }));
            }
        }
        steps.reverse();
        Some(steps)
    };
    let Some(first) = enter(path, seen) else {
        return false;
    };
    let mut stack: Vec<Vec<ConfigurationStep>> = vec![first];
    while let Some(steps) = stack.last_mut() {
        let Some(step) = steps.pop() else {
            stack.pop();
            continue;
        };
        match step {
            ConfigurationStep::Extends(target) => match enter(&target, seen) {
                Some(steps) => stack.push(steps),
                None if !target.ends_with(".json") => {
                    if let Some(steps) = enter(&format!("{target}.json"), seen) {
                        stack.push(steps);
                    }
                }
                None => {}
            },
            ConfigurationStep::Reference(target) => {
                if let Some(steps) = enter(&target, seen) {
                    stack.push(steps);
                }
            }
        }
    }
    true
}

// ─── The providers ────────────────────────────────────────────────────────────────────────────────

const TYPESCRIPT_LANGUAGES: [FileLanguage; 3] = [
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
];

struct ScipTypescriptProvider {
    options: ScipOptions,
    instance: usize,
}

/// scip-typescript for TypeScript, TSX and JavaScript.
pub fn scip_typescript_provider(options: ScipOptions) -> Arc<dyn IndexProvider> {
    Arc::new(ScipTypescriptProvider {
        options,
        instance: new_instance(),
    })
}

impl ConfigurationReader for ScipTypescriptProvider {
    fn read_configuration(&self, file: &str, repo: &dyn RepoView) {
        // scip-typescript@0.4.0 src/main.ts indexSingleProject/loadConfigFile:
        // xpl passes indexed tsconfig directories before jsconfig files (typescriptProjects).
        // A directory selects tsconfig.json; a file selects itself. Local extends probes exact then
        // .json; references select <directory>/tsconfig.json or the named JSON file (ts-modules.ts).
        // The tool's synthetic leftover config is generated, not a mutable repository input.
        if !already_configured(repo, self.instance) {
            let mut seen: IndexSet<String> = IndexSet::new();
            for project in typescript_projects(repo.files().iter().map(String::as_str)) {
                let config = if repo.files().contains(&project) {
                    project
                } else {
                    path::join(&[&project, "tsconfig.json"])
                };
                read_project_configuration(repo, &config, &mut seen);
            }
        }
        // src/Packages.ts symbol: nearest package.json wins, even if invalid or anonymous.
        // A synthetic project outside the source tree can search past repo.root, so record ancestors.
        let mut dir = path::dirname(&path::resolve(&[repo.root(), file]));
        loop {
            let package = from_root(repo, &path::join(&[&dir, "package.json"]));
            if repo.read_text(&package).is_some() || path::dirname(&dir) == dir {
                break;
            }
            dir = path::dirname(&dir);
        }
    }
}

impl IndexProvider for ScipTypescriptProvider {
    fn id(&self) -> &str {
        "scip-typescript"
    }

    fn languages(&self) -> &[FileLanguage] {
        &TYPESCRIPT_LANGUAGES
    }

    fn capabilities(&self) -> AnalysisCapabilities {
        PRECISE_SUPPORT.clone()
    }

    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        let tool = format!("scip-typescript@{SCIP_TYPESCRIPT_VERSION}");
        let run = checked_run(input, || {
            run_scip_typescript(input.root, input.files, &run_config(&self.options, input))
        })?;
        relationship_output(
            input,
            self.id(),
            &self.capabilities(),
            &finish(input, &run, &tool),
            Vec::new(),
        )
    }
}

struct ScipPythonProvider {
    options: ScipOptions,
}

/// scip-python for Python.
pub fn scip_python_provider(options: ScipOptions) -> Arc<dyn IndexProvider> {
    Arc::new(ScipPythonProvider { options })
}

impl ConfigurationReader for ScipPythonProvider {
    fn read_configuration(&self, _file: &str, repo: &dyn RepoView) {
        // scip-python@0.6.6, scip-python/src/config.ts (dist/scip-python.js.map):
        // _findConfigFileHereOrUp checks scip-pyrightconfig.json before pyrightconfig.json in each
        // directory, from cwd through ancestors. Only if neither exists anywhere does it search
        // pyproject.toml, whose [tool.scip] precedes [tool.pyright]. This version does not load extends.
        // xpl's --project-name separately reads root pyproject [project], then setup.cfg [metadata].
        python_project_name(repo.root(), &|path: &str| {
            repo.read_text(path).map(|text| text.to_string())
        });
        let groups: [&[&str]; 2] = [
            &["scip-pyrightconfig.json", "pyrightconfig.json"],
            &["pyproject.toml"],
        ];
        for names in groups {
            let mut dir = repo.root().to_string();
            loop {
                for name in names {
                    let config = from_root(repo, &path::join(&[&dir, name]));
                    if repo.read_text(&config).is_some() {
                        return;
                    }
                }
                if path::dirname(&dir) == dir {
                    break;
                }
                dir = path::dirname(&dir);
            }
        }
    }
}

const PYTHON_LANGUAGES: [FileLanguage; 1] = [FileLanguage::Python];

impl IndexProvider for ScipPythonProvider {
    fn id(&self) -> &str {
        "scip-python"
    }

    fn languages(&self) -> &[FileLanguage] {
        &PYTHON_LANGUAGES
    }

    fn capabilities(&self) -> AnalysisCapabilities {
        PRECISE_SUPPORT.clone()
    }

    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        let tool = format!("scip-python@{SCIP_PYTHON_VERSION}");
        let run = checked_run(input, || {
            run_scip_python(
                input.root,
                input.files,
                input.read_text,
                &run_config(&self.options, input),
            )
        })?;
        relationship_output(
            input,
            self.id(),
            &self.capabilities(),
            &finish(input, &run, &tool),
            Vec::new(),
        )
    }
}

struct ScipGoProvider {
    options: ScipOptions,
    instance: usize,
}

/// scip-go for Go (one run per go.mod).
pub fn scip_go_provider(options: ScipOptions) -> Arc<dyn IndexProvider> {
    Arc::new(ScipGoProvider {
        options,
        instance: new_instance(),
    })
}

/// `token.startsWith('"') ? JSON.parse(token) : token.replace(/^`|`$/g, "")`
fn unquote(token: &str) -> Result<String, Error> {
    if token.starts_with('"') {
        return json_parse_string(token);
    }
    let token = token.strip_prefix('`').unwrap_or(token);
    Ok(token.strip_suffix('`').unwrap_or(token).to_string())
}

/// `/^\.{1,2}(?:\/|$)/.test(path)`
fn is_dot_relative(path: &str) -> bool {
    path == "." || path == ".." || path.starts_with("./") || path.starts_with("../")
}

/// The loop of `localModules` over the tokens of one go.mod or go.work, stopped at each `read(token)`.
struct LocalModules {
    tokens: Vec<String>,
    dir: String,
    workspace: bool,
    i: usize,
    /// Inside the paths of a `use ( ... )` block.
    block: bool,
}

impl LocalModules {
    fn new(text: &str, dir: &str, workspace: bool) -> LocalModules {
        LocalModules {
            tokens: go_tokens(text)
                .into_iter()
                .map(|(_, token)| token.to_string())
                .collect(),
            dir: dir.to_string(),
            workspace,
            i: 0,
            block: false,
        }
    }

    /// The next path the loop reads a module at, `None` at its end.
    fn next_read(&mut self) -> Result<Option<String>, Error> {
        loop {
            if self.block {
                if self.i < self.tokens.len() && self.tokens[self.i] != ")" {
                    self.i += 1;
                    return unquote(&self.tokens[self.i - 1]).map(Some);
                }
                self.block = false;
                self.i += 1;
                continue;
            }
            let i = self.i;
            if i >= self.tokens.len() {
                return Ok(None);
            }
            if self.workspace && self.tokens[i] == "use" {
                if self.tokens.get(i + 1).is_some_and(|t| t == "(") {
                    self.i = i + 2;
                    self.block = true;
                } else if i + 1 < self.tokens.len() {
                    self.i = i + 2;
                    return unquote(&self.tokens[i + 1]).map(Some);
                } else {
                    self.i = i + 1;
                }
            } else if self.tokens[i] == "=>" && i + 1 < self.tokens.len() {
                self.i = i + 2;
                let target = unquote(&self.tokens[i + 1])?;
                if path::is_absolute(&target) || is_dot_relative(&target) {
                    return Ok(Some(target));
                }
            } else {
                self.i = i + 1;
            }
        }
    }
}

/// `(env.GOFLAGS ?? "").match(/"[^"]*"|'[^']*'|[^ \t\r\n]+/g) ?? []`
fn go_flags(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let mut flags = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if space(bytes[i]) {
            i += 1;
            continue;
        }
        let quoted = match bytes[i] {
            quote @ (b'"' | b'\'') => bytes[i + 1..]
                .iter()
                .position(|b| *b == quote)
                .map(|close| i + 1 + close + 1),
            _ => None,
        };
        let end = quoted.unwrap_or_else(|| {
            bytes[i..]
                .iter()
                .position(|b| space(*b))
                .map_or(bytes.len(), |at| i + at)
        });
        flags.push(&text[i..end]);
        i = end;
    }
    flags
}

/// `/^--?(modfile|overlay)=(.*)$/.exec(flag.replace(/^['"]|['"]$/g, ""))`: the name and the value.
fn file_flag(flag: &str) -> Option<(&str, &str)> {
    let quote = |c: char| c == '\'' || c == '"';
    let flag = flag.strip_prefix(quote).unwrap_or(flag);
    let flag = flag.strip_suffix(quote).unwrap_or(flag);
    let rest = flag.strip_prefix('-')?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let (name, value) = ["modfile", "overlay"].iter().find_map(|name| {
        let value = rest.strip_prefix(name)?.strip_prefix('=')?;
        Some((*name, value))
    })?;
    // `.` does not match a line terminator
    if value.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some((name, value))
}

/// `Object.values(value)` for the values that are strings.
fn string_values(value: &Value) -> Vec<String> {
    match value {
        Value::Object(map) => js_entries(map)
            .into_iter()
            .filter_map(|(_, v)| v.as_str().map(str::to_string))
            .collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        // the characters of a string, one UTF-16 code unit each
        Value::String(text) => text
            .encode_utf16()
            .map(|unit| String::from_utf16_lossy(&[unit]))
            .collect(),
        _ => Vec::new(),
    }
}

impl ScipGoProvider {
    fn read_go_configuration(&self, repo: &dyn RepoView) -> Result<(), Error> {
        let process_env: Env = match &self.options.env {
            Some(env) => env.clone(),
            None => process_env(),
        };
        // `processEnv.X` when it is not empty
        let set = |name: &str| process_env.get(name).filter(|value| !value.is_empty());
        let mut defaults: IndexMap<String, String> = IndexMap::new();
        // cmd/go/internal/cfg/cfg.go EnvFile/readEnvFile: process > user go/env > GOROOT/go.env.
        // Default GOROOT/tool installations are external dependencies; an explicit GOROOT is observable.
        let read_env = |defaults: &mut IndexMap<String, String>, file: &str| {
            let text = repo.read_text(&from_root(repo, &path::resolve(&[repo.root(), file])));
            for line in text.as_deref().unwrap_or("").split('\n') {
                // /^([A-Z][^=]*)=(.*)$/
                let Some((name, value)) = line.split_once('=') else {
                    continue;
                };
                if !name.starts_with(|c: char| c.is_ascii_uppercase())
                    || value.contains(['\r', '\u{2028}', '\u{2029}'])
                {
                    continue;
                }
                defaults.insert(name.to_string(), value.to_string());
            }
        };
        let config_dir: Option<String> = if cfg!(windows) {
            set("APPDATA").cloned()
        } else if cfg!(target_os = "macos") {
            set("HOME").map(|home| path::join(&[home, "Library/Application Support"]))
        } else {
            set("XDG_CONFIG_HOME")
                .cloned()
                .or_else(|| set("HOME").map(|home| path::join(&[home, ".config"])))
        };
        let env_file: Option<String> = set("GOENV").cloned().or_else(|| {
            config_dir
                .filter(|dir| !dir.is_empty())
                .map(|dir| path::join(&[&dir, "go/env"]))
        });
        if let Some(env_file) = env_file.filter(|file| !file.is_empty() && file != "off") {
            read_env(&mut defaults, &env_file);
        }
        let goroot: Option<String> = set("GOROOT")
            .cloned()
            .or_else(|| defaults.get("GOROOT").filter(|v| !v.is_empty()).cloned());
        if let Some(goroot) = goroot {
            let user = defaults.clone();
            read_env(&mut defaults, &path::join(&[&goroot, "go.env"]));
            defaults.extend(user);
        }
        let mut env = defaults;
        for (name, value) in &process_env {
            if !value.is_empty() {
                env.insert(name.clone(), value.clone());
            }
        }
        let modules = go_modules(repo.files().iter().map(String::as_str));
        let mut seen: IndexSet<String> = IndexSet::new();
        // `readModule(dir)` up to where it calls `localModules`
        let enter_module = |seen: &mut IndexSet<String>, dir: &str| -> Option<LocalModules> {
            if seen.contains(dir) {
                return None;
            }
            seen.insert(dir.to_string());
            let text = repo.read_text(&path::join(&[dir, "go.mod"]));
            repo.read_text(&path::join(&[dir, "go.sum"]));
            text.map(|text| LocalModules::new(&text, dir, false))
        };
        // `localModules` and the `readModule` calls under it. Rust: their recursion is a stack here.
        let walk = |seen: &mut IndexSet<String>,
                    first: Option<LocalModules>|
         -> Result<(), Error> {
            let mut stack: Vec<LocalModules> = first.into_iter().collect();
            while let Some(current) = stack.last_mut() {
                let Some(target) = current.next_read()? else {
                    stack.pop();
                    continue;
                };
                let dir = from_root(repo, &path::resolve(&[repo.root(), &current.dir, &target]));
                if let Some(module) = enter_module(seen, &dir) {
                    stack.push(module);
                }
            }
            Ok(())
        };
        // cmd/go/internal/base/goflags.go uses quoted.Split: only whole fields are quoted, no escapes.
        let goflags = env.get("GOFLAGS").cloned().unwrap_or_default();
        let flags = go_flags(&goflags);
        let gowork = env.get("GOWORK").map(String::as_str);
        for dir in &modules {
            repo.read_text(&path::join(&[dir, "go.mod"]));
            let mut work: Option<String> = None;
            match gowork {
                Some(gowork) if !gowork.is_empty() && gowork != "off" && gowork != "auto" => {
                    work = Some(from_root(repo, &path::resolve(&[repo.root(), gowork])));
                }
                Some("off") => {}
                _ => {
                    let mut parent = dir.clone();
                    loop {
                        let candidate = path::join(&[&parent, "go.work"]);
                        if repo.read_text(&candidate).is_some() {
                            work = Some(candidate);
                            break;
                        }
                        if parent.is_empty() {
                            break;
                        }
                        parent = match path::dirname(&parent) {
                            up if up == "." => String::new(),
                            up => up,
                        };
                    }
                }
            }
            if let Some(work) = &work {
                let text = repo.read_text(work);
                repo.read_text(&format!("{work}.sum"));
                repo.read_text(&path::join(&[&path::dirname(work), "vendor/modules.txt"]));
                if let Some(text) = text {
                    let first = LocalModules::new(&text, &path::dirname(work), true);
                    walk(&mut seen, Some(first))?;
                }
            } else {
                let first = enter_module(&mut seen, dir);
                walk(&mut seen, first)?;
                repo.read_text(&path::join(&[dir, "vendor/modules.txt"]));
            }
            for flag in &flags {
                let Some((name, value)) = file_flag(flag) else {
                    continue;
                };
                let file = from_root(repo, &path::resolve(&[repo.root(), dir, value]));
                let text = repo.read_text(&file);
                if name == "modfile" {
                    // path.replace(/\.mod$/, ".sum")
                    repo.read_text(&match file.strip_suffix(".mod") {
                        Some(stem) => format!("{stem}.sum"),
                        None => file.clone(),
                    });
                    if let Some(text) = text {
                        let first = LocalModules::new(&text, &path::dirname(&file), false);
                        walk(&mut seen, Some(first))?;
                    }
                } else if let Some(text) = text {
                    let overlay = parse_jsonc(&text);
                    let replace = match &overlay {
                        Some(Value::Object(overlay)) => overlay.get("Replace"),
                        _ => None,
                    };
                    for backing in replace.map(string_values).unwrap_or_default() {
                        if !backing.is_empty() {
                            repo.read_text(&from_root(
                                repo,
                                &path::resolve(&[repo.root(), dir, &backing]),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl ConfigurationReader for ScipGoProvider {
    fn read_configuration(&self, _file: &str, repo: &dyn RepoView) {
        // scip-go@v0.2.7 internal/modules/modules.go ModuleName reads module go.mod first.
        // internal/loader/loader.go LoadPackages delegates to x/tools@v0.45.0 go/packages/golist.go
        // and cmd/go/internal/modload/init.go (checked against Go 1.25.0): GOWORK=off disables work;
        // explicit GOWORK wins, else nearest go.work wins. Workspace sums and vendor/modules.txt
        // belong beside that workfile; without work, sums/vendor belong beside the module.
        // Workspace use members and local replace modules also supply go.mod/go.sum. GOFLAGS
        // -modfile selects an alternate .mod/.sum; -overlay reads its JSON and backing files.
        // xpl runs in a private root copy, so implicit workspace lookup stops at the copied root.
        if already_configured(repo, self.instance) {
            return;
        }
        if let Err(error) = self.read_go_configuration(repo) {
            repo.cache().set(ScipConfigurationError(error.message));
        }
    }
}

const GO_LANGUAGES: [FileLanguage; 1] = [FileLanguage::Go];

impl IndexProvider for ScipGoProvider {
    fn id(&self) -> &str {
        "scip-go"
    }

    fn languages(&self) -> &[FileLanguage] {
        &GO_LANGUAGES
    }

    fn capabilities(&self) -> AnalysisCapabilities {
        PRECISE_SUPPORT.clone()
    }

    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        // SCIP_GO_VERSION.replace(/^v/, "")
        let tool = format!(
            "scip-go@{}",
            SCIP_GO_VERSION.strip_prefix('v').unwrap_or(SCIP_GO_VERSION)
        );
        let run = checked_run(input, || {
            run_scip_go(input.root, input.files, &run_config(&self.options, input))
        })?;
        relationship_output(
            input,
            self.id(),
            &self.capabilities(),
            &finish(input, &run, &tool),
            Vec::new(),
        )
    }
}

/// The three providers, configured with `options`.
pub fn create_scip_providers(options: &ScipOptions) -> Vec<Arc<dyn IndexProvider>> {
    vec![
        scip_typescript_provider(options.clone()),
        scip_python_provider(options.clone()),
        scip_go_provider(options.clone()),
    ]
}
