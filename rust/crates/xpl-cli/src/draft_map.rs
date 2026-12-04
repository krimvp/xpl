//! Port of `packages/cli/src/draft-map.ts`.
//!
//! `xpl draft map`: the quick map of a whole project. Where `draft repo` draws the architecture top-down and leaves the
//! grouping to the writer, a map covers every code file, so a reader can find any file by what it does:
//!
//! - One graph view per folder (`view:map` for the top, `view:map-<path>` below it), holding its sub-folders and its
//!   files. A folder box `opens` the view of its own folder, so the reader zooms from the project down to one file. The
//!   top starts below folders that hold all the code (`src/`); a folder of one file is that file, and a folder that only
//!   holds one folder is that folder.
//! - Every box gets a name and a one-sentence summary to write. The TODO of a file carries what the index knows: its
//!   header comment, what it defines, who uses it and what it uses. That is usually enough to write the sentence
//!   without opening the file.
//! - A tour "start here": the top map, then each top-level folder, then where a newcomer starts reading: the entry
//!   file (the shallowest file with a `main` function, else with an entry name such as `main`, `index` or `app`).
//! - With a change recorded (`xpl change`), a tour of the changed files on their folder's map, one step per file,
//!   asking how each change serves what was asked. Its id names the head commit, so a later change gets a new tour.
//!
//! Run again on a map, it changes only what the code changed: boxes for new files and folders (`includeAdd`), boxes of
//! files that are gone are removed (`remove`, `includeRemove`), and the names and summaries already written stay.
//! Code that is not the product (`not_product`: tests, examples, fixtures, docs, benchmarks, playgrounds, templates,
//! demos, sandboxes) stays off the map.
//!
//! Rust only. The explainer is read as JSON with JavaScript's rules where it holds what an earlier draft wrote. Where
//! TypeScript throws a `TypeError` on a malformed explainer, the port returns V8's message for the cases a hand edit
//! makes likely: an entry of `nodes`, `views` or `tours` that is `null`, an id that is not text, a stored map whose
//! `include` is missing. Other junk (a list that is no list deeper down) reads as empty.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{json, Map, Value};
use xpl_core::collate::locale_compare;
use xpl_core::util::{
    arr, cmp, js_string, js_trim, js_trim_end, json_quote, utf16_len, utf16_slice,
};
use xpl_core::{
    analyze_change, base_file_of, base_name, is_code_language, path_slug, schema, AnchorInput,
    AnchorRole, ChangeRecord, ChangeStatus, Error, IndexModel, SymbolKind, DEFAULT_EDGE_KINDS,
};

use crate::draft::{
    about_anchor, anchor_value, changed_file_anchor, is_entry_name, is_main_symbol, name_list,
    not_product, note, stored_node_ids, todo, tour_step, Draft, DraftInput, DraftKind,
    NOT_PRODUCT_WORDS, OVERVIEW_EXCLUDE,
};
use crate::format::{plural, plural_many};

/// `MAP_LIMITS`.
pub struct MapLimits {
    /// A folder map with more boxes than this gets a note: group them, or split the folder.
    pub boxes: usize,
    /// A new folder map with more boxes than this opens as a dependency matrix (the reader can switch).
    pub matrix_boxes: usize,
    /// Names in a TODO hint (definitions, users, used files).
    pub hints: usize,
    /// Top-level folders the start tour visits.
    pub tour_parts: usize,
    /// Changed files the change tour visits.
    pub change_steps: usize,
    /// A group proposed on a crowded map holds at most this many files.
    pub group_files: usize,
    /// A header comment is cut to about this many characters.
    pub header_chars: usize,
}

pub const MAP_LIMITS: MapLimits = MapLimits {
    boxes: 30,
    matrix_boxes: 12,
    hints: 4,
    tour_parts: 8,
    change_steps: 12,
    group_files: 8,
    header_chars: 100,
};

/// JavaScript's `\s`, inside a class.
const WS: &str = "\t\n\u{0B}\u{0C}\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

fn re(pattern: &str) -> Regex {
    Regex::new(&pattern.replace("{s}", &format!("[{WS}]"))).expect("a valid pattern")
}

/// The view of a folder: `view:map` for the top, `view:map-<path>` below it.
fn view_id_of(root: &str, path: &str) -> String {
    if path == root {
        return "view:map".to_string();
    }
    let slug = path_slug(path);
    format!("view:map-{}", if slug.is_empty() { "root" } else { &slug })
}

/// The first comment of a file, when the file starts with one (after a shebang, blank lines or a Python coding line):
/// its first sentence, without comment markers. None when the file starts with code.
pub fn header_comment<S: AsRef<str>>(lines: Option<&[S]>) -> Option<String> {
    static SKIP: LazyLock<Regex> =
        LazyLock::new(|| re(r"^{s}*(?:#!|#[^\n\r\u{2028}\u{2029}]*coding[:=]|$)"));
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r#"^(?:/\*[*!]?|"""|''')"#));
    static LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| re(r"^(?://|#)"));
    static LINE_COMMENT_AT: LazyLock<Regex> = LazyLock::new(|| re(r"^{s}*(?://|#)"));
    static STAR: LazyLock<Regex> = LazyLock::new(|| re(r"^\*{s}?"));
    static MARKER: LazyLock<Regex> = LazyLock::new(|| re(r"^(?://+|#+){s}?"));
    static BANNER: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?-u:\b)(?i-u:copyright|spdx-license-identifier|licensed under)(?-u:\b)|©|(?i-u:\(c\)){s}*[0-9]{4}|(?-u:\b)(?i-u:MIT|Apache|BSD|GPL|ISC|MPL)[- ](?i-u:licen[cs]e|[0-9])",
        )
    });
    static CODE_START: LazyLock<Regex> = LazyLock::new(|| {
        re(r#"^(?:import|from|package|module|require|use|["']use strict["'])(?-u:\b)"#)
    });
    static TAG: LazyLock<Regex> = LazyLock::new(|| re(r"^@[A-Za-z0-9_]"));
    static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"{s}+"));
    static WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z]{3,}"));
    let lines: Vec<&str> = lines?.iter().map(AsRef::as_ref).collect();
    let line = |n: usize| lines.get(n).copied();
    let mut text: Vec<String> = Vec::new();
    let mut i = 0usize;
    // The line after the comment.
    let mut after = 0usize;
    // a license or banner comment (`/*! MIT … */`, `// Copyright …`, an SPDX line) says nothing about the file: the
    // comment after it is the header
    for _ in 0..4 {
        text = Vec::new();
        while i < lines.len() && SKIP.is_match(lines[i]) {
            i += 1;
        }
        let first = line(i).map_or("", js_trim);
        let block = BLOCK.find(first).map(|m| m.as_str());
        after = i;
        if let Some(block) = block {
            let close = if block.starts_with("/*") { "*/" } else { block };
            let mut n = i;
            while n < lines.len() && n < i + 20 {
                let mut current = js_trim(lines[n]);
                if n == i {
                    current = &current[block.len()..];
                }
                let end = current.find(close);
                if let Some(end) = end {
                    current = &current[..end];
                }
                text.push(STAR.replace(current, "").into_owned());
                after = n + 1;
                if end.is_some() {
                    break;
                }
                n += 1;
            }
        } else if LINE_COMMENT.is_match(first) {
            while after < lines.len() && LINE_COMMENT_AT.is_match(lines[after]) {
                text.push(MARKER.replace(js_trim(lines[after]), "").into_owned());
                after += 1;
            }
        }
        let banner = first.starts_with("/*!") || BANNER.is_match(&text.join(" "));
        if !banner {
            break;
        }
        text = Vec::new();
        if after == i {
            break;
        }
        i = after;
    }
    // a comment right above a declaration is that declaration's doc, not the file's
    let next = line(after).map_or("", js_trim);
    if !next.is_empty() && !CODE_START.is_match(next) {
        return None;
    }
    let joined: Vec<&str> = text
        .iter()
        .map(String::as_str)
        .filter(|line| !TAG.is_match(line))
        .collect();
    let prose = js_trim(&SPACES.replace_all(&joined.join(" "), " ")).to_string();
    if !WORD.is_match(&prose) {
        return None;
    }
    // `/^.*?[.!?](?=\s|$)/`: the prose holds no line terminator (white space became one space)
    let chars: Vec<(usize, char)> = prose.char_indices().collect();
    let mut sentence = prose.as_str();
    for (k, (at, ch)) in chars.iter().enumerate() {
        if matches!(ch, '.' | '!' | '?')
            && chars
                .get(k + 1)
                .is_none_or(|(_, next)| xpl_core::util::is_js_whitespace(*next))
        {
            sentence = &prose[..at + ch.len_utf8()];
            break;
        }
    }
    Some(if utf16_len(sentence) > MAP_LIMITS.header_chars {
        format!(
            "{}…",
            js_trim_end(utf16_slice(sentence, 0, MAP_LIMITS.header_chars - 1))
        )
    } else {
        sentence.to_string()
    })
}

#[derive(Clone, Default)]
struct Folder {
    dirs: Vec<String>,
    files: Vec<String>,
}

/// The `TypeError` V8 throws when code reads a property of `null` or `undefined`.
fn read_error(of: &str, key: &str) -> Error {
    Error::new(format!("Cannot read properties of {of} (reading '{key}')"))
}

/// The entries of a list of the explainer (`Array.isArray(x) ? x : []`); `Err` for a `null` entry, whose `id`
/// TypeScript reads.
fn entries(value: Option<&Value>) -> Result<Vec<&Value>, Error> {
    let list = match value {
        Some(Value::Array(items)) => items,
        _ => return Ok(Vec::new()),
    };
    if list.iter().any(Value::is_null) {
        return Err(read_error("null", "id"));
    }
    Ok(list.iter().collect())
}

/// `id.startsWith(prefix)` on a value that should be text: V8's error when it is not.
fn starts_with(id: Option<&Value>, prefix: &str, name: &str) -> Result<bool, Error> {
    match id {
        Some(Value::String(id)) => Ok(id.starts_with(prefix)),
        None => Err(read_error("undefined", "startsWith")),
        Some(Value::Null) => Err(read_error("null", "startsWith")),
        Some(_) => Err(Error::new(format!("{name}.startsWith is not a function"))),
    }
}

/// `x.length` of a loose value: a list or a text has one; anything else reads as missing.
fn js_length(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Array(items)) => Some(items.len() as f64),
        Some(Value::String(text)) => Some(utf16_len(text) as f64),
        Some(Value::Object(map)) => map.get("length").and_then(Value::as_f64),
        _ => None,
    }
}

/// `p?.origin !== "user" && (p?.userFields?.length ?? 0) === 0`.
fn owned(p: Option<&Value>) -> bool {
    let p = p.filter(|p| p.is_object());
    p.and_then(|p| p.get("origin")).and_then(Value::as_str) != Some("user")
        && js_length(p.and_then(|p| p.get("userFields"))).unwrap_or(0.0) == 0.0
}

/// `p?.origin === "user" || (p?.userFields?.length ?? 0) > 0`.
fn edited(p: Option<&Value>) -> bool {
    let p = p.filter(|p| p.is_object());
    p.and_then(|p| p.get("origin")).and_then(Value::as_str) == Some("user")
        || js_length(p.and_then(|p| p.get("userFields"))).unwrap_or(0.0) > 0.0
}

/// `list.includes(id)` for the ids of the patch.
fn includes(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x == id)
}

/// The text ids of a stored list (`members`, `include`).
fn text_ids(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// `p?.origin !== "user"` reading of `view.type === "graph"`.
fn is_graph(view: &Value) -> bool {
    view.get("type").and_then(Value::as_str) == Some("graph")
}

pub fn draft_map(input: &DraftInput) -> Result<Draft, Error> {
    static EXTENSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\.[^.]+$").expect("a valid pattern"));
    static OWN_TOUR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^tour:(?:map$|changes-|live$)").expect("a valid pattern"));
    let explainer = &input.explainer.0;
    let model = input.model;
    let texts = input.texts;
    let stored = stored_node_ids(input.explainer);
    let mut notes: Vec<String> = Vec::new();

    let off_map = not_product;
    let is_code_file = |path: &str| {
        model
            .file(path)
            .is_some_and(|f| is_code_language(f.language.as_str()))
    };
    // A file that defines nothing and uses nothing (a package's docstring-only `__init__.py`) has nothing to box.
    let using: HashSet<&str> = model
        .refs()
        .iter()
        .filter_map(|r| model.file_of_symbol_id(&r.from))
        .collect();
    let hollow = |path: &str| model.top_level_symbols(path).is_empty() && !using.contains(path);
    let mapped = |path: &str| is_code_file(path) && !off_map(path) && !hollow(path);
    let mapped_under = |dir: &str| -> Vec<String> {
        model
            .files_under(dir)
            .iter()
            .filter(|f| mapped(f))
            .cloned()
            .collect()
    };

    // The boxes of a folder: its sub-folders (a folder that only holds one folder is that folder) and its files.
    let folder_of = |dir: &str| -> Folder {
        let children = model.dir_children(dir);
        let mut out = Folder {
            dirs: Vec::new(),
            files: children
                .files
                .iter()
                .filter(|f| mapped(f))
                .cloned()
                .collect(),
        };
        for start in children.dirs {
            let mut path = start.clone();
            for _ in 0..32 {
                let inner = model.dir_children(&path);
                let code_dirs: Vec<&String> = inner
                    .dirs
                    .iter()
                    .filter(|d| !mapped_under(d).is_empty())
                    .collect();
                if inner.files.iter().any(|f| mapped(f)) || code_dirs.len() != 1 {
                    break;
                }
                path = code_dirs[0].clone();
            }
            let under = mapped_under(&path);
            if under.len() == 1 {
                out.files.push(under[0].clone());
            } else if under.len() > 1 {
                out.dirs.push(path);
            }
        }
        out.dirs.sort_by(|a, b| cmp(a, b));
        out.files.sort_by(|a, b| cmp(a, b));
        out
    };

    let mut root = String::new();
    for _ in 0..32 {
        let top = folder_of(&root);
        if !top.files.is_empty() || top.dirs.len() != 1 {
            break;
        }
        root = top.dirs[0].clone();
    }
    let all_mapped = mapped_under(&root);
    if all_mapped.is_empty() {
        return Err(Error::new(
            "the index has no code files outside tests, docs, examples and benchmarks: there is nothing to map",
        ));
    }

    // ── Names in hints: a file's name, or as many of its last folders as it takes to tell it from another mapped file
    // of the same name (`core/src/anchors.ts`, `commands/anchors.ts`).
    let mut short_names: HashMap<String, String> = HashMap::new();
    let mut by_name: IndexMap<&str, Vec<&str>> = IndexMap::new();
    for file in &all_mapped {
        by_name.entry(base_name(file)).or_default().push(file);
    }
    let tail = |path: &str, k: usize| -> String {
        let parts: Vec<&str> = path.split('/').collect();
        parts[parts.len().saturating_sub(k)..].join("/")
    };
    for files in by_name.values() {
        for file in files {
            let segments = file.split('/').count();
            let mut n = 1;
            while n < segments
                && files
                    .iter()
                    .any(|o| o != file && tail(o, n) == tail(file, n))
            {
                n += 1;
            }
            short_names.insert(file.to_string(), tail(file, n));
        }
    }
    let short_name = |file: &str| -> String {
        short_names
            .get(file)
            .cloned()
            .unwrap_or_else(|| base_name(file).to_string())
    };
    // A box's path below the folder whose map shows it (`core/src` in `packages`).
    let below = |folder: &str, path: &str| -> String {
        if folder.is_empty() {
            path.to_string()
        } else {
            utf16_slice(path, utf16_len(folder) + 1, usize::MAX).to_string()
        }
    };

    // ── What the index knows about each file: who uses it and what it uses (code outside tests only).
    let mut used_by: HashMap<String, IndexMap<String, usize>> = HashMap::new();
    let mut uses: HashMap<String, IndexMap<String, usize>> = HashMap::new();
    for r in model.refs() {
        let (Some(from), Some(to)) = (
            model.file_of_symbol_id(&r.from),
            model.file_of_symbol_id(&r.to),
        ) else {
            continue;
        };
        if from == to || !mapped(from) || !mapped(to) {
            continue;
        }
        *used_by
            .entry(to.to_string())
            .or_default()
            .entry(from.to_string())
            .or_insert(0) += 1;
        *uses
            .entry(from.to_string())
            .or_default()
            .entry(to.to_string())
            .or_insert(0) += 1;
    }
    let ranked = |map: Option<&IndexMap<String, usize>>| -> Vec<String> {
        let mut list: Vec<(&String, &usize)> = map.into_iter().flatten().collect();
        list.sort_by(|a, b| b.1.cmp(a.1).then_with(|| locale_compare(a.0, b.0)));
        list.into_iter().map(|(file, _)| short_name(file)).collect()
    };
    let definitions = |file: &str| -> Vec<String> {
        let top: Vec<_> = model
            .top_level_symbols(file)
            .iter()
            .filter(|s| s.kind != SymbolKind::Other)
            .collect();
        let named: Vec<_> = top
            .iter()
            .copied()
            .filter(|s| s.kind != SymbolKind::Variable && s.kind != SymbolKind::Key)
            .collect();
        (if named.is_empty() { top } else { named })
            .iter()
            .map(|s| s.path.clone())
            .collect()
    };
    let file_hint = |file: &str| -> String {
        let mut parts: Vec<String> = Vec::new();
        let lines: Option<Vec<String>> = texts
            .lines(file)
            .map(|t| t.lines().map(str::to_string).collect());
        if let Some(header) = header_comment(lines.as_deref()) {
            parts.push(format!("header: {}", json_quote(&header)));
        }
        let defined = definitions(file);
        if !defined.is_empty() {
            parts.push(format!("defines {}", name_list(&defined, MAP_LIMITS.hints)));
        }
        let users = ranked(used_by.get(file));
        if !users.is_empty() {
            parts.push(format!("used by {}", name_list(&users, MAP_LIMITS.hints)));
        }
        let used = ranked(uses.get(file));
        if !used.is_empty() {
            parts.push(format!("uses {}", name_list(&used, MAP_LIMITS.hints)));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join("; "))
        }
    };

    // ── The maps: one per folder, from the top down.
    let mut existing_views: IndexMap<String, &Value> = IndexMap::new();
    // the first id that is no text, which the loop over the stored maps trips on
    let mut bad_view_id: Option<Option<&Value>> = None;
    for v in entries(explainer.get("views"))? {
        match v.get("id") {
            Some(Value::String(id)) => {
                existing_views.insert(id.clone(), v);
            }
            other => {
                if bad_view_id.is_none() {
                    bad_view_id = Some(other);
                }
            }
        }
    }
    let mut stored_nodes: IndexMap<String, &Value> = IndexMap::new();
    // the first id that is no text, which the first loop over the nodes trips on
    let mut bad_node_id: Option<Option<&Value>> = None;
    for n in entries(explainer.get("nodes"))? {
        match n.get("id") {
            Some(Value::String(id)) => {
                stored_nodes.insert(id.clone(), n);
            }
            other => {
                if bad_node_id.is_none() {
                    bad_node_id = Some(other);
                }
            }
        }
    }
    let mut st = MapState::default();

    // Groups of the files of one folder that use each other: pairs joined by the most references first, a group at
    // most `MAP_LIMITS.group_files` files, kept when it has at least 3. Ties go by path, so a draft is stable.
    let group_files = |path: &str, files: &[String]| -> Vec<Group> {
        let in_folder: HashSet<&str> = files.iter().map(String::as_str).collect();
        let mut weight: IndexMap<String, usize> = IndexMap::new();
        for to in files {
            for (from, n) in used_by.get(to).into_iter().flatten() {
                if !in_folder.contains(from.as_str()) || from == to {
                    continue;
                }
                let key = if cmp(from, to).is_lt() {
                    format!("{from}\0{to}")
                } else {
                    format!("{to}\0{from}")
                };
                *weight.entry(key).or_insert(0) += n;
            }
        }
        let mut owner: HashMap<String, String> =
            files.iter().map(|f| (f.clone(), f.clone())).collect();
        fn find(owner: &mut HashMap<String, String>, f: &str) -> String {
            let mut at = f.to_string();
            while owner.get(&at).is_some_and(|o| *o != at) {
                at = owner[&at].clone();
            }
            owner.insert(f.to_string(), at.clone());
            at
        }
        let mut size: HashMap<String, usize> = files.iter().map(|f| (f.clone(), 1)).collect();
        let mut pairs: Vec<(String, usize)> = weight.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| locale_compare(&a.0, &b.0)));
        for (key, _) in &pairs {
            let (a, b) = key.split_once('\0').unwrap_or((key, ""));
            let (ra, rb) = (find(&mut owner, a), find(&mut owner, b));
            if ra == rb || size[&ra] + size[&rb] > MAP_LIMITS.group_files {
                continue;
            }
            let (keep, drop) = if cmp(&ra, &rb).is_lt() {
                (ra, rb)
            } else {
                (rb, ra)
            };
            owner.insert(drop.clone(), keep.clone());
            let total = size[&keep] + size[&drop];
            size.insert(keep, total);
        }
        let mut clusters: IndexMap<String, Vec<String>> = IndexMap::new();
        for f in files {
            let root = find(&mut owner, f);
            clusters.entry(root).or_default().push(f.clone());
        }
        let slug = path_slug(path);
        let mut kept: Vec<Vec<String>> = clusters
            .into_values()
            .filter(|members| members.len() >= 3)
            .collect();
        kept.sort_by(|a, b| {
            b.len()
                .cmp(&a.len())
                .then_with(|| locale_compare(&a[0], &b[0]))
        });
        kept.into_iter()
            .enumerate()
            .map(|(i, members)| {
                let id = format!(
                    "grp:map-{}-{}",
                    if slug.is_empty() { "top" } else { &slug },
                    i + 1
                );
                let names: Vec<String> = members.iter().map(|f| short_name(f)).collect();
                let member_ids: Vec<String> = members.iter().map(|f| format!("file:{f}")).collect();
                let node = json!({
                    "id": id,
                    "label": todo(&format!(
                        "1-3 plain words for what these files do together ({})",
                        name_list(&names, MAP_LIMITS.hints)
                    )),
                    "summary": todo("one plain sentence: the job these files share."),
                    "members": member_ids,
                });
                (id, node, member_ids)
            })
            .collect()
    };
    let top_folder = folder_of(&root);

    // ── Files that moved: a box whose file is gone, and a new file with the same text as that file had at the
    // commit the box was written at. The box's name and sentence go to the new path (exact moves only).
    if let Some(bad) = bad_node_id {
        starts_with(bad, "file:", "id")?;
    }
    let mut moves: IndexMap<String, &Value> = IndexMap::new();
    let mut moved: Vec<String> = Vec::new();
    let new_files: Vec<&String> = all_mapped
        .iter()
        .filter(|f| !stored.contains(&format!("file:{f}")))
        .collect();
    let mut by_text: Option<HashMap<String, Vec<String>>> = None;
    for (id, n) in &stored_nodes {
        if !id.starts_with("file:") || model.has_file(&id[5..]) || !owned(n.get("provenance")) {
            continue;
        }
        let commit = n.get("provenance").and_then(|p| p.get("commit"));
        let full = commit
            .filter(|c| xpl_core::util::js_truthy(Some(c)))
            .map(|c| {
                let commit = js_string(Some(c));
                input
                    .commits
                    .and_then(|commits| commits.get(&commit).cloned())
                    .unwrap_or(commit)
            });
        let old = full
            .filter(|f| !f.is_empty())
            .and_then(|full| texts.text_at(&full, &id[5..]));
        let Some(old) = old else { continue };
        let by_text = by_text.get_or_insert_with(|| {
            let mut map: HashMap<String, Vec<String>> = HashMap::new();
            for f in &new_files {
                if let Some(text) = texts.text(f) {
                    map.entry(text.as_str().to_string())
                        .or_default()
                        .push(f.to_string());
                }
            }
            map
        });
        let same: Vec<&String> = by_text
            .get(old.as_str())
            .into_iter()
            .flatten()
            .filter(|f| !moves.contains_key(*f))
            .collect();
        if same.len() != 1 {
            continue;
        }
        let to = same[0].clone();
        moved.push(format!("{} -> {to}", &id[5..]));
        moves.insert(to, n);
    }
    if !moved.is_empty() {
        notes.push(format!(
            "{} {}: {}",
            plural(moved.len(), "moved file"),
            if moved.len() == 1 {
                "keeps its text"
            } else {
                "keep their text"
            },
            moved.join(", ")
        ));
    }

    // Groups of an earlier draft (`grp:map-…`, each opening the map of its files): their files stay on their group's
    // map, which a refresh keeps and updates like a folder's.
    let mut group_of_file: HashMap<String, String> = HashMap::new();
    for (id, n) in &stored_nodes {
        if !id.starts_with("grp:map-") || !n.get("opens").is_some_and(Value::is_string) {
            continue;
        }
        for member in text_ids(n.get("members")) {
            group_of_file.insert(member, id.clone());
        }
    }

    let has_requests = model.refs().iter().any(|r| r.kind.as_str() == "request");

    let env = VisitEnv {
        model,
        explainer,
        root: &root,
        existing_views: &existing_views,
        stored: &stored,
        stored_nodes: &stored_nodes,
        moves: &moves,
        group_of_file: &group_of_file,
        has_requests,
        folder_of: &folder_of,
        group_files: &group_files,
        file_hint: &file_hint,
        below: &below,
    };
    visit(&env, &mut st, &root, &top_folder)?;
    let MapState {
        mut nodes,
        mut views,
        mut view_of_file,
        mut computed,
        crowded,
        grouping,
        matrices,
        top_include,
    } = st;

    // ── What is gone: boxes of files and folders no longer in the index, and the maps of folders no longer drawn.
    let mut remove: Vec<String> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for (id, n) in &stored_nodes {
        let gone = (id.starts_with("file:") && !model.has_file(&id[5..]))
            || (id.starts_with("dir:") && !model.has_directory(&id[4..]));
        if !gone {
            continue;
        }
        if edited(n.get("provenance")) {
            kept.push(id.clone());
        } else {
            remove.push(id.clone());
        }
    }
    // the maps of the groups of an earlier draft: kept, without the files that are gone
    for (id, n) in &stored_nodes {
        let Some(opens) = n.get("opens").and_then(Value::as_str) else {
            continue;
        };
        if !id.starts_with("grp:map-") || includes(&remove, id) {
            continue;
        }
        let members = arr(n.get("members"));
        let present: Vec<String> = members
            .iter()
            .filter_map(Value::as_str)
            .filter(|m| model.has_file(utf16_slice(m, 5, usize::MAX)))
            .map(str::to_string)
            .collect();
        for m in &present {
            view_of_file.insert(utf16_slice(m, 5, usize::MAX).to_string(), opens.to_string());
        }
        computed.insert(opens.to_string());
        if present.len() == members.len() {
            continue;
        }
        nodes.push(json!({ "id": id, "members": present }));
        if let Some(view) = existing_views.get(opens).filter(|v| is_graph(v)) {
            let mut include_remove: Vec<Value> = Vec::new();
            for m in arr(view.get("include")) {
                if starts_with(Some(m), "file:", "m")?
                    && !m.as_str().is_some_and(|m| includes(&present, m))
                {
                    include_remove.push(m.clone());
                }
            }
            if !include_remove.is_empty() {
                views
                    .push(json!({ "id": opens, "type": "graph", "includeRemove": include_remove }));
            }
        }
    }
    if let Some(bad) = bad_view_id {
        starts_with(bad, "view:map", "id")?;
    }
    for (id, v) in &existing_views {
        if !id.starts_with("view:map") || computed.contains(id) {
            continue;
        }
        if edited(v.get("provenance")) {
            continue;
        }
        remove.push(id.clone());
        for (node_id, n) in &stored_nodes {
            if n.get("opens").and_then(Value::as_str) == Some(id) && !includes(&remove, node_id) {
                nodes.push(json!({ "id": node_id, "opens": null }));
            }
        }
    }
    if !kept.is_empty() {
        notes.push(format!(
            "boxes you edited whose code is gone, left for you to remove: {}",
            name_list(&kept, MAP_LIMITS.hints)
        ));
    }

    // ── Tours: start here (once), and the change (once per recorded change).
    let stored_tours = entries(explainer.get("tours"))?;
    let tour_ids: HashSet<String> = stored_tours
        .iter()
        .filter_map(|t| t.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    let mut tours: Vec<Value> = Vec::new();
    // the boxes of the top map, as drawn (with its groups)
    let top_ids = top_include;
    // The first definition of the part's most used file: where a reader of the part starts.
    let main_definition = |dir: &str| -> Option<AnchorInput> {
        let users =
            |file: &str| -> usize { used_by.get(file).map_or(0, |m| m.values().copied().sum()) };
        let mut files = mapped_under(dir);
        files.sort_by(|a, b| users(b).cmp(&users(a)).then_with(|| locale_compare(a, b)));
        let main = files.into_iter().next()?;
        let first = definitions(&main).into_iter().next()?;
        Some(AnchorInput {
            symbol: Some(first),
            ..AnchorInput::new(main, AnchorRole::Definition)
        })
    };
    // The map's own tours (start here, changes, and `tour:live` of `xpl live`) follow the code: steps lose the boxes
    // and code that are gone, a folder step of the start tour gets its folder's code again, and a step with nothing
    // left to show goes.
    let gone_id = |id: &Value| -> Result<bool, Error> {
        Ok((starts_with(Some(id), "file:", "id")?
            && !model.has_file(utf16_slice(id.as_str().unwrap_or_default(), 5, usize::MAX)))
            || (starts_with(Some(id), "dir:", "id")?
                && !model.has_directory(utf16_slice(
                    id.as_str().unwrap_or_default(),
                    4,
                    usize::MAX,
                ))))
    };
    let change_value = explainer.get("change").filter(|c| !c.is_null());
    for tour in &stored_tours {
        let tour_id = js_string(tour.get("id"));
        if !OWN_TOUR.is_match(&tour_id) || !owned(tour.get("provenance")) {
            continue;
        }
        let mut changed = false;
        let mut steps: Vec<Value> = Vec::new();
        for step in arr(tour.get("steps")) {
            let step_focus = arr(step.get("focus"));
            let mut focus: Vec<&Value> = Vec::new();
            for id in step_focus {
                if !gone_id(id)? {
                    focus.push(id);
                }
            }
            // code before the change stays while the change has it (a deleted file that came back has none)
            let step_code = arr(step.get("code"));
            let kept_code: Vec<&Value> = step_code
                .iter()
                .filter(|a| {
                    let file = a.get("file").and_then(Value::as_str).unwrap_or("undefined");
                    if a.get("at").and_then(Value::as_str) == Some("base") {
                        base_file_of(change_value, file).is_some()
                    } else {
                        model.has_file(file)
                    }
                })
                .collect();
            let mut code: Vec<Option<Value>> = kept_code
                .iter()
                .map(|a| {
                    let mut anchor = Map::new();
                    for key in ["file", "role"] {
                        if let Some(value) = a.get(key) {
                            anchor.insert(key.into(), value.clone());
                        }
                    }
                    for key in ["at", "symbol", "span"] {
                        if xpl_core::util::js_truthy(a.get(key)) {
                            anchor.insert(key.into(), a[key].clone());
                        }
                    }
                    Some(Value::Object(anchor))
                })
                .collect();
            if kept_code.len() < step_code.len() && tour_id == "tour:map" && focus.len() == 1 {
                code = match focus[0].as_str().and_then(|f| f.strip_prefix("dir:")) {
                    Some(dir) => vec![main_definition(dir).map(|a| anchor_value(&a))],
                    None => Vec::new(),
                };
            }
            let view = step.get("view").and_then(Value::as_str);
            let gone = focus.is_empty()
                || view.is_some_and(|view| view.starts_with("view:map") && includes(&remove, view));
            if gone || focus.len() < step_focus.len() || kept_code.len() < step_code.len() {
                changed = true;
            }
            if gone {
                continue;
            }
            let anchors: Vec<Value> = code.into_iter().flatten().collect();
            let mut out = Map::new();
            for key in ["id", "view"] {
                if let Some(value) = step.get(key) {
                    out.insert(key.into(), value.clone());
                }
            }
            out.insert("focus".into(), json!(focus));
            if let Some(note) = step.get("note") {
                out.insert("note".into(), note.clone());
            }
            if !anchors.is_empty() {
                out.insert("code".into(), json!(anchors));
            }
            let editor = step
                .get("editor")
                .filter(|e| xpl_core::util::js_truthy(Some(e)));
            if let Some(editor) = editor {
                let primary = editor.get("primary");
                if anchors
                    .iter()
                    .any(|a| xpl_core::util::js_strict_equal(a.get("file"), primary))
                {
                    out.insert("editor".into(), editor.clone());
                }
            }
            steps.push(Value::Object(out));
        }
        if !changed {
            continue;
        }
        if steps.is_empty() {
            remove.push(tour_id);
        } else {
            let mut out = Map::new();
            if let Some(id) = tour.get("id") {
                out.insert("id".into(), id.clone());
            }
            out.insert("steps".into(), Value::Array(steps));
            tours.push(Value::Object(out));
        }
    }

    // Where a newcomer starts reading: the shallowest mapped file with a `main` (Java's in a class), else with an
    // entry name.
    let entry_file = || -> Option<(String, Option<String>)> {
        let depth = |file: &str| file.split('/').count();
        let first = |mut files: Vec<String>| -> Option<String> {
            files.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| locale_compare(a, b)));
            files.into_iter().next()
        };
        let main_of = |file: &str| {
            model
                .symbols_in_file(file)
                .iter()
                .find(|s| is_main_symbol(model, s))
                .map(|s| s.path.clone())
        };
        let with_main = first(
            all_mapped
                .iter()
                .filter(|f| main_of(f).is_some())
                .cloned()
                .collect(),
        );
        if let Some(file) = with_main {
            let symbol = main_of(&file);
            return Some((file, symbol));
        }
        let named = first(
            all_mapped
                .iter()
                .filter(|f| is_entry_name(&EXTENSION.replace(base_name(f), "")))
                .cloned()
                .collect(),
        )?;
        let symbol = definitions(&named).into_iter().next();
        Some((named, symbol))
    };

    if !tour_ids.contains("tour:map") {
        let mut parts = top_folder.dirs.clone();
        parts.sort_by(|a, b| {
            mapped_under(b)
                .len()
                .cmp(&mapped_under(a).len())
                .then_with(|| locale_compare(a, b))
        });
        parts.truncate(MAP_LIMITS.tour_parts);
        let mut steps: Vec<Value> = vec![tour_step(
            model,
            "t1",
            "view:map",
            &top_ids,
            &note(
                &todo("what the project is, as a plain statement anyone can follow"),
                &[todo(
                    "what it is for and its main parts, in one or two plain sentences; no code names.",
                )],
            ),
            &[about_anchor(model, texts)],
        )];
        for (i, dir) in parts.iter().enumerate() {
            steps.push(tour_step(
                model,
                &format!("t{}", i + 2),
                "view:map",
                &[format!("dir:{dir}")],
                &note(
                    &todo("what this part is for, as a plain statement"),
                    &[todo(
                        "its job in everyday words, and which other parts it works with.",
                    )],
                ),
                &[main_definition(dir)],
            ));
        }
        match entry_file() {
            Some((file, symbol)) => {
                let id = format!("t{}", steps.len() + 1);
                let view = view_of_file
                    .get(&file)
                    .cloned()
                    .unwrap_or_else(|| "view:map".to_string());
                steps.push(tour_step(
                    model,
                    &id,
                    &view,
                    &[format!("file:{file}")],
                    &note(
                        &format!(
                            "Where to go next: {}",
                            todo("where a newcomer starts reading, as a plain statement")
                        ),
                        &[todo(&format!(
                            "why to start at `{file}`: what runs first and which parts it calls."
                        ))],
                    ),
                    &[symbol.map(|symbol| AnchorInput {
                        symbol: Some(symbol),
                        ..AnchorInput::new(file.clone(), AnchorRole::Definition)
                    })],
                ));
            }
            None => notes.push(
                "no entry file found (no `main` function and no file with an entry name such as main, index, app or cli): the start tour has no step on where to start reading; add one if the project has a clear first file"
                    .to_string(),
            ),
        }
        tours.push(json!({
            "id": "tour:map",
            "title": todo("start here: about 5 plain words"),
            "summary": format!(
                "{} {}",
                todo("what the project is and who it is for, in plain words."),
                todo("its main parts, in one sentence.")
            ),
            "steps": steps,
        }));
    }

    if let Some(change_value) = change_value.filter(|c| xpl_core::util::js_truthy(Some(c))) {
        // a working tree has a new index commit id at every edit: its change tour keeps one id
        let worktree = xpl_core::util::js_truthy(change_value.get("worktree"));
        let change: ChangeRecord = schema::decode(change_value).ok_or_else(|| {
            Error::new("the change record of the guide is malformed: run `xpl change` again")
        })?;
        let change_tour_id = format!(
            "tour:changes-{}",
            if worktree {
                "worktree"
            } else {
                utf16_slice(&change.head, 0, 7)
            }
        );
        if !tour_ids.contains(&change_tour_id) {
            let analysis = analyze_change(&change, model, None);
            let changed: Vec<&xpl_core::ChangedFile> = change
                .files
                .iter()
                .filter(|f| {
                    f.status != ChangeStatus::Deleted
                        && model.has_file(&f.path)
                        && view_of_file.contains_key(&f.path)
                })
                .collect();
            let mut steps: Vec<Value> = Vec::new();
            for (i, file) in changed.iter().take(MAP_LIMITS.change_steps).enumerate() {
                let names: Vec<String> = analysis
                    .symbols
                    .iter()
                    .filter(|s| s.file == file.path)
                    .filter_map(|s| model.symbol(&s.symbol_id).map(|sym| sym.path.clone()))
                    .collect::<IndexSet<String>>()
                    .into_iter()
                    .collect();
                let fresh = file.status == ChangeStatus::Added;
                let hint = if names.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({}: {})",
                        if fresh { "new" } else { "changed" },
                        name_list(&names, MAP_LIMITS.hints)
                    )
                };
                let text = if fresh {
                    note(
                        &todo("what this new file is for, as a plain statement"),
                        &[todo(&format!(
                            "what it does and how it serves what was asked, in one or two plain sentences{hint}."
                        ))],
                    )
                } else {
                    note(
                        &todo("what changed in this file, as a plain statement"),
                        &[todo(&format!(
                            "what changed here and how it serves what was asked, in one or two plain sentences{hint}."
                        ))],
                    )
                };
                steps.push(tour_step(
                    model,
                    &format!("t{}", i + 1),
                    &view_of_file[&file.path],
                    &[format!("file:{}", file.path)],
                    &text,
                    &[changed_file_anchor(
                        model,
                        texts,
                        &change,
                        file,
                        AnchorRole::Definition,
                    )],
                ));
            }
            let deleted: Vec<&str> = change
                .files
                .iter()
                .filter(|f| f.status == ChangeStatus::Deleted)
                .map(|f| base_name(&f.path))
                .collect();
            let off_files = change
                .files
                .iter()
                .filter(|f| {
                    f.status != ChangeStatus::Deleted && !view_of_file.contains_key(&f.path)
                })
                .count();
            if changed.len() > MAP_LIMITS.change_steps {
                notes.push(format!(
                    "{} changed files are on the map; the change tour shows the first {}",
                    changed.len(),
                    MAP_LIMITS.change_steps
                ));
            }
            if off_files > 0 {
                notes.push(format!(
                    "{} off the map (tests, docs and others) have no step",
                    plural(off_files, "changed file")
                ));
            }
            if !steps.is_empty() {
                tours.push(json!({
                    "id": change_tour_id,
                    "title": todo("2-5 plain words: what was worked on"),
                    "summary": format!(
                        "{} {}{}",
                        todo("what was asked for, in the words of whoever asked."),
                        todo("what was done and where it stands; name anything deleted."),
                        if deleted.is_empty() {
                            String::new()
                        } else {
                            format!(" Deleted: {}.", name_list(&deleted, MAP_LIMITS.hints))
                        }
                    ),
                    "steps": steps,
                }));
            } else {
                notes.push("no changed file is on the map: no change tour".to_string());
            }
        }
    }

    let left = model
        .files()
        .iter()
        .filter(|f| is_code_file(&f.path) && off_map(&f.path))
        .count();
    let empty = model
        .files()
        .iter()
        .filter(|f| is_code_file(&f.path) && !off_map(&f.path) && hollow(&f.path))
        .count();
    // settings, package and text files are not boxes: say which, so a reader asking "where is the setting?" knows
    let not_code: Vec<&str> = model
        .files()
        .iter()
        .map(|f| f.path.as_str())
        .filter(|path| !is_code_file(path) && !off_map(path))
        .collect();
    notes.insert(
        0,
        format!(
            "{} on {}; {} left off ({NOT_PRODUCT_WORDS}){}{}",
            plural(all_mapped.len(), "code file"),
            plural(computed.len(), "map"),
            plural(left, "file"),
            if empty > 0 {
                format!(
                    "; {} left off (they define and use nothing)",
                    plural(empty, "empty file")
                )
            } else {
                String::new()
            },
            if not_code.is_empty() {
                String::new()
            } else {
                format!(
                    "; {} no box: {}",
                    if not_code.len() == 1 {
                        "1 file that is not code has".to_string()
                    } else {
                        format!("{} files that are not code have", not_code.len())
                    },
                    name_list(&not_code, MAP_LIMITS.hints)
                )
            }
        ),
    );
    if !grouping.is_empty() {
        notes.push(format!(
            "crowded maps get groups of files that use each other ({}): name each group, or remove the ones that are not one job",
            grouping.join("; ")
        ));
    }
    if !crowded.is_empty() {
        notes.push(format!(
            "maps with more than {} boxes: {}. Consider grp boxes for the files that work together",
            MAP_LIMITS.boxes,
            crowded.join(", ")
        ));
    }
    if !matrices.is_empty() {
        notes.push(format!(
            "maps with more than {} boxes open as a dependency matrix (`render: \"matrix\"`; the reader can switch to boxes): {}. Remove the field to open one as boxes and arrows",
            MAP_LIMITS.matrix_boxes,
            matrices.join(", ")
        ));
    }

    let mut patch = Map::new();
    if !nodes.is_empty() {
        patch.insert("nodes".into(), Value::Array(nodes));
    }
    if !views.is_empty() {
        patch.insert("views".into(), Value::Array(views));
    }
    if !tours.is_empty() {
        patch.insert("tours".into(), Value::Array(tours));
    }
    if !remove.is_empty() {
        patch.insert("remove".into(), json!(remove));
    }
    Ok(Draft {
        kind: DraftKind::Map,
        patch: Value::Object(patch),
        notes,
        entry: None,
    })
}

/// What `visit` adds to as it goes down the folders.
#[derive(Default)]
struct MapState {
    nodes: Vec<Value>,
    views: Vec<Value>,
    view_of_file: HashMap<String, String>,
    computed: IndexSet<String>,
    crowded: Vec<String>,
    grouping: Vec<String>,
    matrices: Vec<String>,
    top_include: Vec<String>,
}

/// A group proposed on a crowded map: its id, its node and its member ids.
type Group = (String, Value, Vec<String>);

/// What `visit` reads.
struct VisitEnv<'e> {
    model: &'e IndexModel,
    explainer: &'e Map<String, Value>,
    root: &'e str,
    existing_views: &'e IndexMap<String, &'e Value>,
    stored: &'e HashSet<String>,
    stored_nodes: &'e IndexMap<String, &'e Value>,
    moves: &'e IndexMap<String, &'e Value>,
    group_of_file: &'e HashMap<String, String>,
    has_requests: bool,
    folder_of: &'e dyn Fn(&str) -> Folder,
    group_files: &'e dyn Fn(&str, &[String]) -> Vec<Group>,
    file_hint: &'e dyn Fn(&str) -> String,
    below: &'e dyn Fn(&str, &str) -> String,
}

/// `[...DEFAULT_EDGE_KINDS, "requests"]`.
fn edge_kinds() -> Value {
    let mut kinds: Vec<&str> = DEFAULT_EDGE_KINDS.iter().map(|k| k.as_str()).collect();
    kinds.push("requests");
    json!(kinds)
}

/// One folder's map, then each folder below it (its box, then its maps), then its files' boxes.
fn visit(env: &VisitEnv, st: &mut MapState, path: &str, folder: &Folder) -> Result<(), Error> {
    let root = env.root;
    let view_id = view_id_of(root, path);
    st.computed.insert(view_id.clone());
    let mut include: Vec<String> = folder
        .dirs
        .iter()
        .map(|d| format!("dir:{d}"))
        .chain(
            folder
                .files
                .iter()
                .filter(|f| !env.group_of_file.contains_key(&format!("file:{f}")))
                .map(|f| format!("file:{f}")),
        )
        .collect();
    for file in &folder.files {
        st.view_of_file.insert(file.clone(), view_id.clone());
    }
    let existing = env.existing_views.get(&view_id).copied();
    // a crowded new map: its files that use each other become groups, each a box that opens the map of its files
    let groups = if existing.is_none() && include.len() > MAP_LIMITS.boxes {
        (env.group_files)(path, &folder.files)
    } else {
        Vec::new()
    };
    for (group_id, group, members) in &groups {
        let opens = format!("view:{}", &group_id["grp:".len()..]);
        st.computed.insert(opens.clone());
        let mut node = group.as_object().cloned().unwrap_or_default();
        node.insert("opens".into(), json!(opens));
        st.nodes.push(Value::Object(node));
        let mut view = Map::new();
        view.insert("id".into(), json!(opens));
        view.insert("type".into(), json!("graph"));
        view.insert(
            "title".into(),
            json!(todo("what this group's files do together, in plain words")),
        );
        view.insert("scope".into(), json!({ "root": group_id, "depth": 1 }));
        view.insert("include".into(), json!(members));
        if env.has_requests {
            view.insert("edgeKinds".into(), edge_kinds());
        }
        view.insert("excludeFiles".into(), json!(OVERVIEW_EXCLUDE));
        view.insert("boxText".into(), json!("summary"));
        st.views.push(Value::Object(view));
        for member in members {
            st.view_of_file
                .insert(member["file:".len()..].to_string(), opens.clone());
            // `include.splice(include.indexOf(member), 1)`: -1 removes the last
            match include.iter().position(|id| id == member) {
                Some(at) => {
                    include.remove(at);
                }
                None => {
                    include.pop();
                }
            }
        }
    }
    let label = |path: &str| -> String {
        if path == root {
            "the top".to_string()
        } else {
            path.to_string()
        }
    };
    if !groups.is_empty() {
        let at = folder.dirs.len().min(include.len());
        for (k, (group_id, _, _)) in groups.iter().enumerate() {
            include.insert(at + k, group_id.clone());
        }
        let grouped: usize = groups.iter().map(|(_, _, members)| members.len()).sum();
        st.grouping.push(format!(
            "{}: {} of {grouped} files",
            label(path),
            plural(groups.len(), "group")
        ));
    }
    if include.len() > MAP_LIMITS.boxes {
        st.crowded
            .push(format!("{} ({})", label(path), include.len()));
    }
    if path == root {
        st.top_include = include.clone();
    }
    match existing.filter(|v| is_graph(v)) {
        Some(existing) => {
            let stored_include = match existing.get("include") {
                None => return Err(read_error("undefined", "filter")),
                Some(Value::Null) => return Err(read_error("null", "filter")),
                Some(Value::Array(items)) => items.as_slice(),
                Some(_) => &[],
            };
            let current: HashSet<&str> = stored_include.iter().filter_map(Value::as_str).collect();
            let include_add: Vec<&String> = include
                .iter()
                .filter(|id| !current.contains(id.as_str()))
                .collect();
            let mut include_remove: Vec<Value> = Vec::new();
            for id in stored_include {
                let text = id.as_str().unwrap_or_default();
                let gone = if starts_with(Some(id), "file:", "id")? {
                    !env.model.has_file(utf16_slice(text, 5, usize::MAX))
                } else if starts_with(Some(id), "dir:", "id")? {
                    !env.model.has_directory(utf16_slice(text, 4, usize::MAX))
                } else {
                    false
                };
                if gone {
                    include_remove.push(id.clone());
                }
            }
            if !include_add.is_empty() || !include_remove.is_empty() {
                let mut view = Map::new();
                view.insert("id".into(), json!(view_id));
                view.insert("type".into(), json!("graph"));
                if !include_add.is_empty() {
                    view.insert("includeAdd".into(), json!(include_add));
                }
                if !include_remove.is_empty() {
                    view.insert("includeRemove".into(), Value::Array(include_remove));
                }
                st.views.push(Value::Object(view));
            }
        }
        None => {
            let mut view = Map::new();
            view.insert("id".into(), json!(view_id));
            view.insert("type".into(), json!("graph"));
            let title = if path == root {
                let name = match env.explainer.get("repo").and_then(|r| r.get("name")) {
                    None | Some(Value::Null) => "the project".to_string(),
                    Some(name) => js_string(Some(name)),
                };
                todo(&format!(
                    "the map in plain words (for example: {name}, its parts and how they connect)"
                ))
            } else {
                todo(&format!(
                    "what this map shows, in plain words (now: the files of {path})"
                ))
            };
            view.insert("title".into(), json!(title));
            view.insert(
                "scope".into(),
                json!({
                    "root": if path.is_empty() { "repo".to_string() } else { format!("dir:{path}") },
                    "depth": 1,
                }),
            );
            view.insert("include".into(), json!(include));
            // Web requests to the repository's own routes: the arrow from the screen code to the server code.
            if env.has_requests {
                view.insert("edgeKinds".into(), edge_kinds());
            }
            view.insert("excludeFiles".into(), json!(OVERVIEW_EXCLUDE));
            view.insert("boxText".into(), json!("summary"));
            if include.len() > MAP_LIMITS.matrix_boxes {
                view.insert("render".into(), json!("matrix"));
            }
            st.views.push(Value::Object(view));
            if include.len() > MAP_LIMITS.matrix_boxes {
                st.matrices.push(label(path));
            }
        }
    }
    for dir in &folder.dirs {
        let inner = (env.folder_of)(dir);
        let id = format!("dir:{dir}");
        let opens = view_id_of(root, dir);
        if !env.stored.contains(&id) {
            let count = inner.files.len() + inner.dirs.len();
            let names: Vec<String> = inner
                .dirs
                .iter()
                .chain(inner.files.iter())
                .map(|p| (env.below)(dir, p))
                .collect();
            let (one, many) = if inner.dirs.is_empty() {
                ("file", "files")
            } else {
                ("box", "boxes")
            };
            st.nodes.push(json!({
                "id": id,
                "label": todo(&format!("1-3 plain words for this part (now: {})", (env.below)(path, dir))),
                "summary": todo(&format!(
                    "one plain sentence: what this part does for the project ({}: {}).",
                    plural_many(count, one, many),
                    name_list(&names, MAP_LIMITS.hints)
                )),
                "opens": opens,
            }));
        } else if env
            .stored_nodes
            .get(&id)
            .is_none_or(|n| n.get("opens").is_none())
        {
            st.nodes.push(json!({ "id": id, "opens": opens }));
        }
        visit(env, st, dir, &inner)?;
    }
    for file in &folder.files {
        let id = format!("file:{file}");
        if env.stored.contains(&id) {
            continue;
        }
        if let Some(from) = env.moves.get(file) {
            let mut node = Map::new();
            node.insert("id".into(), json!(id));
            if let Some(label) = from.get("label") {
                node.insert("label".into(), label.clone());
            }
            if let Some(summary) = from.get("summary") {
                node.insert("summary".into(), summary.clone());
            }
            st.nodes.push(Value::Object(node));
            continue;
        }
        st.nodes.push(json!({
            "id": id,
            "label": todo(&format!("2-5 plain words for this file (now: {})", base_name(file))),
            "summary": todo(&format!(
                "one plain sentence: what this file does for the project{}.",
                (env.file_hint)(file)
            )),
        }));
    }
    Ok(())
}
