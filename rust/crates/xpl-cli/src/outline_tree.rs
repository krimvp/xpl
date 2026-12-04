//! Port of `packages/cli/src/outline-tree.ts`.
//!
//! The tree behind `xpl outline` (and the directory listing of `xpl show`): repo, directories, files
//! and symbols, each with its kind, line range and fan-in / fan-out.
//!
//! Fan-in / fan-out of a node = number of index references into / out of its subtree, not counting the
//! ones that stay inside it. A directory's subtree is its files, a file's is its module scope plus all
//! its symbols, a symbol's is itself and its descendants.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    base_name, dir_of, is_code_language, parse_id, sym_id, IndexModel, IndexedSymbol, ParsedId,
    Range, ReferenceKind, SymbolIndex, SymbolKind,
};

use crate::format::{kind_word, range_text};

/// `OutlineNode.type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineType {
    Repo,
    Dir,
    File,
    Symbol,
}

impl OutlineType {
    pub fn as_str(self) -> &'static str {
        match self {
            OutlineType::Repo => "repo",
            OutlineType::Dir => "dir",
            OutlineType::File => "file",
            OutlineType::Symbol => "symbol",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub id: String,
    pub node_type: OutlineType,
    pub label: String,
    /// `repo`, `dir`, the file's language, or the symbol's kind.
    pub kind: String,
    /// The kind in the language's own word (`kind_word`), for the text output.
    pub word: Option<&'static str>,
    pub range: Option<Range>,
    /// Files below (repo and dir).
    pub files: Option<usize>,
    /// Symbols in the index (repo only).
    pub symbols: Option<usize>,
    pub fan_in: i64,
    pub fan_out: i64,
    /// A symbol that calls itself (recursion; not counted in `fan_in` / `fan_out`, which cross its boundary).
    pub recursive: bool,
    /// Children below the depth limit that are not shown.
    pub more: usize,
    /// Config keys of this file that are not shown (see `--keys`).
    pub hidden_keys: usize,
    pub children: Vec<OutlineNode>,
}

#[derive(Debug, Default)]
pub struct Fans {
    pub fan_in: HashMap<String, i64>,
    pub fan_out: HashMap<String, i64>,
    /// Element ids of the symbols that call themselves.
    pub recursive: HashSet<String>,
}

/// TypeScript's `WeakMap<IndexModel, Fans>`: an entry lives as long as its index does.
static FAN_CACHE: Mutex<Vec<(Weak<SymbolIndex>, Arc<Fans>)>> = Mutex::new(Vec::new());

/// Element ids from a reference endpoint up to the root: symbol, parents, file, directories.
fn chain_of(model: &IndexModel, endpoint: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let file: Option<&str> = match model.symbol(endpoint) {
        Some(symbol) => {
            let file = symbol.file.as_str();
            let mut cur: Option<&IndexedSymbol> = Some(symbol);
            let mut hops = 0;
            while let Some(sym) = cur.filter(|sym| sym.file == file && hops < 64) {
                out.push(sym_id(&sym.file, &sym.path));
                cur = model.parent_symbol(&sym.id);
                hops += 1;
            }
            Some(file)
        }
        None => model.file_of_symbol_id(endpoint),
    };
    let Some(file) = file else {
        return Vec::new();
    };
    out.push(format!("file:{file}"));
    let mut dir = dir_of(file);
    while !dir.is_empty() {
        out.push(format!("dir:{dir}"));
        dir = dir_of(dir);
    }
    out
}

/// Fan-in and fan-out of every dir, file and symbol (memoised per index).
pub fn compute_fans(model: &IndexModel) -> Arc<Fans> {
    let key = Arc::downgrade(model.index_arc());
    {
        let mut cache = FAN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|(index, _)| index.strong_count() > 0);
        if let Some((_, fans)) = cache.iter().find(|(index, _)| index.ptr_eq(&key)) {
            return Arc::clone(fans);
        }
    }
    let mut fans = Fans::default();
    let mut chains: HashMap<&str, Vec<String>> = HashMap::new();
    for reference in model.refs() {
        for endpoint in [reference.from.as_str(), reference.to.as_str()] {
            if !chains.contains_key(endpoint) {
                chains.insert(endpoint, chain_of(model, endpoint));
            }
        }
        let from = &chains[reference.from.as_str()];
        let to = &chains[reference.to.as_str()];
        if from.is_empty() || to.is_empty() {
            continue;
        }
        if reference.kind == ReferenceKind::Call
            && reference.from == reference.to
            && model.symbol(&reference.from).is_some()
        {
            fans.recursive.insert(from[0].clone());
        }
        let from_set: HashSet<&str> = from.iter().map(String::as_str).collect();
        let to_set: HashSet<&str> = to.iter().map(String::as_str).collect();
        for id in from {
            if !to_set.contains(id.as_str()) {
                *fans.fan_out.entry(id.clone()).or_insert(0) += 1;
            }
        }
        for id in to {
            if !from_set.contains(id.as_str()) {
                *fans.fan_in.entry(id.clone()).or_insert(0) += 1;
            }
        }
    }
    let fans = Arc::new(fans);
    let mut cache = FAN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.push((key, Arc::clone(&fans)));
    fans
}

/// `OutlineOptions.fileLines`.
pub type FileLines<'a> = dyn Fn(&str) -> Option<i64> + 'a;

pub struct OutlineOptions<'a> {
    /// Levels below the root to show (0: only the root).
    pub depth: i64,
    /// Show config-key symbols.
    pub keys: bool,
    pub repo_name: &'a str,
    /// Only symbols of these kinds (`method`, `class`, ...). What contains a match (its directories, its file, its
    /// parent symbols) is listed too, so the matches keep their place; everything else is left out.
    pub kinds: Option<&'a [String]>,
    /// The lines of a file as an editor numbers them, when the text is at hand. The index counts the empty "line"
    /// after a final newline (`IndexedFile.lines`, the region whole-file anchors hash); `wc -l` and editors do not.
    pub file_lines: Option<&'a FileLines<'a>>,
}

/// The symbol kinds a `--kind` filter takes (`IndexedSymbol.kind`).
pub const SYMBOL_KINDS: [&str; 9] = [
    "class",
    "interface",
    "function",
    "method",
    "type",
    "variable",
    "enum",
    "key",
    "other",
];

/// What contains a symbol of the wanted kinds: ids of the symbols that match or hold a match, and their files and dirs.
struct KindFilter<'m> {
    symbols: HashSet<String>,
    files: HashSet<&'m str>,
    dirs: HashSet<&'m str>,
}

fn kind_filter<'m>(model: &'m IndexModel, kinds: &[String]) -> KindFilter<'m> {
    let mut symbols = HashSet::new();
    let mut files = HashSet::new();
    let mut dirs = HashSet::new();
    for symbol in model.symbols().iter() {
        if !kinds.iter().any(|kind| kind == symbol.kind.as_str()) {
            continue;
        }
        let mut cur: Option<&IndexedSymbol> = Some(symbol);
        let mut hops = 0;
        while let Some(sym) = cur.filter(|sym| sym.file == symbol.file && hops < 64) {
            symbols.insert(sym_id(&sym.file, &sym.path));
            cur = model.parent_symbol(&sym.id);
            hops += 1;
        }
        files.insert(symbol.file.as_str());
        let mut dir = dir_of(&symbol.file);
        while !dir.is_empty() && !dirs.contains(dir) {
            dirs.insert(dir);
            dir = dir_of(dir);
        }
    }
    KindFilter {
        symbols,
        files,
        dirs,
    }
}

struct ChildIds {
    ids: Vec<String>,
    hidden_keys: usize,
}

/// Ids of the children of a node: directories then files, or the symbols inside a file or symbol.
fn child_ids(
    model: &IndexModel,
    id: &str,
    keys: bool,
    filter: Option<&KindFilter<'_>>,
) -> ChildIds {
    let parsed = parse_id(id);
    if let ParsedId::Repo | ParsedId::Dir { .. } = parsed {
        let path = match parsed {
            ParsedId::Dir { path } => path,
            _ => "",
        };
        let children = model.dir_children(path);
        let mut ids: Vec<String> = Vec::new();
        for dir in children.dirs {
            if filter.is_none_or(|filter| filter.dirs.contains(dir.as_str())) {
                ids.push(format!("dir:{dir}"));
            }
        }
        for file in children.files {
            if filter.is_none_or(|filter| filter.files.contains(file.as_str())) {
                ids.push(format!("file:{file}"));
            }
        }
        return ChildIds {
            ids,
            hidden_keys: 0,
        };
    }
    let mut symbols: Vec<&IndexedSymbol> = Vec::new();
    let mut hidden_keys = 0;
    match parsed {
        ParsedId::File { path } => {
            symbols = model.top_level_symbols(path).to_vec();
            // a kind filter is a choice of what to see: no note about keys that were not asked for
            if !keys && filter.is_none() {
                hidden_keys = model
                    .symbols_in_file(path)
                    .iter()
                    .filter(|s| s.kind == SymbolKind::Key)
                    .count();
            }
        }
        ParsedId::Symbol { symbol_id, .. } => symbols = model.child_symbols(symbol_id).to_vec(),
        _ => {}
    }
    let ids = symbols
        .into_iter()
        .filter(|symbol| keys || symbol.kind != SymbolKind::Key)
        .map(|symbol| sym_id(&symbol.file, &symbol.path))
        .filter(|symbol_id| filter.is_none_or(|filter| filter.symbols.contains(symbol_id)))
        .collect();
    ChildIds { ids, hidden_keys }
}

fn make_node(model: &IndexModel, fans: &Fans, id: &str, opts: &OutlineOptions<'_>) -> OutlineNode {
    let base = OutlineNode {
        id: id.to_string(),
        node_type: OutlineType::Repo,
        label: String::new(),
        kind: String::new(),
        word: None,
        range: None,
        files: None,
        symbols: None,
        fan_in: fans.fan_in.get(id).copied().unwrap_or(0),
        fan_out: fans.fan_out.get(id).copied().unwrap_or(0),
        recursive: fans.recursive.contains(id),
        more: 0,
        hidden_keys: 0,
        children: Vec::new(),
    };
    match parse_id(id) {
        ParsedId::Dir { path } => OutlineNode {
            node_type: OutlineType::Dir,
            label: base_name(path).to_string(),
            kind: "dir".to_string(),
            files: Some(model.files_under(path).len()),
            ..base
        },
        ParsedId::File { path } => {
            // `model.file(path)!`: callers pass ids of the index
            let file = model.file(path);
            let indexed = file.map_or(0, |file| file.lines);
            OutlineNode {
                node_type: OutlineType::File,
                label: base_name(path).to_string(),
                kind: file.map_or(String::new(), |file| file.language.to_string()),
                range: Some(Range {
                    start_line: 1,
                    start_col: None,
                    end_line: opts
                        .file_lines
                        .and_then(|file_lines| file_lines(path))
                        .unwrap_or(indexed),
                    end_col: None,
                }),
                ..base
            }
        }
        ParsedId::Symbol { symbol_id, .. } if model.symbol(symbol_id).is_some() => {
            let symbol = model.symbol(symbol_id).expect("checked by the guard");
            OutlineNode {
                node_type: OutlineType::Symbol,
                label: symbol.path.rsplit('.').next().unwrap_or("").to_string(),
                kind: symbol.kind.to_string(),
                word: Some(kind_word(model, symbol)),
                range: Some(Range {
                    start_line: symbol.range.start_line,
                    start_col: None,
                    end_line: symbol.range.end_line,
                    end_col: None,
                }),
                ..base
            }
        }
        _ => OutlineNode {
            id: "repo".to_string(),
            node_type: OutlineType::Repo,
            label: opts.repo_name.to_string(),
            kind: "repo".to_string(),
            files: Some(model.files().len()),
            symbols: Some(model.symbols().len()),
            fan_in: 0,
            fan_out: 0,
            ..base
        },
    }
}

/// The outline below the element `id` (repo, dir, file or symbol), `opts.depth` levels deep.
pub fn build_outline(model: &IndexModel, id: &str, opts: &OutlineOptions<'_>) -> OutlineNode {
    let fans = compute_fans(model);
    let filter = opts.kinds.map(|kinds| kind_filter(model, kinds));
    let filter = filter.as_ref();
    fn fill(
        model: &IndexModel,
        fans: &Fans,
        opts: &OutlineOptions<'_>,
        filter: Option<&KindFilter<'_>>,
        node: &mut OutlineNode,
        depth: i64,
    ) {
        let ChildIds { ids, hidden_keys } = child_ids(model, &node.id, opts.keys, filter);
        node.hidden_keys = hidden_keys;
        if depth <= 0 {
            node.more = ids.len();
            return;
        }
        for mut child_id in ids {
            // a chain of folders that each hold one folder and nothing else (Maven's src/main/java/<package>) is
            // one row, as IDEs show it, and one level of depth
            while child_id.starts_with("dir:") {
                let mut inner = child_ids(model, &child_id, opts.keys, filter).ids;
                if inner.len() != 1 || !inner[0].starts_with("dir:") {
                    break;
                }
                child_id = inner.remove(0);
            }
            let mut child = make_node(model, fans, &child_id, opts);
            fill(model, fans, opts, filter, &mut child, depth - 1);
            node.children.push(child);
        }
    }
    let mut root = make_node(model, &fans, id, opts);
    fill(model, &fans, opts, filter, &mut root, opts.depth);
    root
}

pub fn render_outline(root: &OutlineNode) -> Vec<String> {
    fn visit(node: &OutlineNode, indent: usize, lines: &mut Vec<String>) {
        let mut parts: Vec<String> = vec![node.id.clone()];
        if node.node_type == OutlineType::Repo {
            parts.push(node.label.clone());
            parts.push(format!(
                "{} files, {} symbols",
                node.files.unwrap_or(0),
                node.symbols.unwrap_or(0)
            ));
        } else {
            parts.push(node.word.unwrap_or(&node.kind).to_string());
            if node.node_type == OutlineType::Dir {
                let files = node.files.unwrap_or(0);
                parts.push(format!("{files} file{}", if files == 1 { "" } else { "s" }));
            }
            if let Some(range) = &node.range {
                parts.push(range_text(range));
            }
            parts.push(format!(
                "in={} out={}{}",
                node.fan_in,
                node.fan_out,
                if node.recursive { "  recursive" } else { "" }
            ));
        }
        let mut line = format!("{}{}", "  ".repeat(indent), parts.join("  "));
        if node.more > 0 {
            line.push_str(&format!("  [+{}]", node.more));
        }
        if node.hidden_keys > 0 {
            line.push_str(&format!("  [{} keys hidden]", node.hidden_keys));
        }
        lines.push(line);
        for child in &node.children {
            visit(child, indent + 1, lines);
        }
    }
    let mut lines = Vec::new();
    visit(root, 0, &mut lines);
    lines
}

/// JSON form: `children` are nested, `more` and `hiddenKeys` are left out when zero.
pub fn outline_json(node: &OutlineNode) -> Value {
    let mut out = JsonMap::new();
    out.insert("id".to_string(), json!(node.id));
    out.insert("type".to_string(), json!(node.node_type.as_str()));
    out.insert("label".to_string(), json!(node.label));
    out.insert("kind".to_string(), json!(node.kind));
    if let Some(range) = &node.range {
        out.insert(
            "range".to_string(),
            json!({ "startLine": range.start_line, "endLine": range.end_line }),
        );
    }
    if let Some(files) = node.files {
        out.insert("files".to_string(), json!(files));
    }
    if let Some(symbols) = node.symbols {
        out.insert("symbols".to_string(), json!(symbols));
    }
    out.insert("fanIn".to_string(), json!(node.fan_in));
    out.insert("fanOut".to_string(), json!(node.fan_out));
    if node.recursive {
        out.insert("recursive".to_string(), json!(true));
    }
    if node.more > 0 {
        out.insert("more".to_string(), json!(node.more));
    }
    if node.hidden_keys > 0 {
        out.insert("hiddenKeys".to_string(), json!(node.hidden_keys));
    }
    if !node.children.is_empty() {
        out.insert(
            "children".to_string(),
            Value::Array(node.children.iter().map(outline_json).collect()),
        );
    }
    Value::Object(out)
}

/// Does the tree show a code file (not only settings and text)?
pub fn outline_has_code(root: &OutlineNode) -> bool {
    (root.node_type == OutlineType::File && is_code_language(&root.kind))
        || root.children.iter().any(outline_has_code)
}

/// `outlineNotes`'s answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutlineNotes {
    pub cut: bool,
    pub hidden_keys: bool,
}

/// Does the tree contain nodes with children cut off by the depth limit / hidden config keys?
pub fn outline_notes(root: &OutlineNode) -> OutlineNotes {
    fn visit(node: &OutlineNode, notes: &mut OutlineNotes) {
        if node.more > 0 {
            notes.cut = true;
        }
        if node.hidden_keys > 0 {
            notes.hidden_keys = true;
        }
        for child in &node.children {
            visit(child, notes);
        }
    }
    let mut notes = OutlineNotes::default();
    visit(root, &mut notes);
    notes
}
