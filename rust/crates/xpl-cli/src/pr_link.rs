//! Port of `packages/cli/src/pr-link.ts`.
//!
//! One PR comment links the current staged preview at a team-configured static destination. `link`
//! points it at the current version after a fresh GitHub check; `checkLink` (run by a PR workflow) marks
//! it outdated when the PR head or base moves. Neither uploads files: the destination serves `xpl stage`'s folder.
//!
//! Rust: a link record and a staged manifest are JSON as GitHub and the file give them (see `stage.rs`).
//! `new URL` is [`Url::parse`], the WHATWG parser for what these checks read; see its notes for the limits.

use std::net::Ipv6Addr;

use serde::Serialize;
use serde_json::{json, Value};
use xpl_core::util::{js_string, js_truthy, json_stringify, JsonMap};

use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::git::FULL_SHA;
use crate::node_path::{basename, join, resolve};
use crate::pr::{pr_process, resolve_pr, PrIdentity};
use crate::stage::{
    deep_equal, is_text, is_version_name, json_parse, opt, prop, real, strict_equal,
};

const MARKER: &str = "<!-- xpl-pr-preview ";
// Only people with write access can own the link; anyone else's marker is ignored.
const TRUSTED: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

/// `"team" | "public"`.
pub type Visibility = &'static str;

/// What `linkPr` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LinkResult {
    pub action: &'static str,
    pub pr: String,
    pub current: String,
    pub version: String,
}

/// What `checkPrLink` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    pub action: &'static str,
    pub pr: String,
}

/// A link comment found on the PR: its `id` and its record, as GitHub gave them.
struct Existing {
    id: Value,
    record: Value,
}

fn gh(ctx: &Ctx, args: &[String]) -> CliResult<String> {
    let mut all: Vec<String> = ["api", "--hostname", "github.com"]
        .map(str::to_string)
        .to_vec();
    all.extend(args.iter().cloned());
    pr_process("gh", &all, &ctx.cwd, &ctx.env, ctx.io.signal.as_ref(), None)
}

/// `sha.slice(0, 7)`: the first 7 UTF-16 units of text; a list (that passed `FULL_SHA.test`) as it prints.
fn short(sha: Option<&Value>) -> String {
    match sha {
        Some(Value::String(text)) => {
            let units: Vec<u16> = text.encode_utf16().take(7).collect();
            String::from_utf16_lossy(&units)
        }
        other => js_string(other),
    }
}

fn render(record: &Value) -> String {
    // JSON in an HTML comment: escaped angle brackets cannot close it early.
    let marker = format!(
        "{MARKER}{} -->",
        json_stringify(record)
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
    );
    let url = js_string(record.get("url"));
    let version = format!("{url}/{}/index.html", js_string(record.get("version")));
    let (head, base) = (short(record.get("head")), short(record.get("base")));
    let lines = match record.get("outdated").filter(|outdated| js_truthy(Some(outdated))) {
        Some(outdated) => vec![
            marker,
            format!(
                "**Outdated code explainer preview.** It describes head `{head}` (base `{base}`); the PR is now at head `{}` (base `{}`).",
                short(outdated.get("head")),
                short(outdated.get("base"))
            ),
            String::new(),
            format!(
                "[The last published version]({version}) stays readable. Publish the new head with `xpl pr create`, `xpl pr finish`, `xpl stage` and `xpl pr link`."
            ),
        ],
        None => vec![
            marker,
            format!("**Code explainer preview** for head `{head}` (base `{base}`)."),
            String::new(),
            format!("[Open the current preview]({url}/current/index.html) · [This version]({version})"),
            String::new(),
            format!(
                "Readers: {}. Updated in place by `xpl pr link`.",
                js_string(record.get("visibility"))
            ),
        ],
    };
    lines.join("\n")
}

fn parse_record(body: &str) -> Option<Value> {
    let line = body.split('\n').next().unwrap_or_default();
    if !line.starts_with(MARKER) || !line.ends_with(" -->") {
        return None;
    }
    // `line.slice(MARKER.length, -4)`: both ends are ASCII, so bytes count as UTF-16 units do
    let text = line.get(MARKER.len()..line.len() - 4).unwrap_or_default();
    let record: Value = serde_json::from_str(text).ok()?;
    if record.is_null() {
        return None; // `record.head` throws, and the catch answers undefined
    }
    let r = Some(&record);
    let valid = FULL_SHA.is_match(&js_string(opt(r, "head")))
        && FULL_SHA.is_match(&js_string(opt(r, "base")))
        && is_version_name(&js_string(opt(r, "version")))
        && Url::parse(&js_string(opt(r, "url")))
            .is_some_and(|url| url.href.starts_with("http://") || url.href.starts_with("https://"))
        && (is_text(opt(r, "visibility"), "team") || is_text(opt(r, "visibility"), "public"));
    valid.then_some(record)
}

fn find_link(ctx: &Ctx, repository: &str, number: &str) -> CliResult<Option<Existing>> {
    let pages = json_parse(&gh(
        ctx,
        &[
            "--paginate".to_string(),
            "--slurp".to_string(),
            format!("repos/{repository}/issues/{number}/comments?per_page=100"),
        ],
    )?)?;
    // `pages.flat()`
    let pages = match pages {
        Value::Array(pages) => pages,
        Value::Null => {
            return Err(CliError::other(
                "Cannot read properties of null (reading 'flat')",
            ))
        }
        // V8 names the call that a `for … of` cannot iterate
        _ => {
            return Err(CliError::other(
                "pages.flat is not a function or its return value is not iterable",
            ))
        }
    };
    let comments = pages.into_iter().flat_map(|page| match page {
        Value::Array(items) => items,
        other => vec![other],
    });
    for comment in comments {
        let association = prop(Some(&comment), "author_association")?;
        let trusted = association
            .and_then(Value::as_str)
            .is_some_and(|association| TRUSTED.contains(&association));
        if !trusted {
            continue;
        }
        let record = match comment.get("body") {
            None | Some(Value::Null) => parse_record(""),
            Some(Value::String(body)) => parse_record(body),
            // `xpl.mjs`, the build that runs, names the variable `body3`
            Some(_) => return Err(CliError::other("body3.split is not a function")),
        };
        if let Some(record) = record {
            return Ok(Some(Existing {
                id: comment.get("id").cloned().unwrap_or(Value::Null),
                record,
            }));
        }
    }
    Ok(None)
}

/// `"unchanged" | "updated" | "created"`.
fn write(
    ctx: &Ctx,
    repository: &str,
    number: &str,
    record: &Value,
    existing: Option<&Existing>,
) -> CliResult<&'static str> {
    let body = render(record);
    if existing.is_some_and(|existing| deep_equal(Some(&existing.record), Some(record))) {
        return Ok("unchanged");
    }
    let args = match existing {
        Some(existing) => vec![
            "--method".to_string(),
            "PATCH".to_string(),
            format!(
                "repos/{repository}/issues/comments/{}",
                js_string(Some(&existing.id))
            ),
            "-f".to_string(),
            format!("body={body}"),
        ],
        None => vec![
            "--method".to_string(),
            "POST".to_string(),
            format!("repos/{repository}/issues/{number}/comments"),
            "-f".to_string(),
            format!("body={body}"),
        ],
    };
    let written = gh(ctx, &args)?;
    if existing.is_some() {
        return Ok("updated");
    }
    // A comment from someone without write access would not count as the link next time; remove it.
    let created = json_parse(&written)?;
    let association = prop(Some(&created), "author_association")?;
    if !association
        .and_then(Value::as_str)
        .is_some_and(|association| TRUSTED.contains(&association))
    {
        let untrusted =
            format!("only an owner, member or collaborator of {repository} can keep the PR link");
        let id = js_string(created.get("id"));
        if let Err(error) = gh(
            ctx,
            &[
                "--method".to_string(),
                "DELETE".to_string(),
                format!("repos/{repository}/issues/comments/{id}"),
            ],
        ) {
            return Err(CliError::new(format!(
                "{untrusted}, and removing its comment {id} failed ({}); delete it by hand",
                error.message
            ))
            .extra("posted", true));
        }
        return Err(
            CliError::new(format!("{untrusted}; the comment was removed")).extra("posted", true),
        );
    }
    Ok("created")
}

/// The identity `resolvePr` reads from a recorded PR: `repository`, `number` and `url`.
pub(crate) fn recorded_identity(pr: Option<&Value>) -> PrIdentity {
    PrIdentity {
        repository: js_string(opt(pr, "repository")),
        number: opt(pr, "number")
            .and_then(Value::as_f64)
            .unwrap_or_default() as i64,
        url: js_string(opt(pr, "url")),
    }
}

/// Points the PR's one link at `<url>/current` and the staged current version.
pub fn link_pr(
    ctx: &Ctx,
    directory: &str,
    url: &str,
    visibility: Visibility,
) -> CliResult<LinkResult> {
    let Some(base) = Url::parse(url) else {
        return Err(CliError::usage(format!(
            "--url must be an http(s) URL: {url}"
        )));
    };
    if (base.protocol != "https:" && base.protocol != "http:")
        || !base.username.is_empty()
        || !base.password.is_empty()
        || !base.search().is_empty()
        || !base.hash().is_empty()
    {
        return Err(CliError::usage(format!(
            "--url must be an http(s) base URL without credentials, query or fragment: {url}"
        )));
    }
    let current = resolve(&resolve(&ctx.cwd, directory), "current");
    let (version, manifest) = real(&current)
        .and_then(|target| {
            let manifest = join(&[&current, "manifest.json"]);
            let bytes = std::fs::read(&manifest).map_err(|error| {
                CliError::other(crate::fsutil::fs_error(&error, "open", &manifest).message)
            })?;
            Ok((
                basename(&target).to_string(),
                json_parse(&String::from_utf8_lossy(&bytes))?,
            ))
        })
        .map_err(|error| {
            CliError::new(format!(
                "no staged current version in {directory}: {}",
                error.message
            ))
        })?;
    let m = Some(&manifest);
    // `manifest.prResult?.manifest.pr`
    let pr = match prop(m, "prResult")? {
        None | Some(Value::Null) => None,
        result => prop(opt(result, "manifest"), "pr")?,
    };
    let invalid = || {
        CliError::new(format!(
            "{directory}/current is not a ready PR version; stage it with xpl stage --pr-result first"
        ))
    };
    if !is_text(opt(m, "kind"), "xpl-ready-version")
        || !is_text(opt(m, "version"), &version)
        || !is_version_name(&version)
        || !js_truthy(opt(opt(m, "readiness"), "ready"))
        || !js_truthy(pr)
    {
        return Err(invalid());
    }
    let commits = opt(m, "commits");
    if !strict_equal(prop(commits, "head")?, prop(prop(pr, "head")?, "sha")?)
        || !strict_equal(prop(commits, "base")?, prop(prop(pr, "base")?, "sha")?)
    {
        return Err(invalid());
    }
    let (head, base_sha) = (opt(opt(pr, "head"), "sha"), opt(opt(pr, "base"), "sha"));
    let observed = resolve_pr(
        &recorded_identity(pr),
        &ctx.cwd,
        &ctx.env,
        ctx.io.signal.as_ref(),
    )?;
    if !is_text(head, &observed.head.sha) || !is_text(base_sha, &observed.base.sha) {
        return Err(CliError::new(format!(
            "the PR moved since this version was staged (head {}); the link was not changed. Create, finish and stage the new head.",
            short(Some(&json!(observed.head.sha)))
        )));
    }
    let repository = js_string(opt(pr, "repository"));
    let number = js_string(opt(pr, "number"));
    let answer = json_parse(&gh(ctx, &[format!("repos/{repository}")])?)?;
    let private = match prop(Some(&answer), "private")? {
        Some(Value::Bool(private)) => *private,
        _ => {
            return Err(CliError::new(format!(
                "cannot read the visibility of {repository}"
            )))
        }
    };
    if private && visibility == "public" {
        return Err(CliError::new(format!(
            "{repository} is a private repository; publish its preview to a team destination (--visibility team)"
        )));
    }
    let record_url = base.href.trim_end_matches('/').to_string();
    let mut record = JsonMap::new();
    record.insert("head".to_string(), head.cloned().unwrap_or(Value::Null));
    record.insert("base".to_string(), base_sha.cloned().unwrap_or(Value::Null));
    record.insert("version".to_string(), json!(version));
    record.insert("url".to_string(), json!(record_url));
    record.insert("visibility".to_string(), json!(visibility));
    let record = Value::Object(record);
    let action = find_link(ctx, &repository, &number)
        .and_then(|existing| write(ctx, &repository, &number, &record, existing.as_ref()))
        .map_err(|error| {
            if error.is_cli() && js_truthy(error.extra.get("posted")) {
                return error;
            }
            CliError::new(format!(
                "{}. Staged versions are kept and the previous PR link is unchanged; fix access and rerun xpl pr link.",
                error.message
            ))
        })?;
    // A push between the check above and the write must not leave the old head shown as current.
    if check_pr_link(ctx, &recorded_identity(pr))?.action == "outdated" {
        return Err(CliError::new(
            "the PR moved while linking; the comment now marks this version outdated. Create, finish and stage the new head.",
        ));
    }
    Ok(LinkResult {
        action,
        pr: js_string(opt(pr, "url")),
        current: format!("{record_url}/current/index.html"),
        version: format!("{record_url}/{version}/index.html"),
    })
}

/// For a PR workflow: marks the one link outdated when GitHub's base or head no longer matches it.
pub fn check_pr_link(ctx: &Ctx, input: &PrIdentity) -> CliResult<CheckResult> {
    let pr = resolve_pr(input, &ctx.cwd, &ctx.env, ctx.io.signal.as_ref())?;
    let number = pr.number.to_string();
    let Some(existing) = find_link(ctx, &pr.repository, &number)? else {
        return Ok(CheckResult {
            action: "none",
            pr: pr.url,
        });
    };
    // `const { outdated: _outdated, ...record } = existing.record`
    let mut record = match &existing.record {
        Value::Object(map) => map.clone(),
        _ => JsonMap::new(),
    };
    record.shift_remove("outdated");
    let r = Some(&existing.record);
    let moved = !is_text(opt(r, "head"), &pr.head.sha) || !is_text(opt(r, "base"), &pr.base.sha);
    if moved {
        record.insert(
            "outdated".to_string(),
            json!({ "head": pr.head.sha, "base": pr.base.sha }),
        );
    }
    let action = write(
        ctx,
        &pr.repository,
        &number,
        &Value::Object(record),
        Some(&existing),
    )?;
    Ok(CheckResult {
        action: if action == "unchanged" {
            action
        } else if moved {
            "outdated"
        } else {
            "current"
        },
        pr: pr.url,
    })
}

// ─── new URL ────────────────────────────────────────────────────────────────────────────────────────

/// What `new URL(input)` gives that these checks read.
///
/// The WHATWG URL parser for an absolute URL without a base: the special schemes with their host (domain,
/// IPv4 and IPv6 forms), port, path, query and fragment, percent-encoded as Node does. Limits: a host with
/// non-ASCII letters is lowercased and Punycode-encoded without the rest of the UTS 46 mapping, and a
/// `file:` or non-special URL is only checked for what makes it fail to parse (`linkPr` refuses those anyway).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    pub protocol: String,
    pub username: String,
    pub password: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
    pub href: String,
}

impl Url {
    /// `url.search`: `""` for no query or an empty one.
    pub fn search(&self) -> String {
        match self.query.as_deref() {
            None | Some("") => String::new(),
            Some(query) => format!("?{query}"),
        }
    }

    /// `url.hash`.
    pub fn hash(&self) -> String {
        match self.fragment.as_deref() {
            None | Some("") => String::new(),
            Some(fragment) => format!("#{fragment}"),
        }
    }

    pub fn parse(input: &str) -> Option<Url> {
        let trimmed = input.trim_matches(|c: char| c <= ' ');
        let text: String = trimmed
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
            .collect();
        let colon = text.find(':')?;
        let scheme = &text[..colon];
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        let rest = &text[colon + 1..];
        let default_port = match scheme.as_str() {
            "http" | "ws" => Some(80),
            "https" | "wss" => Some(443),
            "ftp" => Some(21),
            _ => None,
        };
        if scheme == "file" {
            return Some(Url {
                protocol: "file:".to_string(),
                username: String::new(),
                password: String::new(),
                query: None,
                fragment: None,
                href: format!("file:{rest}"),
            });
        }
        let special = default_port.is_some();
        let (authority, after) = if special {
            let rest = rest.trim_start_matches(['/', '\\']);
            let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
            (Some(&rest[..end]), &rest[end..])
        } else if let Some(rest) = rest.strip_prefix("//") {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            (Some(&rest[..end]), &rest[end..])
        } else {
            (None, rest)
        };
        let mut username = String::new();
        let mut password = String::new();
        let mut host = String::new();
        let mut port = String::new();
        if let Some(authority) = authority {
            let (userinfo, hostport) = match authority.rfind('@') {
                Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
                None => (None, authority),
            };
            if let Some(userinfo) = userinfo {
                let (user, pass) = match userinfo.find(':') {
                    Some(at) => (&userinfo[..at], &userinfo[at + 1..]),
                    None => (userinfo, ""),
                };
                username = encode(user, USERINFO);
                password = encode(pass, USERINFO);
            }
            let (host_text, port_text) = split_port(hostport)?;
            if !port_text.is_empty() {
                if !port_text.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let value: u32 = port_text
                    .trim_start_matches('0')
                    .parse()
                    .ok()
                    .or_else(|| port_text.bytes().all(|b| b == b'0').then_some(0))?;
                if value > 65535 {
                    return None;
                }
                if Some(value) != default_port {
                    port = value.to_string();
                }
            }
            if special && host_text.is_empty() {
                return None;
            }
            if (userinfo.is_some() || !port_text.is_empty()) && host_text.is_empty() {
                return None;
            }
            host = if special {
                parse_host(host_text)?
            } else {
                opaque_host(host_text)?
            };
        }
        let (path_and_query, fragment) = match after.find('#') {
            Some(at) => (&after[..at], Some(encode(&after[at + 1..], FRAGMENT))),
            None => (after, None),
        };
        let (path, query) = match path_and_query.find('?') {
            Some(at) => (
                &path_and_query[..at],
                Some(encode(
                    &path_and_query[at + 1..],
                    if special { SPECIAL_QUERY } else { QUERY },
                )),
            ),
            None => (path_and_query, None),
        };
        let path = if special || authority.is_some() {
            normalize_path(path, special)
        } else {
            encode(path, C0)
        };
        let mut href = format!("{scheme}:");
        if authority.is_some() {
            href.push_str("//");
            if !username.is_empty() || !password.is_empty() {
                href.push_str(&username);
                if !password.is_empty() {
                    href.push(':');
                    href.push_str(&password);
                }
                href.push('@');
            }
            href.push_str(&host);
            if !port.is_empty() {
                href.push(':');
                href.push_str(&port);
            }
        }
        href.push_str(&path);
        if let Some(query) = &query {
            href.push('?');
            href.push_str(query);
        }
        if let Some(fragment) = &fragment {
            href.push('#');
            href.push_str(fragment);
        }
        Some(Url {
            protocol: format!("{scheme}:"),
            username,
            password,
            query,
            fragment,
            href,
        })
    }
}

/// The C0 control percent-encode set and the sets built on it.
const C0: &str = "";
const FRAGMENT: &str = " \"<>`";
const QUERY: &str = " \"#<>";
const SPECIAL_QUERY: &str = " \"#<>'";
const PATH: &str = " \"#<>?`{}";
const USERINFO: &str = " \"#<>?`{}/:;=@[\\]^|";

/// Percent-encodes the C0 controls, everything above `~`, and the characters of `set`.
fn encode(text: &str, set: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !(' '..='~').contains(&c) || set.contains(c) {
            let mut buffer = [0u8; 4];
            for byte in c.encode_utf8(&mut buffer).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `host[:port]`, the colon of a bracketed IPv6 address not counted.
fn split_port(hostport: &str) -> Option<(&str, &str)> {
    if hostport.starts_with('[') {
        let close = hostport.find(']')?;
        let rest = &hostport[close + 1..];
        return match rest.strip_prefix(':') {
            Some(port) => Some((&hostport[..=close], port)),
            None if rest.is_empty() => Some((hostport, "")),
            None => None,
        };
    }
    Some(match hostport.find(':') {
        Some(at) => (&hostport[..at], &hostport[at + 1..]),
        None => (hostport, ""),
    })
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[at + 1]), hex(bytes[at + 2])) {
                out.push((high * 16 + low) as u8);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    out
}

const FORBIDDEN_HOST: &str = "\0\t\n\r #/:<>?@[\\]^|";

fn opaque_host(text: &str) -> Option<String> {
    if text.starts_with('[') {
        return ipv6(text.strip_prefix('[')?.strip_suffix(']')?);
    }
    if text.chars().any(|c| FORBIDDEN_HOST.contains(c)) {
        return None;
    }
    Some(encode(text, C0))
}

fn parse_host(text: &str) -> Option<String> {
    if text.starts_with('[') {
        return ipv6(text.strip_prefix('[')?.strip_suffix(']')?);
    }
    let decoded = String::from_utf8_lossy(&percent_decode(text)).into_owned();
    let ascii = domain_to_ascii(&decoded)?;
    if ascii.is_empty()
        || ascii
            .chars()
            .any(|c| FORBIDDEN_HOST.contains(c) || c < ' ' || c == '%' || c == '\u{7f}')
    {
        return None;
    }
    if ends_in_number(&ascii) {
        return ipv4(&ascii);
    }
    Some(ascii)
}

/// Lowercase, and Punycode for a label with letters outside ASCII.
fn domain_to_ascii(domain: &str) -> Option<String> {
    let lower = domain.to_lowercase();
    // the full stops UTS 46 maps to `.`
    let lower = lower.replace(['\u{3002}', '\u{ff0e}', '\u{ff61}'], ".");
    let labels: Option<Vec<String>> = lower
        .split('.')
        .map(|label| {
            if label.is_ascii() {
                Some(label.to_string())
            } else {
                punycode(label).map(|encoded| format!("xn--{encoded}"))
            }
        })
        .collect();
    Some(labels?.join("."))
}

/// RFC 3492 encoding of one label.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    let input: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let digit = |d: u32| -> char {
        if d < 26 {
            (b'a' + d as u8) as char
        } else {
            (b'0' + (d - 26) as u8) as char
        }
    };
    let adapt = |mut delta: u32, points: u32, first: bool| -> u32 {
        delta = if first { delta / 700 } else { delta / 2 };
        delta += delta / points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) / 2 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + (BASE - TMIN + 1) * delta / (delta + 38)
    };
    let mut output: String = input
        .iter()
        .filter(|c| **c < 0x80)
        .map(|c| char::from_u32(*c).unwrap_or('?'))
        .collect();
    let basic = output.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        output.push('-');
    }
    let (mut n, mut delta, mut bias) = (0x80u32, 0u32, 72u32);
    while (handled as usize) < input.len() {
        let m = *input.iter().filter(|c| **c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for c in &input {
            if *c < n {
                delta = delta.checked_add(1)?;
            }
            if *c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    output.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                output.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(output)
}

fn ends_in_number(host: &str) -> bool {
    let mut labels: Vec<&str> = host.split('.').collect();
    if labels.last() == Some(&"") {
        if labels.len() == 1 {
            return false;
        }
        labels.pop();
    }
    let last = labels.last().copied().unwrap_or_default();
    if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    last.strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn ipv4_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) =
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            (hex, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
    if digits.is_empty() {
        return Some(0);
    }
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    // a number past 2^32 fails the range check below either way
    Some(u64::from_str_radix(digits, radix).unwrap_or(u64::MAX))
}

fn ipv4(host: &str) -> Option<String> {
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.last() == Some(&"") && parts.len() > 1 {
        parts.pop();
    }
    if parts.len() > 4 {
        return None;
    }
    let numbers: Vec<u64> = parts
        .iter()
        .map(|part| ipv4_number(part))
        .collect::<Option<_>>()?;
    let (last, rest) = numbers.split_last()?;
    if rest.iter().any(|n| *n > 255) || *last >= 256u64.pow(5 - numbers.len() as u32) {
        return None;
    }
    let mut address = *last;
    for (at, n) in rest.iter().enumerate() {
        address += n * 256u64.pow(3 - at as u32);
    }
    Some(
        (0..4)
            .rev()
            .map(|at| ((address >> (8 * at)) & 255).to_string())
            .collect::<Vec<String>>()
            .join("."),
    )
}

fn ipv6(text: &str) -> Option<String> {
    let pieces = text.parse::<Ipv6Addr>().ok()?.segments();
    // the first longest run of two or more zero pieces becomes `::`
    let (mut best, mut best_len, mut at) = (None, 1, 0);
    while at < 8 {
        if pieces[at] == 0 {
            let start = at;
            while at < 8 && pieces[at] == 0 {
                at += 1;
            }
            if at - start > best_len {
                best = Some(start);
                best_len = at - start;
            }
        } else {
            at += 1;
        }
    }
    let mut out = String::from("[");
    let mut at = 0;
    while at < 8 {
        if Some(at) == best {
            out.push_str(if at == 0 { "::" } else { ":" });
            at += best_len;
            continue;
        }
        out.push_str(&format!("{:x}", pieces[at]));
        if at < 7 {
            out.push(':');
        }
        at += 1;
    }
    out.push(']');
    Some(out)
}

/// The path of a URL with an authority: `\` is `/` in a special URL, dot segments go, the rest is encoded.
fn normalize_path(path: &str, special: bool) -> String {
    let path = if special {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    if path.is_empty() {
        return if special {
            "/".to_string()
        } else {
            String::new()
        };
    }
    let segments: Vec<&str> = path.strip_prefix('/').unwrap_or(&path).split('/').collect();
    let mut out: Vec<String> = Vec::new();
    let last = segments.len() - 1;
    for (at, segment) in segments.iter().enumerate() {
        let lower = segment.to_ascii_lowercase();
        let single = matches!(lower.as_str(), "." | "%2e");
        let double = matches!(lower.as_str(), ".." | ".%2e" | "%2e." | "%2e%2e");
        if double {
            out.pop();
            if at == last {
                out.push(String::new());
            }
        } else if single {
            if at == last {
                out.push(String::new());
            }
        } else {
            out.push(encode(segment, PATH));
        }
    }
    format!("/{}", out.join("/"))
}

#[cfg(test)]
mod tests {
    use super::Url;

    #[test]
    fn parses_urls_as_node_does() {
        let href = |input: &str| Url::parse(input).map(|url| url.href);
        for (input, expected) in [
            (
                "https://Example.COM:443/a/../b/",
                Some("https://example.com/b/"),
            ),
            ("http://x/a b?c d#e f", Some("http://x/a%20b?c%20d#e%20f")),
            ("https://x", Some("https://x/")),
            ("https://127.1:8080/", Some("https://127.0.0.1:8080/")),
            ("https://0x7f.1/", Some("https://127.0.0.1/")),
            ("https://[::1]/p", Some("https://[::1]/p")),
            ("https:\\\\x\\y", Some("https://x/y")),
            ("https://bücher.de/", Some("https://xn--bcher-kva.de/")),
            ("https://a b/", None),
            ("https://x:99999/", None),
            ("https://256.1.1.1/", None),
            ("https:///", None),
            ("not a url", None),
            ("ftp://x/", Some("ftp://x/")),
            ("mailto:a@b", Some("mailto:a@b")),
            ("http://x/%2e/a/.%2E/b", Some("http://x/b")),
            ("https://x/ä?ä#ä", Some("https://x/%C3%A4?%C3%A4#%C3%A4")),
            ("HTTP://x:080/", Some("http://x/")),
        ] {
            assert_eq!(href(input).as_deref(), expected, "{input}");
        }
        let url = Url::parse("https://u:p@x/?#").expect("a URL");
        assert_eq!(
            (url.username.as_str(), url.search(), url.hash()),
            ("u", String::new(), String::new())
        );
    }
}
