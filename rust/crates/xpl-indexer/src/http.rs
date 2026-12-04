//! Port of `packages/indexer/src/http.ts`.
//!
//! Web requests linked to the server routes that answer them (ARCHITECTURE.md §3, Web requests).
//!
//! `collect_http_sites` reads one parsed file (file-local, cached with the extraction): the routes it defines, the
//! requests it makes and the prefixes it mounts routers under, each with a literal or template path.
//! `resolve_requests` runs once per build, after all references are known: it adds the mount prefixes to the
//! routes, matches every request by method and normalised path, and returns `request` references from the
//! symbol making the call to the route's handler. They are always heuristic: a matching path is a hint that the
//! call reaches that handler, not proof (a proxy, a base URL or another server may answer it).
//!
//! Detected:
//! - TS/JS routes: `<router>.get|post|put|patch|delete|head|options|all(path, ..., handler)` in a file that imports
//!   express, koa, hono, fastify, restify or polka, or on a receiver named `app`, `router`, `server` or `fastify`;
//!   Next.js `app/**/route.ts` exports (`GET`, `POST`, ...) and `pages/api/**` default exports. Mounts:
//!   `<router>.use|route(prefix, child)`, `new Router({ prefix })`.
//! - TS/JS requests: `fetch`, `axios`, `ky`, `got`, `useSWR` and `$fetch` calls, and `.get/.post/...` on
//!   `axios`, `ky`, `got`, `superagent`, `request(...)` or a receiver named like a client (`api`, `http`,
//!   `client`, `...Client`, `...Api`).
//! - Python routes: `@<router>.get|post|...(path)` and `@<router>.route|api_route(path, methods=[...])`
//!   decorators; mounts: `APIRouter(prefix=)`, `Blueprint(..., url_prefix=)`, `include_router(child, prefix=)`,
//!   `register_blueprint(child, url_prefix=)`. Requests: `.get/.post/...` and `.request(method, url)` on
//!   `requests`, `httpx`, `session`, `client` (and `..._client`, `..._session`).
//! - Go routes: `HandleFunc` / `Handle` (with a `"GET /path"` pattern or none), chi `Get/Post/...` and
//!   `Method(m, path, h)`, gin and echo `GET/POST/...`; mounts: `g := r.Group(prefix)` and chi
//!   `r.Route(prefix, func(r chi.Router) {...})`. Requests: `http.Get/Head/Post/PostForm`,
//!   `http.NewRequest(WithContext)`, and `Get/Head/Post` on a receiver named `...client`.
//!
//! Paths: `:id`, `{id}`, `<int:id>`, `[id]` and `${...}` / f-string / `%s` holes are one parameter;
//! `*`, `{p...}`, `{p:path}`, `<path:p>` and `[...p]` the rest of the path. The query string and the hash
//! are dropped. An absolute URL keeps its path only for a local or example host (`localhost`, `127.0.0.1`,
//! `example.com`, ...); a request to any other host is left out. A string constant at the top of the file reads
//! as its value (`${API_BASE}/greeting`); any other leading `${base}` before the first `/` is dropped (a
//! configured origin). A catch-all route that matches no literal segment (a single-page fallback) links nothing.
//!
//! How the Rust differs from the TypeScript:
//!
//! - The constants of the file are a map handed down (`Constants`), where TypeScript keeps a module variable
//!   for the duration of one file.
//! - `visit` keeps its own stack in place of recursion, and so do the walks that TypeScript starts from inside
//!   a visit (a decorated Python definition, the function of a chi `Route`): the nodes come in the same order.
//! - `resolve_requests` returns an error where TypeScript's stack overflows on a chain of mounts
//!   (`MAX_MOUNT_DEPTH`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex::{NoExpand, Regex};
use serde::{Deserialize, Serialize};
use xpl_core::util::{js_slice, js_trim};
use xpl_core::{
    is_test_file, Error, FileLanguage, FilePath, Range, Reference, ReferenceKind, Resolution,
    SymbolId,
};

use crate::ast::{node_span, span_contains, span_line_count};
use crate::languages::types::{FileContext, Span};
use crate::parse::STACK_OVERFLOW_MESSAGE;
use crate::symbols::{SymbolEntry, SymbolLookup};
use crate::syntax::Node;

/// Where a route's handler is: a name to resolve through the references at that span, code inside a function
/// the route itself defines (an inline callback, a decorated function), or a top-level symbol of the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HttpHandler {
    Ref(Span),
    Inside(Span),
    Symbol(String),
}

/// A router variable: its name in the file, and the span of the use (resolved through the references).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRouter {
    pub name: String,
    pub site: Span,
}

/// Field order: as `collect_http_sites` writes it (`handler` before `router`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRoute {
    /// `NO_METHOD` for the one case TypeScript writes no method (see `go_method`).
    #[serde(
        default = "no_method",
        deserialize_with = "method_or_none",
        skip_serializing_if = "is_no_method"
    )]
    pub method: String,
    pub path: String,
    pub handler: HttpHandler,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router: Option<HttpRouter>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub site: Span,
}

/// The router of a mount: a name in the file, or the span of a use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HttpMountRouter {
    Name(String),
    Site(Span),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpMount {
    pub prefix: String,
    pub router: HttpMountRouter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<HttpRouter>,
}

/// File-local HTTP facts; plain JSON for the extraction cache. Paths are normalised (`normalize_path`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpSites {
    pub file: FilePath,
    pub routes: Vec<HttpRoute>,
    pub requests: Vec<HttpRequest>,
    /// Routes registered on `router` (a name in this file, or the span of a use) answer under `prefix`.
    pub mounts: Vec<HttpMount>,
}

// ─── Paths ────────────────────────────────────────────────────────────────────────────────────────

/// Stands for a part of a path the code computes (`${id}`, `{id}` of an f-string, `%s`).
const HOLE: &str = "\u{0}";
const PARAM: &str = "{}";
const REST: &str = "{*}";
const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

/// JavaScript's `\s` and `.` as character classes (PORTING.md, regular expressions).
const JS_SPACE: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
const JS_DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern of this file compiles")
}

/// `/%[-#0 +]*\d*(?:\.\d+)?[a-zA-Z]/g`
static PRINTF_VERB: LazyLock<Regex> =
    LazyLock::new(|| regex(r"%[-#0 +]*[0-9]*(?:\.[0-9]+)?[a-zA-Z]"));
/// `/\{[^}]*\}/g`
static FORMAT_FIELD: LazyLock<Regex> = LazyLock::new(|| regex(r"\{[^}]*\}"));

/// The string constants at the top of the file being collected (`const API_BASE = "/api/chat"`, `API = "/api"`,
/// Go `const base = "/v1"`), read by name in a path: `` `${API_BASE}/greeting` `` is `/api/chat/greeting`.
type Constants<'t> = HashMap<&'t str, String>;

fn declarations<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    let children_of = |kind: &str, out: &mut Vec<Node<'t>>| {
        out.extend(node.named_children().into_iter().filter(|c| c.is(kind)));
    };
    match node.kind() {
        // an `export_statement` holds no other one: this goes one level down
        "export_statement" => {
            for child in node.named_children() {
                declarations(child, out);
            }
        }
        "expression_statement" => children_of("assignment", out), // Python
        "lexical_declaration" if node.text().starts_with("const") => {
            children_of("variable_declarator", out);
        }
        "const_declaration" => children_of("const_spec", out), // Go
        _ => {}
    }
}

fn file_constants(root: Node<'_>) -> Constants<'_> {
    let mut constants = Constants::new();
    let mut found = Vec::new();
    for child in root.named_children() {
        declarations(child, &mut found);
    }
    for d in found {
        let name = d
            .child_for_field_name("name")
            .or_else(|| d.child_for_field_name("left"));
        let value = d
            .child_for_field_name("value")
            .or_else(|| d.child_for_field_name("right"));
        let value = match value {
            Some(list) if list.is("expression_list") => list.named_child(0),
            value => value,
        };
        let text = path_value(value, &constants, 0);
        if let (Some(name), Some(text)) = (name, text) {
            if name.is("identifier") && !text.contains(HOLE) {
                constants.insert(name.text(), text);
            }
        }
    }
    constants
}

/// The text of a string built from literals, with holes for what is computed; `None` for anything else.
fn path_value(node: Option<Node<'_>>, constants: &Constants<'_>, depth: usize) -> Option<String> {
    let node = node?;
    if depth > 8 {
        return None;
    }
    match node.kind() {
        "identifier" => constants.get(node.text()).cloned(),
        "string" | "template_string" | "interpreted_string_literal" | "raw_string_literal" => {
            let mut out = String::new();
            for c in node.named_children() {
                if c.is("template_substitution") || c.is("interpolation") {
                    let inner = if c.named_child_count() == 1 {
                        c.named_child(0)
                    } else {
                        None
                    };
                    // an empty constant is a hole too: `"" || HOLE`
                    let constant = inner
                        .filter(|inner| inner.is("identifier"))
                        .and_then(|inner| constants.get(inner.text()))
                        .filter(|text| !text.is_empty());
                    out.push_str(constant.map_or(HOLE, String::as_str));
                } else if !c.is("string_start") && !c.is("string_end") {
                    out.push_str(c.text());
                }
            }
            Some(out)
        }
        "concatenated_string" => node
            .named_children()
            .into_iter()
            .map(|c| path_value(Some(c), constants, depth + 1))
            .collect::<Option<Vec<String>>>()
            .map(|parts| parts.concat()),
        "parenthesized_expression" => path_value(node.named_child(0), constants, depth + 1),
        "binary_expression" | "binary_operator" => {
            let op = node.child_for_field_name("operator").map(Node::text);
            let left = path_value(node.child_for_field_name("left"), constants, depth + 1);
            if op == Some("%") {
                return left.map(|left| replace_all(&PRINTF_VERB, &left));
            }
            if op != Some("+") {
                return None;
            }
            let right = path_value(node.child_for_field_name("right"), constants, depth + 1);
            if left.is_none() && right.is_none() {
                return None;
            }
            let mut out = left.unwrap_or_else(|| HOLE.to_string());
            out.push_str(right.as_deref().unwrap_or(HOLE));
            Some(out)
        }
        "call" | "call_expression" => {
            let function = node.child_for_field_name("function")?;
            if function.text() == "fmt.Sprintf" {
                let first = arguments_of(node).first().copied();
                return path_value(first, constants, depth + 1)
                    .map(|text| replace_all(&PRINTF_VERB, &text));
            }
            let is_format = function.is("attribute")
                && function
                    .child_for_field_name("attribute")
                    .is_some_and(|attribute| attribute.text() == "format");
            if is_format {
                let object = function.child_for_field_name("object");
                return path_value(object, constants, depth + 1)
                    .map(|text| replace_all(&FORMAT_FIELD, &text));
            }
            None
        }
        _ => None,
    }
}

/// `text.replace(pattern, HOLE)` for a pattern with the `g` flag.
fn replace_all(pattern: &Regex, text: &str) -> String {
    pattern.replace_all(text, NoExpand(HOLE)).into_owned()
}

/// A host whose URL stays in this repository: local, a test domain, or a computed one.
fn local_host(authority: &str) -> bool {
    /// `/^.*@/`
    static USER: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^{JS_DOT}*@")));
    /// `/:\d*$/`
    static PORT: LazyLock<Regex> = LazyLock::new(|| regex(r":[0-9]*$"));
    static LOCAL: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])$"));
    static LOCAL_DOMAIN: LazyLock<Regex> =
        LazyLock::new(|| regex(r"\.(?:localhost|local|test|example)$"));
    static EXAMPLE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|\.)example\.(?:com|org|net)$"));
    if authority.contains(HOLE) {
        return true;
    }
    let host = USER.replace(authority, "");
    let host = PORT.replace(&host, "").to_lowercase();
    LOCAL.is_match(&host) || LOCAL_DOMAIN.is_match(&host) || EXAMPLE.is_match(&host)
}

fn segment(raw: &str) -> &str {
    /// `/^\*|^\{\w*(?:\.\.\.|:path)\}$|^<path:\w+>$|^\[\[?\.\.\./`
    static REST_SEGMENT: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"^\*|^\{[0-9A-Za-z_]*(?:\.\.\.|:path)\}$|^<path:[0-9A-Za-z_]+>$|^\[\[?\.\.\.")
    });
    /// `/^:|[{<[]/`
    static PARAM_SEGMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"^:|[{<\[]"));
    if raw.contains(HOLE) {
        return PARAM;
    }
    if REST_SEGMENT.is_match(raw) {
        return REST;
    }
    if PARAM_SEGMENT.is_match(raw) {
        return PARAM;
    }
    raw
}

/// `/orders/{}` for `"/orders/:id"`, `` `/orders/${id}?x=1` `` or `"http://localhost:3000/orders/<int:id>"`;
/// `None` when it is not a path of this repository's server (another host, no leading `/`). A route path may
/// be empty (`@router.get("")`): it is the router's own prefix.
fn normalize_path(value: &str, route: bool) -> Option<String> {
    /// `/^(?:[a-z]+:)?\/\/([^/?#]*)(.*)$/i`. Without the `u` flag, `i` folds only ASCII letters onto `[a-z]`.
    static ABSOLUTE: LazyLock<Regex> =
        LazyLock::new(|| regex(&format!("^(?:[a-zA-Z]+:)?//([^/?#]*)({JS_DOT}*)$")));
    let mut v = js_trim(value);
    if let Some(rest) = v.strip_prefix(HOLE) {
        v = rest;
        if !v.starts_with('/') || v.starts_with("//") {
            return None;
        }
    }
    if let Some(absolute) = ABSOLUTE.captures(v) {
        let (authority, rest) = (absolute.get(1)?.as_str(), absolute.get(2)?.as_str());
        if !local_host(authority) {
            return None;
        }
        v = if rest.is_empty() { "/" } else { rest };
    }
    if route && v.is_empty() {
        v = "/";
    }
    if !v.starts_with('/') {
        return None;
    }
    let path = v.split(['?', '#']).next().unwrap_or("");
    let segments: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != "{$}")
        .map(segment)
        .collect();
    Some(format!("/{}", segments.join("/")))
}

fn join_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() || prefix == "/" {
        return path.to_string();
    }
    if path == "/" {
        prefix.to_string()
    } else {
        format!("{prefix}{path}")
    }
}

/// How many literal segments of the route the request matches; `None` when it does not match.
fn match_score(request: &[&str], route: &[String]) -> Option<usize> {
    let mut literal = 0;
    for (i, r) in route.iter().enumerate() {
        if r == REST {
            return (i < request.len()).then_some(literal);
        }
        let q = request.get(i)?;
        if r == PARAM {
            continue;
        }
        if q != r {
            return None; // a computed request segment never matches a literal route segment
        }
        literal += 1;
    }
    (request.len() == route.len()).then_some(literal)
}

fn segments_of(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|s| !s.is_empty())
}

// ─── Collection ───────────────────────────────────────────────────────────────────────────────────

fn arguments_of(call: Node<'_>) -> Vec<Node<'_>> {
    match call.child_for_field_name("arguments") {
        Some(arguments) => arguments
            .named_children()
            .into_iter()
            .filter(|c| !c.is("comment"))
            .collect(),
        None => Vec::new(),
    }
}

/// Python: positional arguments, and keyword arguments by name.
struct PythonArguments<'t> {
    positional: Vec<Node<'t>>,
    keyword: HashMap<&'t str, Node<'t>>,
}

fn python_arguments(call: Node<'_>) -> PythonArguments<'_> {
    let mut arguments = PythonArguments {
        positional: Vec::new(),
        keyword: HashMap::new(),
    };
    for arg in arguments_of(call) {
        if !arg.is("keyword_argument") {
            arguments.positional.push(arg);
        } else {
            let name = arg.child_for_field_name("name").map(Node::text);
            let value = arg.child_for_field_name("value");
            if let (Some(name), Some(value)) = (name, value) {
                if !name.is_empty() {
                    arguments.keyword.insert(name, value);
                }
            }
        }
    }
    arguments
}

/// The last name of a receiver chain: `api` for `api`, `http` for `this.http`, `request` for `request(app)`.
fn receiver_name(node: Option<Node<'_>>) -> &str {
    let mut node = node;
    while let Some(current) = node {
        let name = match current.kind() {
            "identifier" => return current.text(),
            "member_expression" => current.child_for_field_name("property"),
            "attribute" => current.child_for_field_name("attribute"),
            "selector_expression" => current.child_for_field_name("field"),
            "call" | "call_expression" => {
                node = current.child_for_field_name("function");
                continue;
            }
            _ => return "",
        };
        return name.map_or("", Node::text);
    }
    ""
}

/// `{ method: "POST" }` -> the `"POST"` node (a shorthand `{ method }` -> the name).
fn property<'t>(
    object: Option<Node<'t>>,
    key: &str,
    constants: &Constants<'_>,
) -> Option<Node<'t>> {
    let object = object.filter(|object| object.is("object"))?;
    for pair in object.named_children() {
        if pair.is("shorthand_property_identifier") && pair.text() == key {
            return Some(pair);
        }
        if !pair.is("pair") {
            continue;
        }
        let name = pair.child_for_field_name("key");
        let is_key = match name {
            Some(name) if name.is("property_identifier") => name.text() == key,
            name => path_value(name, constants, 0).as_deref() == Some(key),
        };
        if is_key {
            return pair.child_for_field_name("value");
        }
    }
    None
}

/// An HTTP method from a literal (`"post"`, `http.MethodPost`); `*` (any) when it is computed.
fn method_of(node: Option<Node<'_>>, constants: &Constants<'_>) -> String {
    if let Some(node) = node {
        if node.is("selector_expression") {
            if let Some(name) = node.text().strip_prefix("http.Method") {
                return name.to_uppercase();
            }
        }
    }
    match path_value(node, constants, 0) {
        Some(value) if !value.contains(HOLE) => value.to_uppercase(),
        _ => "*".to_string(),
    }
}

/// `/(?:from\s*|require\(\s*)["'](?:express|koa|@koa\/router|koa-router|hono(?:\/[\w/-]+)?|fastify|restify|polka)["']/`
static SERVER_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r#"(?:from[{JS_SPACE}]*|require\([{JS_SPACE}]*)["'](?:express|koa|@koa/router|koa-router|hono(?:/[0-9A-Za-z_/-]+)?|fastify|restify|polka)["']"#
    ))
});
const SERVER_RECEIVERS: [&str; 4] = ["app", "router", "server", "fastify"];

/// `/^(?:axios|ky|got|superagent|request|http|api|client|\$axios|\$http|\$api)$|(?:Client|Api|API|Http)$/`
fn ts_client(name: &str) -> bool {
    matches!(
        name,
        "axios"
            | "ky"
            | "got"
            | "superagent"
            | "request"
            | "http"
            | "api"
            | "client"
            | "$axios"
            | "$http"
            | "$api"
    ) || ["Client", "Api", "API", "Http"]
        .iter()
        .any(|end| name.ends_with(end))
}

const TS_CALLS: [&str; 8] = [
    "fetch",
    "axios",
    "ky",
    "got",
    "useSWR",
    "useSWRImmutable",
    "$fetch",
    "ofetch",
];
const TS_HANDLERS: [&str; 6] = [
    "arrow_function",
    "function_expression",
    "function",
    "identifier",
    "member_expression",
    "call_expression",
];

/// `/^(?:requests|httpx|session|client|http|api)$|_(?:client|session)$/i`. Without the `u` flag, `i` folds
/// only ASCII letters onto the letters of the pattern.
fn py_client(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "requests" | "httpx" | "session" | "client" | "http" | "api"
    ) || name.ends_with("_client")
        || name.ends_with("_session")
}

/// What a route has for a method when TypeScript gives it none. No request has this method: a method read
/// from the code that holds this character is `*`.
const NO_METHOD: &str = HOLE;

fn no_method() -> String {
    NO_METHOD.to_string()
}

fn is_no_method(method: &str) -> bool {
    method == NO_METHOD
}

/// A method as TypeScript's JSON holds it: a string, or (`go_method`) nothing or `{}`.
fn method_or_none<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(method) => method,
        _ => no_method(),
    })
}

/// `GO_METHODS[field]`.
///
/// TypeScript reads a plain object, so the names every object has are found as well: `r.toString("/a", h)` in a Go
/// file is a route whose method is a function. That method equals no request's method, so the route answers
/// only a request whose own method is computed (`*`). `NO_METHOD` behaves the same. As JSON the route has no
/// `method` (for `__proto__`, TypeScript writes `{}`).
fn go_method(field: &str) -> Option<&'static str> {
    Some(match field {
        "Get" => "GET",
        "Post" => "POST",
        "Put" => "PUT",
        "Patch" => "PATCH",
        "Delete" => "DELETE",
        "Head" => "HEAD",
        "Options" => "OPTIONS",
        "constructor"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toLocaleString"
        | "toString"
        | "valueOf"
        | "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__"
        | "__proto__" => NO_METHOD,
        _ => return None,
    })
}

/// `HTTP_METHOD_NAMES.has(name)`: the values of `GO_METHODS`.
fn is_http_method_name(name: &str) -> bool {
    matches!(
        name,
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    )
}

/// TypeScript's `Emit`, with the constants of the file.
struct Emit<'c, 't> {
    ctx: &'c FileContext<'t>,
    constants: Constants<'t>,
    sites: HttpSites,
}

impl<'t> Emit<'_, 't> {
    fn span(&self, node: Node<'_>) -> Span {
        node_span(node, self.ctx.lines)
    }

    fn path_value(&self, node: Option<Node<'_>>) -> Option<String> {
        path_value(node, &self.constants, 0)
    }

    fn router_of(&self, node: Option<Node<'_>>) -> Option<HttpRouter> {
        let node = node.filter(|node| node.is("identifier"))?;
        Some(HttpRouter {
            name: node.text().to_string(),
            site: self.span(node),
        })
    }

    fn request(&mut self, url: Option<Node<'_>>, method: String, call: Node<'_>) {
        let Some(path) = self
            .path_value(url)
            .and_then(|value| normalize_path(&value, false))
        else {
            return;
        };
        // Like a call site: the whole call, or only the callee when the call spans more than 10 lines.
        let whole = self.span(call);
        let site = match call.child_for_field_name("function") {
            Some(function) if span_line_count(&whole) > 10 => self.span(function),
            _ => whole,
        };
        self.sites.requests.push(HttpRequest { method, path, site });
    }

    fn route(
        &mut self,
        method: String,
        path: Option<String>,
        receiver: Option<Node<'_>>,
        handler: HttpHandler,
        prefix: &str,
    ) {
        let Some(normal) = path.and_then(|path| normalize_path(&path, true)) else {
            return;
        };
        let router = self.router_of(receiver);
        self.sites.routes.push(HttpRoute {
            method,
            path: join_path(prefix, &normal),
            handler,
            router,
        });
    }

    fn mount(&mut self, prefix: Option<String>, router: HttpMountRouter, parent: Option<Node<'_>>) {
        let Some(normal) = prefix.and_then(|prefix| normalize_path(&prefix, true)) else {
            return;
        };
        let parent = self.router_of(parent);
        self.sites.mounts.push(HttpMount {
            prefix: normal,
            router,
            parent,
        });
    }
}

/// The routes, requests and mounts of one file (TS/JS, Python, Go); `None` when it has none.
pub fn collect_http_sites(ctx: &FileContext<'_>) -> Option<HttpSites> {
    let collect: fn(&mut Emit<'_, '_>) = match ctx.language {
        FileLanguage::Typescript | FileLanguage::Tsx | FileLanguage::Javascript => collect_ts,
        FileLanguage::Python => collect_python,
        FileLanguage::Go => collect_go,
        _ => return None,
    };
    let mut emit = Emit {
        ctx,
        constants: file_constants(ctx.tree.root_node()),
        sites: HttpSites {
            file: ctx.file.to_string(),
            routes: Vec::new(),
            requests: Vec::new(),
            mounts: Vec::new(),
        },
    };
    collect(&mut emit);
    let sites = emit.sites;
    (sites.routes.len() + sites.requests.len() + sites.mounts.len() > 0).then_some(sites)
}

/// What a visitor says about the node it was given.
enum Next<'t, T> {
    /// TypeScript's `return` without a value: go on with the children.
    Children,
    /// `visit(node, fn)` from inside the visitor, then `return false`: go on with this node (and `T`) in place
    /// of the children.
    Enter(Node<'t>, T),
}

/// Every named node from `root` down, a parent before its children. `state` is what a nested walk of
/// TypeScript closes over (the prefix of a chi `Route`).
fn visit<'t, T: Clone>(
    root: Node<'t>,
    state: T,
    mut each: impl FnMut(Node<'t>, &T) -> Next<'t, T>,
) {
    let mut stack = vec![(root, state)];
    while let Some((node, state)) = stack.pop() {
        match each(node, &state) {
            Next::Children => {
                let children = node.named_children();
                stack.extend(children.into_iter().rev().map(|c| (c, state.clone())));
            }
            Next::Enter(inner, state) => stack.push((inner, state)),
        }
    }
}

fn collect_ts(emit: &mut Emit<'_, '_>) {
    /// `/(?:^|\/)app\/((?:[^/]+\/)*)route\.[cm]?[jt]sx?$/`
    static APP_ROUTE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:^|/)app/((?:[^/]+/)*)route\.[cm]?[jt]sx?$"));
    /// `/(?:^|\/)pages\/(api(?:\/[^/]+)*?)(?:\/index)?\.[cm]?[jt]sx?$/`
    static PAGES_API: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:^|/)pages/(api(?:/[^/]+)*?)(?:/index)?\.[cm]?[jt]sx?$"));
    /// `/^\(.*\)$/`
    fn route_group(s: &str) -> bool {
        s.len() >= 2
            && s.starts_with('(')
            && s.ends_with(')')
            && !s.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    }
    let ctx = emit.ctx;
    let root = ctx.tree.root_node();
    let server = SERVER_IMPORT.is_match(ctx.source);
    let handler = |emit: &Emit<'_, '_>, node: Node<'_>| -> HttpHandler {
        if ["arrow_function", "function_expression", "function"].contains(&node.kind()) {
            HttpHandler::Inside(emit.span(node))
        } else {
            HttpHandler::Ref(emit.span(node))
        }
    };
    // Next.js: `app/api/orders/[id]/route.ts` exports GET, POST, ...; `pages/api/users/index.ts` a default handler.
    let app_route = APP_ROUTE.captures(ctx.file);
    let pages_api = PAGES_API.captures(ctx.file);
    let dir = match (&app_route, &pages_api) {
        (Some(app_route), _) => Some(
            app_route[1]
                .split('/')
                .filter(|s| !s.is_empty() && !route_group(s) && !s.starts_with('@')) // route groups, parallel slots
                .collect::<Vec<&str>>()
                .join("/"),
        ),
        (None, Some(pages_api)) => Some(pages_api[1].to_string()),
        (None, None) => None,
    };
    if let Some(dir) = dir {
        for statement in root.named_children() {
            if !statement.is("export_statement") {
                continue;
            }
            let name_of = |node: Node<'_>| -> Option<String> {
                Some(node.child_for_field_name("name")?.text().to_string())
            };
            let names: Vec<Option<String>> = match statement.child_for_field_name("declaration") {
                None => Vec::new(),
                Some(declaration) if declaration.is("lexical_declaration") => declaration
                    .named_children()
                    .into_iter()
                    .map(name_of)
                    .collect(),
                Some(declaration) => vec![name_of(declaration)],
            };
            if app_route.is_some() {
                for name in names.into_iter().flatten() {
                    if is_http_method_name(&name) {
                        emit.route(
                            name.clone(),
                            Some(format!("/{dir}")),
                            None,
                            HttpHandler::Symbol(name),
                            "",
                        );
                    }
                }
            } else if statement.children().iter().any(|c| c.is("default")) {
                let name = names.into_iter().next().flatten().unwrap_or_else(|| {
                    match statement.child_for_field_name("value") {
                        Some(value) if value.is("identifier") => value.text().to_string(),
                        _ => String::new(),
                    }
                });
                emit.route(
                    "*".to_string(),
                    Some(format!("/{dir}")),
                    None,
                    HttpHandler::Symbol(name),
                    "",
                );
            }
        }
    }
    visit(root, (), |node, ()| {
        if node.is("variable_declarator") {
            // `const router = new Router({ prefix: "/api" })` (koa-router)
            let value = node.child_for_field_name("value");
            let name = node.child_for_field_name("name");
            if let (Some(value), Some(name)) = (value, name) {
                if value.is("new_expression") && name.is("identifier") {
                    let first = arguments_of(value).first().copied();
                    let prefix = property(first, "prefix", &emit.constants);
                    let router = value
                        .child_for_field_name("constructor")
                        .is_some_and(|constructor| constructor.text().ends_with("Router"));
                    if prefix.is_some() && router {
                        emit.mount(
                            emit.path_value(prefix),
                            HttpMountRouter::Name(name.text().to_string()),
                            None,
                        );
                    }
                }
            }
            return Next::Children;
        }
        if !node.is("call_expression") {
            return Next::Children;
        }
        let Some(function) = node.child_for_field_name("function") else {
            return Next::Children;
        };
        let args = arguments_of(node);
        if function.is("identifier") && TS_CALLS.contains(&function.text()) {
            let mut url = args.first().copied();
            // SWR: (key, fetcher)
            let mut init = if function.text().starts_with("useSWR") {
                None
            } else {
                args.get(1).copied()
            };
            if url.is_some_and(|url| url.is("object")) {
                // axios({ url, method })
                (init, url) = (url, property(url, "url", &emit.constants));
            }
            let method = match init {
                None => "GET".to_string(),
                Some(init) if !init.is("object") => "*".to_string(),
                Some(_) => match property(init, "method", &emit.constants) {
                    Some(method) => method_of(Some(method), &emit.constants),
                    None => "GET".to_string(),
                },
            };
            emit.request(url, method, node);
            return Next::Children;
        }
        if !function.is("member_expression") {
            return Next::Children;
        }
        let name = function
            .child_for_field_name("property")
            .map_or("", Node::text);
        let receiver = function.child_for_field_name("object");
        let last = args.last().copied();
        if METHODS.contains(&name) || name == "all" {
            let route_handler = last.filter(|last| {
                args.len() >= 2
                    && TS_HANDLERS.contains(&last.kind())
                    && (server || SERVER_RECEIVERS.contains(&receiver_name(receiver)))
            });
            if let Some(last) = route_handler {
                let method = if name == "all" {
                    "*".to_string()
                } else {
                    name.to_uppercase()
                };
                let path = emit.path_value(args.first().copied());
                let handler = handler(emit, last);
                emit.route(method, path, receiver, handler, "");
            } else if ts_client(receiver_name(receiver)) {
                emit.request(args.first().copied(), name.to_uppercase(), node);
            }
        } else if let (true, true, Some(last)) =
            (name == "use" || name == "route", args.len() >= 2, last)
        {
            // `app.use("/api", orders)`, `router.use("/api", orders.routes())` (koa-router), `app.route("/api", sub)` (hono)
            let child = if last.is("call_expression") {
                last.child_for_field_name("function")
                    .and_then(|function| function.child_for_field_name("object"))
            } else {
                Some(last)
            };
            if let Some(child) = child {
                if child.is("identifier") || child.is("member_expression") {
                    emit.mount(
                        emit.path_value(args.first().copied()),
                        HttpMountRouter::Site(emit.span(child)),
                        receiver,
                    );
                }
            }
        }
        Next::Children
    });
}

fn collect_python(emit: &mut Emit<'_, '_>) {
    let root = emit.ctx.tree.root_node();
    visit(root, (), |node, ()| {
        if node.is("decorated_definition") {
            let definition = node.child_for_field_name("definition");
            let name = definition.and_then(|definition| definition.child_for_field_name("name"));
            let (Some(definition), Some(name)) = (definition, name) else {
                return Next::Children;
            };
            for decorator in node.named_children() {
                let call = if decorator.is("decorator") {
                    decorator.named_child(0)
                } else {
                    None
                };
                let Some(call) = call else {
                    continue;
                };
                let function = if call.is("call") {
                    call.child_for_field_name("function")
                } else {
                    None
                };
                let Some(function) = function.filter(|function| function.is("attribute")) else {
                    continue;
                };
                let attr = function
                    .child_for_field_name("attribute")
                    .map_or("", Node::text);
                let receiver = function.child_for_field_name("object");
                let PythonArguments {
                    positional,
                    keyword,
                } = python_arguments(call);
                let path = emit.path_value(
                    positional
                        .first()
                        .or_else(|| keyword.get("path"))
                        .or_else(|| keyword.get("rule"))
                        .copied(),
                );
                let handler = HttpHandler::Inside(emit.span(name));
                if METHODS.contains(&attr) {
                    emit.route(attr.to_uppercase(), path, receiver, handler, "");
                } else if attr == "route" || attr == "api_route" {
                    let list: Vec<String> = match keyword.get("methods") {
                        None => vec!["GET".to_string()],
                        Some(methods) if methods.is("list") => methods
                            .named_children()
                            .into_iter()
                            .map(|method| method_of(Some(method), &emit.constants))
                            .collect(),
                        Some(_) => vec!["*".to_string()],
                    };
                    for method in list {
                        emit.route(method, path.clone(), receiver, handler.clone(), "");
                    }
                }
            }
            // the decorators are routes, not requests
            return Next::Enter(definition, ());
        }
        if node.is("assignment") {
            // `router = APIRouter(prefix="/items")`, `bp = Blueprint("users", __name__, url_prefix="/users")`
            let left = node.child_for_field_name("left");
            let right = node.child_for_field_name("right");
            if let (Some(left), Some(right)) = (left, right) {
                if left.is("identifier") && right.is("call") {
                    let ctor = receiver_name(right.child_for_field_name("function"));
                    let prefix = python_arguments(right)
                        .keyword
                        .get(if ctor == "Blueprint" {
                            "url_prefix"
                        } else {
                            "prefix"
                        })
                        .copied();
                    if (ctor == "APIRouter" || ctor == "Blueprint") && prefix.is_some() {
                        emit.mount(
                            emit.path_value(prefix),
                            HttpMountRouter::Name(left.text().to_string()),
                            None,
                        );
                    }
                }
            }
            return Next::Children;
        }
        if !node.is("call") {
            return Next::Children;
        }
        let Some(function) = node
            .child_for_field_name("function")
            .filter(|function| function.is("attribute"))
        else {
            return Next::Children;
        };
        let attr = function
            .child_for_field_name("attribute")
            .map_or("", Node::text);
        let receiver = function.child_for_field_name("object");
        let PythonArguments {
            positional,
            keyword,
        } = python_arguments(node);
        if attr == "include_router" || attr == "register_blueprint" {
            let prefix = keyword
                .get(if attr == "include_router" {
                    "prefix"
                } else {
                    "url_prefix"
                })
                .copied();
            if let Some(child) = positional.first() {
                if child.is("identifier") || child.is("attribute") {
                    let prefix = match prefix {
                        Some(prefix) => emit.path_value(Some(prefix)),
                        None => Some(String::new()),
                    };
                    emit.mount(prefix, HttpMountRouter::Site(emit.span(*child)), receiver);
                }
            }
        } else if py_client(receiver_name(receiver)) {
            let url = |at: usize| positional.get(at).or_else(|| keyword.get("url")).copied();
            if METHODS.contains(&attr) {
                emit.request(url(0), attr.to_uppercase(), node);
            } else if attr == "request" {
                let method = positional
                    .first()
                    .or_else(|| keyword.get("method"))
                    .copied();
                emit.request(url(1), method_of(method, &emit.constants), node);
            }
        }
        Next::Children
    });
}

fn collect_go(emit: &mut Emit<'_, '_>) {
    let root = emit.ctx.tree.root_node();
    let echo = emit.ctx.source.contains("\"github.com/labstack/echo");
    let handler = |emit: &Emit<'_, '_>, node: Node<'_>| -> HttpHandler {
        let mut node = node;
        loop {
            if node.is("func_literal") {
                return HttpHandler::Inside(emit.span(node));
            }
            let wrapped = node.is("call_expression")
                && node
                    .child_for_field_name("function")
                    .is_some_and(|function| function.text() == "http.HandlerFunc");
            match arguments_of(node).first() {
                Some(inner) if wrapped => node = *inner,
                _ => return HttpHandler::Ref(emit.span(node)),
            }
        }
    };
    visit(root, String::new(), |node, prefix: &String| {
        if !node.is("call_expression") {
            return Next::Children;
        }
        let Some(function) = node
            .child_for_field_name("function")
            .filter(|function| function.is("selector_expression"))
        else {
            return Next::Children;
        };
        let field = function
            .child_for_field_name("field")
            .map_or("", Node::text);
        let operand = function.child_for_field_name("operand");
        let args = arguments_of(node);
        let arg = |at: usize| args.get(at).copied();
        if operand.is_some_and(|operand| operand.text() == "http") {
            if let "Get" | "Head" | "Post" | "PostForm" = field {
                let method = if field == "PostForm" {
                    "POST"
                } else {
                    go_method(field).unwrap_or("")
                };
                emit.request(arg(0), method.to_string(), node);
                return Next::Children;
            }
            if field == "NewRequest" || field == "NewRequestWithContext" {
                let at = if field == "NewRequest" { 0 } else { 1 };
                emit.request(arg(at + 1), method_of(arg(at), &emit.constants), node);
                return Next::Children;
            }
        }
        // `/client$/i`: only ASCII letters fold onto the letters of the pattern
        if receiver_name(operand)
            .to_ascii_lowercase()
            .ends_with("client")
            && ["Get", "Head", "Post"].contains(&field)
            && args.len() == if field == "Post" { 3 } else { 1 }
        {
            emit.request(arg(0), go_method(field).unwrap_or("").to_string(), node);
            return Next::Children;
        }
        if (field == "HandleFunc" || field == "Handle") && args.len() == 2 {
            // net/http patterns: "/orders/{id}", "GET /orders/{id}", "GET example.com/orders"
            /// `/^(?:([A-Z]+)\s+)?[^/\s]*(\/.*)?$/`
            static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
                regex(&format!(
                    "^(?:([A-Z]+)[{JS_SPACE}]+)?[^/{JS_SPACE}]*(/{JS_DOT}*)?$"
                ))
            });
            let text = emit.path_value(arg(0)).unwrap_or_default();
            if let Some(pattern) = PATTERN.captures(&text) {
                if let Some(path) = pattern.get(2) {
                    let method = pattern.get(1).map_or("*", |method| method.as_str());
                    let handler = handler(emit, args[1]);
                    emit.route(
                        method.to_string(),
                        Some(path.as_str().to_string()),
                        operand,
                        handler,
                        prefix,
                    );
                }
            }
        } else if let (Some(method), 2) = (go_method(field), args.len()) {
            // chi
            let handler = handler(emit, args[1]);
            emit.route(
                method.to_string(),
                emit.path_value(arg(0)),
                operand,
                handler,
                prefix,
            );
        } else if (is_http_method_name(field) || field == "Any") && args.len() >= 2 {
            // gin: (path, handlers...) with the handler last; echo: (path, handler, middleware...)
            let h = if echo { args[1] } else { args[args.len() - 1] };
            let method = if field == "Any" { "*" } else { field };
            let handler = handler(emit, h);
            emit.route(
                method.to_string(),
                emit.path_value(arg(0)),
                operand,
                handler,
                prefix,
            );
        } else if (field == "Method" || field == "MethodFunc") && args.len() == 3 {
            let handler = handler(emit, args[2]);
            emit.route(
                method_of(arg(0), &emit.constants),
                emit.path_value(arg(1)),
                operand,
                handler,
                prefix,
            );
        } else if field == "Route" && args.len() == 2 && args[1].is("func_literal") {
            // chi: `r.Route("/v1", func(r chi.Router) { r.Get("/users", h) })`
            let normal = emit
                .path_value(arg(0))
                .and_then(|inner| normalize_path(&inner, true));
            if let Some(normal) = normal {
                return Next::Enter(args[1], join_path(prefix, &normal));
            }
        } else if field == "Group" && !args.is_empty() {
            // gin, echo: `api := r.Group("/api")`
            let declaration = node.parent().and_then(Node::parent);
            let target = declaration
                .filter(|declaration| {
                    declaration.is("short_var_declaration")
                        || declaration.is("assignment_statement")
                })
                .and_then(|declaration| declaration.child_for_field_name("left"))
                .and_then(|left| left.named_child(0));
            let normal = emit
                .path_value(arg(0))
                .and_then(|value| normalize_path(&value, true));
            if let (Some(target), Some(normal)) = (target, normal) {
                if target.is("identifier") {
                    emit.mount(
                        Some(join_path(prefix, &normal)),
                        HttpMountRouter::Name(target.text().to_string()),
                        operand,
                    );
                }
            }
        }
        Next::Children
    });
}

// ─── Resolution ───────────────────────────────────────────────────────────────────────────────────

/// Are two symbols one, or is one inside the other (`a.ts#test 1` and `a.ts#test 1.handler`)?
fn related(a: &str, b: &str) -> bool {
    let inside = |inner: &str, outer: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('.'))
    };
    a == b || inside(a, b) || inside(b, a)
}

/// Most prefixes one router gets through its mounts (a router mounted in many places).
const MAX_PREFIXES: usize = 16;

/// Rust only. How long a chain of mounts (a router under a router under a router) `prefixes` follows before it
/// gives the error TypeScript's stack overflow gives. Measured: TypeScript follows at most 1,864 (Node 22,
/// default stack), and the limit takes under 4 MiB of stack in a debug build.
const MAX_MOUNT_DEPTH: usize = 4_000;

struct Mount {
    prefix: String,
    parent: Option<String>,
}

struct Route {
    method: String,
    segments: Vec<String>,
    to: SymbolId,
    test: bool,
}

/// What `resolve_requests` reads the references and the mounts through.
struct Requests<'a> {
    by_file: HashMap<&'a str, Vec<&'a Reference>>,
    mounts: HashMap<String, Vec<Mount>>,
}

impl Requests<'_> {
    /// What the name at `span` refers to: the widest reference whose site ends where the span ends.
    fn resolved(&self, file: &str, span: &Span) -> Option<&SymbolId> {
        let mut best: Option<&Reference> = None;
        for reference in self.by_file.get(file).into_iter().flatten() {
            let site = &reference.site;
            if site.end_line != span.end_line || site.end_col != Some(span.end_col) {
                continue;
            }
            if !span_contains(span, site.start_line, site.start_col.unwrap_or(1)) {
                continue;
            }
            let wider = best.is_none_or(|best| {
                site.start_line < best.site.start_line
                    || (site.start_line == best.site.start_line
                        && site.start_col.unwrap_or(1) < best.site.start_col.unwrap_or(1))
            });
            if wider {
                best = Some(reference);
            }
        }
        best.map(|reference| &reference.to)
    }

    fn router_key(&self, file: &str, router: &HttpRouter) -> String {
        match self.resolved(file, &router.site) {
            Some(to) => to.clone(),
            None => format!("{file}#{}", router.name),
        }
    }

    /// The prefixes the routes of the router `key` answer under. `seen` holds the routers on the way here.
    fn prefixes<'k>(
        &'k self,
        key: Option<&'k str>,
        seen: &mut Vec<&'k str>,
    ) -> Result<Vec<String>, Error> {
        // an empty key is no key (`key && ...`)
        let list = key
            .filter(|key| !key.is_empty() && !seen.contains(key))
            .and_then(|key| Some((key, self.mounts.get(key)?)));
        let Some((key, list)) = list else {
            return Ok(vec![String::new()]);
        };
        if seen.len() >= MAX_MOUNT_DEPTH {
            return Err(Error::new(STACK_OVERFLOW_MESSAGE));
        }
        // A mount without a parent is the router's own prefix (`APIRouter(prefix=)`); the others attach it to a
        // parent router, under the parent's own prefixes.
        let own = list
            .iter()
            .find(|m| m.parent.is_none())
            .map_or("", |m| m.prefix.as_str());
        let mut above: Vec<String> = Vec::new();
        let mut attached = false;
        seen.push(key);
        for m in list.iter().filter(|m| m.parent.is_some()) {
            attached = true;
            for p in self.prefixes(m.parent.as_deref(), seen)? {
                above.push(join_path(&p, &m.prefix));
            }
        }
        seen.pop();
        if !attached {
            above.push(String::new());
        }
        Ok(above
            .iter()
            .map(|p| join_path(p, own))
            .take(MAX_PREFIXES)
            .collect())
    }
}

/// `request` references from every request to the routes that answer it: the method agrees (or one side is
/// any) and the path matches; of several matches, those with the most literal segments win (`/orders/latest`
/// over `/orders/:id`), then those whose method is the request's own.
///
/// An `Err` is the `RangeError` TypeScript throws when its stack overflows (`MAX_MOUNT_DEPTH`). Call this on
/// a thread with the stack of `parse::PACK_STACK_BYTES`, as the CLI does: the longest chain it follows needs
/// more stack than a spawned thread has by default.
pub fn resolve_requests(
    sites: &[HttpSites],
    entries: &[SymbolEntry],
    refs: &[Reference],
) -> Result<Vec<Reference>, Error> {
    if !sites.iter().any(|s| !s.requests.is_empty()) {
        return Ok(Vec::new());
    }
    let lookup = SymbolLookup::new(entries);
    let mut requests = Requests {
        by_file: HashMap::new(),
        mounts: HashMap::new(),
    };
    for reference in refs {
        // `from.slice(0, from.indexOf("#"))`: without a `#` the index is -1, and the last character goes
        let file = match reference.from.find('#') {
            Some(at) => &reference.from[..at],
            None => js_slice(&reference.from, 0, Some(-1)),
        };
        requests.by_file.entry(file).or_default().push(reference);
    }

    for s in sites {
        for m in &s.mounts {
            let key = match &m.router {
                HttpMountRouter::Name(name) => Some(format!("{}#{name}", s.file)),
                HttpMountRouter::Site(site) => requests.resolved(&s.file, site).cloned(),
            };
            let Some(key) = key.filter(|key| !key.is_empty()) else {
                continue;
            };
            let parent = m
                .parent
                .as_ref()
                .map(|parent| requests.router_key(&s.file, parent))
                .filter(|parent| !parent.is_empty());
            requests.mounts.entry(key).or_default().push(Mount {
                prefix: m.prefix.clone(),
                parent,
            });
        }
    }

    let mut routes: Vec<Route> = Vec::new();
    for s in sites {
        for r in &s.routes {
            let to = match &r.handler {
                HttpHandler::Symbol(symbol) => {
                    let id = format!("{}#{symbol}", s.file);
                    if lookup.get(&id).is_some() {
                        id
                    } else {
                        format!("{}#", s.file)
                    }
                }
                HttpHandler::Ref(span) => match requests.resolved(&s.file, span) {
                    Some(to) => to.clone(),
                    None => lookup.from_id(&s.file, span.start_line, Some(span.start_col)),
                },
                HttpHandler::Inside(span) => {
                    lookup.from_id(&s.file, span.start_line, Some(span.start_col))
                }
            };
            let key = r
                .router
                .as_ref()
                .map(|router| requests.router_key(&s.file, router));
            let under: IndexSet<String> = requests
                .prefixes(key.as_deref(), &mut Vec::new())?
                .into_iter()
                .collect();
            for p in under {
                routes.push(Route {
                    method: r.method.clone(),
                    segments: segments_of(&join_path(&p, &r.path))
                        .map(str::to_string)
                        .collect(),
                    to: to.clone(),
                    test: is_test_file(&s.file),
                });
            }
        }
    }

    let mut out: Vec<Reference> = Vec::new();
    for s in sites {
        for q in &s.requests {
            let segments: Vec<&str> = segments_of(&q.path).collect();
            let mut best: Option<usize> = None;
            let mut targets: Vec<&SymbolId> = Vec::new();
            let from = lookup.from_id(&s.file, q.site.start_line, Some(q.site.start_col));
            for r in &routes {
                if q.method != "*" && r.method != "*" && q.method != r.method {
                    continue;
                }
                // a server a test starts answers that test only (ky's tests each start one on "/"): its routes match the
                // requests of the same test, not those of every other test and type test
                if r.test && !related(&from, &r.to) {
                    continue;
                }
                // A catch-all that matches no literal segment (`/{full_path:path}`, `app.get("*")`) is a single-page
                // fallback or a proxy: it answers every path, so it tells nothing about this one.
                let literal = match match_score(&segments, &r.segments) {
                    Some(0) if r.segments.iter().any(|segment| segment == REST) => continue,
                    Some(literal) => literal,
                    None => continue,
                };
                let score = literal * 2 + usize::from(q.method == r.method);
                if best.is_none_or(|best| score > best) {
                    best = Some(score);
                    targets = vec![&r.to];
                } else if best == Some(score) {
                    targets.push(&r.to);
                }
            }
            let mut seen: HashSet<&SymbolId> = HashSet::new();
            for to in targets {
                if seen.insert(to) && *to != from {
                    out.push(Reference {
                        provider: None,
                        from: from.clone(),
                        to: to.clone(),
                        kind: ReferenceKind::Request,
                        site: Range {
                            start_line: q.site.start_line,
                            start_col: Some(q.site.start_col),
                            end_line: q.site.end_line,
                            end_col: Some(q.site.end_col),
                        },
                        resolution: Resolution::Heuristic,
                    });
                }
            }
        }
    }
    Ok(out)
}
