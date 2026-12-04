//! Port of `packages/cli/src/server.ts`.
//!
//! `xpl view`: a local HTTP server for the viewer (ARCHITECTURE.md §5).
//!
//!   GET  /                    the viewer HTML with the bundle injected (`server: { api: "/api" }`,
//!                             `files` = the files the explainer references; others are fetched lazily)
//!   GET  /api/guides          shared local catalog; ?id=<key> returns a bounded read-only snapshot
//!   GET  /api/bundle          the same bundle as JSON
//!   GET  /api/live            `xpl live` only: its status (`LiveStatus`); 404 otherwise
//!   GET  /api/export          current complete export snapshot with its readiness report
//!   GET  /api/explainer       the explainer alone, with an ETag; 304 when If-None-Match still matches (the
//!                             viewer polls it, so changes made by `xpl apply` show up without a reload)
//!   GET  /api/file?path=      text of one indexed file (text/plain); 400 for a malformed path,
//!                             404 for anything that is not in the index
//!   GET  /api/base-file?path= the code before the change of one changed file (text/plain): only for the
//!                             modified, renamed and deleted files of the explainer's change record (`path` is
//!                             `ChangedFile.path`); 400 for a malformed path, 404 for anything else
//!   PUT  /api/edits          { version, edits }, bounded user text/evidence/graph and conditional inverses; 409 on
//!                             conflicts.
//!   PUT  /api/review         { review: record | null }, applied as actor "user"; fingerprint checked at write.
//!   PUT  /api/views/<id>      a view patch, applied as actor "user", written to disk; 200 with the
//!                             updated view, 400 with { error, issues } when rejected
//!   PUT  /api/tours/<id>      the same for a tour: { title?, steps? } (both for a new tour), applied as
//!                             actor "user"; 200 with the updated tour
//!   GET  /api/requests        durable feedback, outcomes and context warnings for this explainer
//!   POST /api/requests        a snapshot-bound FeedbackRequest, merged by its stable request ID;
//!                             legacy element-only input is stored as outdated, without invented context
//!   GET/POST /api/jobs        managed-service history / snapshot-bound selection (runner required)
//!   GET/POST /api/answers     frozen question jobs; history also lives in portable feedback
//!   GET /api/jobs/<UUID>      one job for this guide; results remain proposals
//!   GET/POST /api/jobs/<UUID>/review; POST .../accept   guarded #30 decisions and outcome recovery
//!   POST /api/jobs/<UUID>/<cancel|supersede|retry>   durable fenced lifecycle actions
//!
//! Both the bundle and /api/explainer carry the explainer with its anchors re-resolved against the index and the
//! working tree (`fresh_anchors`, as `xpl bundle` does), never the stale `resolved` cache of the file.
//!
//! The server keeps no explainer state: every request re-reads the explainer from disk, so edits made by
//! `xpl apply` while the viewer is open show up on the next fetch, and viewer edits never overwrite them.
//! It binds to 127.0.0.1 by default. Against DNS rebinding and cross-site writes it checks the Host
//! header (loopback binds), and requires an application/json body and a same-origin Origin for PUT/POST.
//!
//! Rust: `node:http` is replaced by `std::net` and the small HTTP/1.1 reader and writer at the end of this file,
//! which answer with the status lines and headers Node writes (`Date`, `Connection: keep-alive`, `Keep-Alive:
//! timeout=5`), so a client cannot tell the two apart. A connection is a thread; `serial` is a mutex. The WHATWG
//! `URL` parsing the routes rely on (dot segments, percent-encoding, `searchParams`) is reproduced for the
//! request targets an HTTP client sends. `fetch` at the end is the client `xpl service` uses.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use xpl_core::util::{json_stringify, json_stringify_pretty_map, set_field, JsonMap};
use xpl_core::{
    apply_patch, apply_user_edits, artifact_identity, base_file_of, base_path_of,
    base_version_files, check_readiness, duplicate_request, feedback_context_reason, inject_bundle,
    parse_feedback_request, Actor, ApplyOptions, IndexModel, IssueSeverity, LiveStatus,
    ReadinessOptions, ReadinessScope, SerializeOptions, UserEditFailure, BUNDLE_SCHEMA,
};

use crate::attention::watch_attention;
use crate::bundle_data::{
    collect_base_files, collect_files, fresh_anchors, make_bundle, BundleParts, CollectOptions,
    FilesChoice,
};
use crate::context::RepoEnv;
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, display_path, realpath, with_repository_lock};
use crate::guide_library::{
    guide_snapshot, local_guide_catalog, SnapshotOptions, LIBRARY_MAX_BYTES,
};
use crate::jobs::{JobReview, RepositoryJobs};
use crate::node_path::join;
use crate::repo::{
    choose_index_file, explainer_name, load_index_file, load_repository_guides,
    read_explainer_file, staleness_of, ChooseOptions, LoadedExplainer, WorkingTree,
};
use crate::requests::{append_request, import_requests, read_requests};
use crate::watch_control::{WatchAction, WatchControl};

/// Managed lifecycle control. The token and stop callback never enter a viewer bundle.
#[derive(Clone)]
pub struct ServiceControl {
    pub token: String,
    pub instance_id: String,
    pub root: String,
    /// `none` or `claude`.
    pub backend: String,
    pub jobs: Option<Arc<RepositoryJobs>>,
    pub watch: Option<Arc<WatchControl>>,
    pub stop: Arc<dyn Fn() + Send + Sync>,
}

/// `xpl live`: its status (`GET /api/live`); the bundle's mode is then `live`.
pub type LiveStatusFn = Arc<dyn Fn() -> LiveStatus + Send + Sync>;

pub struct ViewServerOptions {
    pub env: RepoEnv,
    /// Absolute path of the explainer being viewed.
    pub explainer_path: String,
    pub host: String,
    /// 0 picks a free port.
    pub port: i64,
    /// Viewer HTML, read per request so a rebuilt viewer shows up on reload.
    pub viewer_html: Arc<dyn Fn() -> CliResult<String> + Send + Sync>,
    pub control: Option<ServiceControl>,
    pub live: Option<LiveStatusFn>,
}

/// The running server of `xpl view`.
pub struct ViewServer {
    pub url: String,
    pub host: String,
    pub port: u16,
    pub explainer_path: String,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for ViewServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewServer")
            .field("url", &self.url)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("explainer_path", &self.explainer_path)
            .finish()
    }
}

impl ViewServer {
    /// `close()`: drop every connection, stop listening, and wait for the edit that is being written.
    pub fn close(&self) {
        let shared = &self.shared;
        shared.closed.store(true, Ordering::SeqCst);
        for (_, stream) in shared
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(accept) = shared
            .accept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = accept.join();
        }
        // `await queue`
        drop(shared.serial.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// What the accept loop and the connections share.
struct Shared {
    closed: AtomicBool,
    connections: Mutex<Vec<(u64, TcpStream)>>,
    accept: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// View edits and request appends run one at a time: each is a read-modify-write of a file.
    serial: Mutex<()>,
}

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const API: &str = "/api";

/// An error with an HTTP status (`HttpError`), or anything else a handler throws.
enum Failure {
    Http {
        status: u16,
        message: String,
        extra: JsonMap,
    },
    Thrown(CliError),
}

impl From<CliError> for Failure {
    fn from(error: CliError) -> Failure {
        Failure::Thrown(error)
    }
}

impl From<xpl_core::Error> for Failure {
    fn from(error: xpl_core::Error) -> Failure {
        Failure::Thrown(error.into())
    }
}

impl From<crate::fsutil::FsError> for Failure {
    fn from(error: crate::fsutil::FsError) -> Failure {
        Failure::Thrown(error.into())
    }
}

fn http(status: u16, message: impl Into<String>) -> Failure {
    Failure::Http {
        status,
        message: message.into(),
        extra: JsonMap::new(),
    }
}

fn http_extra(status: u16, message: impl Into<String>, extra: JsonMap) -> Failure {
    Failure::Http {
        status,
        message: message.into(),
        extra,
    }
}

type Handled<T = ()> = Result<T, Failure>;

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn is_loopback(host: &str) -> bool {
    static LOOPBACK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^127\.(?-u:\d)+\.(?-u:\d)+\.(?-u:\d)+$").expect("a valid pattern")
    });
    host == "localhost" || host == "::1" || LOOPBACK.is_match(host)
}

/// A path from `?path=` that could only be a repo-relative POSIX path.
fn well_formed_path(path: &str) -> bool {
    !path.is_empty()
        && xpl_core::util::utf16_len(path) < 4096
        && !path.contains('\0')
        && !path.contains('\\')
        && !path.starts_with('/')
        && !path
            .split('/')
            .any(|segment| segment == ".." || segment == ".")
}

/// What a request needs, read fresh: the explainer, its index, the working tree.
struct State {
    loaded: LoadedExplainer,
    repo: RepositoryIndex,
}

struct RepositoryIndex {
    tree: WorkingTree,
    index_file: String,
    model: Arc<IndexModel>,
}

/// The parts of the server every request reads.
struct Server {
    options: ViewServerOptions,
    root: String,
    attachment: JsonMap,
    allowed_hosts: Option<Vec<String>>,
    shared: Arc<Shared>,
}

impl Server {
    fn env(&self) -> &RepoEnv {
        &self.options.env
    }

    fn check_service_paths(&self, paths: &[&str]) -> Handled {
        let Some(control) = &self.options.control else {
            return Ok(());
        };
        for path in paths {
            if !realpath(path)?.starts_with(&format!("{}/", control.root)) {
                return Err(http(403, "service artifact path leaves its repository"));
            }
        }
        Ok(())
    }

    fn check_request_store(&self) -> Handled {
        let root = &self.env().root;
        self.check_service_paths(&[&join(&[root, ".explainer"])])?;
        let path = join(&[root, ".explainer", "requests.json"]);
        if std::path::Path::new(&path).exists() {
            self.check_service_paths(&[&path])?;
        }
        Ok(())
    }

    fn load_state(&self) -> Handled<State> {
        let explainer_path = &self.options.explainer_path;
        self.check_service_paths(&[explainer_path])?;
        let explainer = read_explainer_file(explainer_path)?;
        let loaded = LoadedExplainer {
            abs: explainer_path.clone(),
            rel: display_path(&self.env().root, explainer_path),
            name: explainer_name(explainer_path),
            explainer,
        };
        Ok(State {
            loaded,
            repo: self.load_repository_index()?,
        })
    }

    /// Watch inventory and controls survive a missing or unreadable attached guide.
    fn load_repository_index(&self) -> Handled<RepositoryIndex> {
        let env = self.env();
        let tree = WorkingTree::new(&env.root);
        // A live workspace follows a newly generated index; an explicit --index still wins.
        let index_file = choose_index_file(
            env,
            &tree,
            ChooseOptions {
                explainer: None,
                skip_explainer_index: true,
            },
        )?;
        self.check_service_paths(&[&index_file])?;
        let model = load_index_file(&index_file)?;
        Ok(RepositoryIndex {
            tree,
            index_file,
            model,
        })
    }

    /// The explainer with its anchors re-resolved against the index and the working tree, as `xpl bundle` does.
    fn fresh_explainer(&self, state: &State) -> Handled<xpl_core::Explainer> {
        Ok(fresh_anchors(
            &state.loaded.explainer,
            &state.repo.model,
            &state.repo.tree.texts,
        )?
        .0)
    }

    /// Cheap cache identity for indexed source and the index, even for files without stored anchors.
    fn source_fingerprint(&self, state: &State) -> String {
        let root = &self.env().root;
        let mut hash = Sha1::new();
        let mut paths: Vec<String> = vec![state.repo.index_file.clone(), root.clone()];
        if self.options.control.is_some() {
            paths.push(join(&[root, ".explainer/service/watch.json"]));
        }
        let model = &state.repo.model;
        paths.extend(model.directories().iter().map(|dir| join(&[root, dir])));
        paths.extend(
            model
                .index()
                .files
                .iter()
                .map(|file| join(&[root, &file.path])),
        );
        for path in &paths {
            hash.update(path.as_bytes());
            match std::fs::metadata(path) {
                Ok(stat) => {
                    use std::os::unix::fs::MetadataExt;
                    let ns =
                        |sec: i64, nsec: i64| i128::from(sec) * 1_000_000_000 + i128::from(nsec);
                    hash.update(
                        format!(
                            "{}:{}:{}:{}",
                            ns(stat.mtime(), stat.mtime_nsec()),
                            ns(stat.ctime(), stat.ctime_nsec()),
                            stat.size(),
                            stat.ino()
                        )
                        .as_bytes(),
                    );
                }
                Err(_) => hash.update(b"missing"),
            }
            hash.update(b"\0");
        }
        hex(&hash.finalize())
    }

    fn bundle_of(&self, for_export: bool) -> Handled<JsonMap> {
        let env = self.env();
        let state = self.load_state()?;
        let explainer = self.fresh_explainer(&state)?;
        let (model, texts) = (&state.repo.model, &state.repo.tree.texts);
        let collected = collect_files(&CollectOptions {
            choice: Some(FilesChoice::Referenced),
            // the viewer fetches what is not here on demand, so what lies behind a stub can wait for its click
            measure: false,
            stubs: for_export,
            ..CollectOptions::new(&env.root, model, texts, &explainer)
        })?;
        // the code before the change: only of the changed files the page can show (an excluded page can be MBs)
        let base = collect_base_files(&explainer, model, texts);
        let stale = staleness_of(
            env,
            &state.repo.tree,
            model.index(),
            &state.repo.index_file,
            Some(&state.loaded),
        )?;
        let made = make_bundle(BundleParts {
            explainer: explainer.clone(),
            index: serde_json::to_value(model.index()).unwrap_or(Value::Null),
            files: collected.files,
            base_files: base.map(|base| base.files),
            mode: Some(
                if self.options.live.is_some() {
                    "live"
                } else {
                    "explore"
                }
                .to_string(),
            ),
            tour: None,
            server: Some(
                json!({ "api": API, "attachment": Value::Object(self.attachment.clone()) }),
            ),
        });
        let mut bundle = JsonMap::new();
        bundle.insert(
            "guideId".to_string(),
            Value::String(state.loaded.name.clone()),
        );
        for (key, value) in made {
            set_field(&mut bundle, &key, value);
        }
        if let Some(stale) = &stale {
            set_field(
                &mut bundle,
                "sourceWarning",
                Value::String(stale.message.clone()),
            );
        }
        if for_export {
            let report = check_readiness(
                &explainer,
                model,
                texts,
                &ReadinessOptions {
                    source_warning: stale.as_ref().map(|stale| stale.message.clone()),
                    ..ReadinessOptions::new(ReadinessScope::Workspace)
                },
            )?;
            set_field(
                &mut bundle,
                "exportInfo",
                json!({
                    "status": if report.ready { "ready" } else { "draft" },
                    "report": serde_json::to_value(&report).unwrap_or(Value::Null),
                }),
            );
        }
        Ok(bundle)
    }

    fn preview_of(&self, id: &str) -> Handled<JsonMap> {
        let env = self.env();
        let entry = load_repository_guides(env)?
            .into_iter()
            .find(|entry| entry.name == id);
        let Some(entry) = entry else {
            return Err(http(404, "Guide not found in this repository."));
        };
        let loaded = match entry.loaded {
            Ok(loaded) => loaded,
            Err(error) => return Err(http(422, error)),
        };
        let snapshot = guide_snapshot(
            env,
            &loaded,
            &SnapshotOptions {
                draft: true,
                ..SnapshotOptions::default()
            },
        )?;
        if xpl_core::util::json_stringify(&Value::Object(snapshot.clone())).len()
            > LIBRARY_MAX_BYTES
        {
            return Err(http(
                413,
                "Guide exceeds the 20 MiB preview limit. Export it locally with xpl bundle.",
            ));
        }
        let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
        let mut preview = JsonMap::new();
        preview.insert("schema".to_string(), Value::from(BUNDLE_SCHEMA));
        for (key, value) in snapshot {
            set_field(&mut preview, &key, value);
        }
        set_field(
            &mut preview,
            "readOnlyGuide",
            json!({
                "stopCommand": format!("xpl service stop --root {}", quote(&self.root)),
                "command": format!(
                    "xpl service start {} --root {}",
                    quote(&loaded.rel),
                    quote(&self.root)
                ),
            }),
        );
        Ok(preview)
    }

    /// `serial(job)`.
    fn serial<T>(&self, job: impl FnOnce() -> Handled<T>) -> Handled<T> {
        let _queue = self.shared.serial.lock().unwrap_or_else(|e| e.into_inner());
        job()
    }

    fn handle(&self, req: &mut Request, res: &mut Response) -> Handled {
        let env = self.env();
        let method = req.method.clone();
        if let Some(allowed) = &self.allowed_hosts {
            let host = req.header("host").unwrap_or_default();
            if !allowed.contains(&host.to_lowercase()) {
                return Err(http(403, format!("unexpected Host header \"{host}\"")));
            }
        }
        let Some(url) = RequestUrl::parse(&req.target) else {
            return Err(http(400, "malformed request URL"));
        };
        let pathname = url.pathname.as_str();
        let header_attachment = req.header("x-xpl-attachment");
        let expected: Option<String> = header_attachment
            .clone()
            .or_else(|| url.search_param("attachment"));
        let mut context: Option<Value> = None;
        if let Some(expected) = &expected {
            let text = if header_attachment.as_deref().is_some_and(|h| !h.is_empty()) {
                decode_uri_component(expected)
            } else {
                Some(expected.clone())
            };
            let parsed = text.and_then(|text| serde_json::from_str::<Value>(&text).ok());
            let Some(parsed) = parsed else {
                return Err(http(400, "Invalid service attachment."));
            };
            let field = |name: &str| parsed.get(name).cloned();
            if field("root") != self.attachment.get("root").cloned()
                || field("guide") != self.attachment.get("guide").cloned()
            {
                return Err(http(
                    409,
                    "This address serves a different repository or guide. Open that service's own URL.",
                ));
            }
            context = Some(parsed);
        }
        let allow = |methods: &[&str]| -> Handled {
            if !methods.contains(&method.as_str()) {
                let mut extra = JsonMap::new();
                extra.insert("allow".to_string(), Value::from(methods.join(", ")));
                return Err(http_extra(
                    405,
                    format!("{method} is not allowed here (use {})", methods.join(", ")),
                    extra,
                ));
            }
            Ok(())
        };

        if let Some(control) = &self.options.control {
            if pathname == format!("{API}/service") || pathname == format!("{API}/service/stop") {
                if req.header("authorization").as_deref()
                    != Some(format!("Bearer {}", control.token).as_str())
                {
                    return Err(http(403, "service ownership token required"));
                }
                allow(&[if pathname.ends_with("/stop") {
                    "POST"
                } else {
                    "GET"
                }])?;
                if method == "POST" {
                    req.read_json_body()?;
                    res.on_finish = Some(control.stop.clone());
                }
                res.send_json(
                    req,
                    200,
                    &json!({ "instanceId": control.instance_id, "root": control.root }),
                );
                return Ok(());
            }
        }

        self.check_service_paths(&[&join(&[&env.root, ".explainer"])])?;

        if pathname == format!("{API}/watch") {
            let Some(control) = &self.options.control else {
                return Err(http(
                    404,
                    "watch controls require a managed repository service",
                ));
            };
            allow(&["GET", "POST"])?;
            if method == "POST" {
                let body = req.read_json_body()?;
                let action = xpl_core::util::js_string(body.get("action"));
                if body
                    .keys()
                    .any(|key| key != "action" && key != "instanceId")
                    || !["pause", "resume", "stop"].contains(&action.as_str())
                {
                    return Err(http(400, "watch action must be pause, resume or stop"));
                }
                if req.header("authorization").as_deref()
                    != Some(format!("Bearer {}", control.token).as_str())
                {
                    if expected.is_none() {
                        return Err(http(403, "managed attachment required for watch controls"));
                    }
                    if body.get("instanceId") != Some(&Value::String(control.instance_id.clone())) {
                        return Err(http(
                            409,
                            "Service instance changed. Refresh attention before controlling it.",
                        ));
                    }
                }
                if action == "stop" {
                    res.on_finish = Some(control.stop.clone());
                    res.send_json(
                        req,
                        200,
                        &json!({ "stopping": true, "instanceId": control.instance_id }),
                    );
                    return Ok(());
                }
                let Some(watch) = &control.watch else {
                    return Err(http(409, "watching is not enabled; restart with --watch"));
                };
                let action = if action == "pause" {
                    WatchAction::Pause
                } else {
                    WatchAction::Resume
                };
                self.serial(|| Ok(watch.change(action)?))?;
            }
            let state = self.load_repository_index()?;
            let attention = watch_attention(
                env,
                &state.model,
                &state.tree.texts,
                control.watch.is_some(),
                &control.instance_id,
                &xpl_core::util::js_string(self.attachment.get("guide")),
            )?;
            res.send_json(
                req,
                200,
                &serde_json::to_value(&attention).unwrap_or(Value::Null),
            );
            return Ok(());
        }

        let answering = pathname == format!("{API}/answers")
            || pathname.starts_with(&format!("{API}/answers/"));
        if answering
            || pathname == format!("{API}/jobs")
            || pathname.starts_with(&format!("{API}/jobs/"))
        {
            let Some(jobs) = self.options.control.as_ref().and_then(|c| c.jobs.clone()) else {
                return Err(http(404, "jobs require a managed repository service"));
            };
            let name = xpl_core::util::js_string(self.attachment.get("guide"));
            let prefix = format!("{API}/{}", if answering { "answers" } else { "jobs" });
            let parts: Vec<String> = pathname[prefix.len()..]
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect();
            let result = self.handle_jobs(req, res, &url, &jobs, &name, &parts, answering, &allow);
            return match result {
                Err(Failure::Thrown(error)) if error.is_cli() => {
                    let status = match error.extra.get("status") {
                        None | Some(Value::Null) => 400,
                        Some(status) => status.as_f64().map_or(400, |n| n as u16),
                    };
                    Err(http(status, error.message.clone()))
                }
                other => other,
            };
        }
        if pathname == "/" || pathname == "/index.html" {
            allow(&["GET", "HEAD"])?;
            let guide = url.search_param("guide");
            let html = (self.options.viewer_html)()?;
            let bundle = match guide {
                Some(guide)
                    if !guide.is_empty()
                        && guide != explainer_name(&self.options.explainer_path) =>
                {
                    self.preview_of(&guide)?
                }
                _ => self.bundle_of(false)?,
            };
            let html = inject_bundle(&html, &bundle, &SerializeOptions::default())?;
            res.send(req, 200, &html, "text/html; charset=utf-8", &[]);
            return Ok(());
        }
        if pathname == format!("{API}/export") {
            allow(&["GET", "HEAD"])?;
            res.send_json(req, 200, &Value::Object(self.bundle_of(true)?));
            return Ok(());
        }
        if pathname == format!("{API}/guides") {
            allow(&["GET", "HEAD"])?;
            let value = match url.search_param("id") {
                None => serde_json::to_value(local_guide_catalog(env)?).unwrap_or(Value::Null),
                Some(id) => Value::Object(self.preview_of(&id)?),
            };
            res.send_json(req, 200, &value);
            return Ok(());
        }
        if pathname == format!("{API}/live") {
            let Some(live) = &self.options.live else {
                return Err(http(404, "live status requires `xpl live`"));
            };
            allow(&["GET", "HEAD"])?;
            res.send_json(
                req,
                200,
                &serde_json::to_value(live()).unwrap_or(Value::Null),
            );
            return Ok(());
        }
        if pathname == format!("{API}/bundle") {
            allow(&["GET", "HEAD"])?;
            res.send_json(req, 200, &Value::Object(self.bundle_of(false)?));
            return Ok(());
        }
        if pathname == format!("{API}/explainer") {
            allow(&["GET", "HEAD"])?;
            let state = self.load_state()?;
            let fresh = self.fresh_explainer(&state)?;
            let text = json_stringify_pretty_map(&fresh.0);
            let mut hash = Sha1::new();
            hash.update(text.as_bytes());
            hash.update(self.source_fingerprint(&state).as_bytes());
            if let Some(Value::String(id)) = self.attachment.get("instanceId") {
                hash.update(id.as_bytes());
            }
            let etag = format!("\"{}\"", hex(&hash.finalize()));
            if req.header("if-none-match").as_deref() == Some(etag.as_str()) {
                res.write_head(
                    req,
                    304,
                    &[("ETag", etag.as_str()), ("Cache-Control", "no-store")],
                    None,
                );
                return Ok(());
            }
            // what the page shows: the anchors re-resolved, like the bundle (a stale cache would undo that)
            res.send(
                req,
                200,
                &text,
                "application/json; charset=utf-8",
                &[("ETag", &etag)],
            );
            return Ok(());
        }
        if pathname == format!("{API}/file") {
            allow(&["GET", "HEAD"])?;
            let path = url
                .search_param("path")
                .filter(|path| well_formed_path(path));
            let Some(path) = path else {
                return Err(http(
                    400,
                    "need ?path=<repo-relative path of an indexed file> (no absolute paths, no .. segments)",
                ));
            };
            let state = self.load_state()?;
            if !state.repo.model.has_file(&path) {
                let mut extra = JsonMap::new();
                extra.insert(
                    "suggestions".to_string(),
                    Value::from(state.repo.model.suggest_files(&path, 5)),
                );
                return Err(http_extra(
                    404,
                    format!("{path} is not in the index"),
                    extra,
                ));
            }
            let Some(text) = state.repo.tree.texts.text(&path) else {
                return Err(http(
                    404,
                    format!("{path} cannot be read from the working tree"),
                ));
            };
            res.send(req, 200, text.as_str(), "text/plain; charset=utf-8", &[]);
            return Ok(());
        }
        if pathname == format!("{API}/base-file") {
            allow(&["GET", "HEAD"])?;
            let path = url
                .search_param("path")
                .filter(|path| well_formed_path(path));
            let Some(path) = path else {
                return Err(http(
                    400,
                    "need ?path=<repo-relative path of a changed file> (no absolute paths, no .. segments)",
                ));
            };
            let state = self.load_state()?;
            let Some(change) = state.loaded.explainer.0.get("change") else {
                return Err(http(
                    404,
                    "the guide records no change, so there is no code before it",
                ));
            };
            let changed = base_file_of(Some(change), &path).filter(|changed| {
                changed.get("path").and_then(Value::as_str) == Some(path.as_str())
            });
            let Some(changed) = changed else {
                let mut extra = JsonMap::new();
                extra.insert(
                    "files".to_string(),
                    Value::Array(
                        base_version_files(Some(change))
                            .iter()
                            .map(|file| file.get("path").cloned().unwrap_or(Value::Null))
                            .collect(),
                    ),
                );
                return Err(http_extra(
                    404,
                    format!("{path} has no code before the change"),
                    extra,
                ));
            };
            let base = xpl_core::util::js_string(change.get("base"));
            let Some(text) = state.repo.tree.texts.text_at(&base, base_path_of(changed)) else {
                return Err(http(
                    404,
                    format!("{path} cannot be read at the base commit (git show failed)"),
                ));
            };
            res.send(req, 200, text.as_str(), "text/plain; charset=utf-8", &[]);
            return Ok(());
        }
        if pathname == format!("{API}/edits") {
            allow(&["PUT"])?;
            if header_attachment.is_none() {
                return Err(http(
                    400,
                    "Expected a live repository and guide attachment.",
                ));
            }
            let context_ok = context.as_ref().is_some_and(|context| {
                context.get("root").is_some_and(Value::is_string)
                    && context.get("guide").is_some_and(Value::is_string)
            });
            if !context_ok {
                return Err(http(400, "Invalid service attachment."));
            }
            let body = req.read_json_body()?;
            let mut keys: Vec<&String> = body.keys().collect();
            keys.sort_by(|a, b| xpl_core::util::cmp(a, b));
            let keys: Vec<&str> = keys.iter().map(|key| key.as_str()).collect();
            if keys.join(",") != "edits,version" || !body.get("version").is_some_and(is_record) {
                return Err(http(400, "Expected only version and bounded edits."));
            }
            let expected_version = body.get("version").cloned().unwrap_or(Value::Null);
            let edits = body.get("edits").cloned().unwrap_or(Value::Null);
            let saved = self.serial(|| {
                self.with_repository_lock(|| {
                    let state = self.load_state()?;
                    let current = self.fresh_explainer(&state)?;
                    let version = artifact_identity(&current, state.repo.model.index());
                    if expected_version.get("explainerHash")
                        != Some(&Value::String(version.explainer_hash.clone()))
                        || expected_version.get("sourceHash")
                            != Some(&Value::String(version.source_hash.clone()))
                    {
                        return Err(http(
                            409,
                            "This explanation changed since you inspected it. Reload and inspect it before saving.",
                        ));
                    }
                    match apply_user_edits(
                        &current,
                        &edits,
                        &state.repo.model,
                        &state.repo.tree.texts,
                    ) {
                        Ok(result) => {
                            atomic_write(
                                &state.loaded.abs,
                                &format!("{}\n", json_stringify_pretty_map(&result.explainer.0)),
                            )?;
                            let version =
                                artifact_identity(&result.explainer, state.repo.model.index());
                            Ok(json!({
                                "explainer": Value::Object(result.explainer.0),
                                "inverse": result.inverse,
                                "version": serde_json::to_value(version).unwrap_or(Value::Null),
                            }))
                        }
                        Err(UserEditFailure::Edit(error)) => Err(http(
                            if error.conflict { 409 } else { 400 },
                            error.message,
                        )),
                        Err(UserEditFailure::Thrown(error)) => Err(error.into()),
                    }
                })
            })?;
            res.send_json(req, 200, &saved);
            return Ok(());
        }

        // Only review metadata enters this route; core checks the inspected fingerprint as a user patch.
        if pathname == format!("{API}/review") {
            allow(&["PUT"])?;
            let body = req.read_json_body()?;
            if !body.contains_key("review") || body.len() != 1 {
                return Err(http(400, "Expected only a review field (record or null)."));
            }
            let saved = self.serial(|| {
                self.with_repository_lock(|| {
                    let state = self.load_state()?;
                    let result = apply_patch(
                        &state.loaded.explainer,
                        &Value::Object(body.clone()),
                        &state.repo.model,
                        &state.repo.tree.texts,
                        &ApplyOptions { actor: Actor::User },
                    )?;
                    if !result.ok {
                        let first = result
                            .issues
                            .iter()
                            .find(|issue| issue.severity == IssueSeverity::Error)
                            .map_or("invalid".to_string(), |issue| issue.message.clone());
                        let mut extra = JsonMap::new();
                        extra.insert(
                            "issues".to_string(),
                            serde_json::to_value(&result.issues).unwrap_or(Value::Null),
                        );
                        return Err(http_extra(
                            400,
                            format!("Review patch rejected: {first}"),
                            extra,
                        ));
                    }
                    if !result.changed.is_empty() {
                        atomic_write(
                            &state.loaded.abs,
                            &format!("{}\n", json_stringify_pretty_map(&result.explainer.0)),
                        )?;
                    }
                    Ok(Value::Object(result.explainer.0))
                })
            })?;
            res.send_json(req, 200, &saved);
            return Ok(());
        }

        // PUT /api/views/<id> and PUT /api/tours/<id>: a patch of one view / tour, applied as the user.
        let record = if pathname.starts_with(&format!("{API}/views/")) {
            Some(("view", "views"))
        } else if pathname.starts_with(&format!("{API}/tours/")) {
            Some(("tour", "tours"))
        } else {
            None
        };
        if let Some((kind, collection)) = record {
            allow(&["PUT"])?;
            let raw = &pathname[format!("{API}/{collection}/").len()..];
            let Some(id) = decode_uri_component(raw) else {
                return Err(http(400, format!("malformed {kind} id in the URL")));
            };
            if id.is_empty() || xpl_core::util::utf16_len(&id) > 200 {
                return Err(http(400, format!("missing or too long {kind} id")));
            }
            let body = req.read_json_body()?;
            if let Some(given) = body.get("id") {
                if given != &Value::String(id.clone()) {
                    return Err(http(
                        400,
                        format!(
                            "the id in the body ({}) does not match {id}",
                            xpl_core::util::js_string(Some(given))
                        ),
                    ));
                }
            }
            let saved = self.serial(|| {
                self.with_repository_lock(|| {
                    let state = self.load_state()?;
                    let mut item = body.clone();
                    set_field(&mut item, "id", Value::String(id.clone()));
                    let mut patch = JsonMap::new();
                    patch.insert(
                        collection.to_string(),
                        Value::Array(vec![Value::Object(item)]),
                    );
                    let result = apply_patch(
                        &state.loaded.explainer,
                        &Value::Object(patch),
                        &state.repo.model,
                        &state.repo.tree.texts,
                        &ApplyOptions { actor: Actor::User },
                    )?;
                    if !result.ok {
                        let first = result
                            .issues
                            .iter()
                            .find(|issue| issue.severity == IssueSeverity::Error)
                            .map_or("invalid".to_string(), |issue| issue.message.clone());
                        let mut extra = JsonMap::new();
                        extra.insert(
                            "issues".to_string(),
                            serde_json::to_value(&result.issues).unwrap_or(Value::Null),
                        );
                        return Err(http_extra(
                            400,
                            format!("{kind} patch rejected: {first}"),
                            extra,
                        ));
                    }
                    if !result.changed.is_empty() {
                        atomic_write(
                            &state.loaded.abs,
                            &format!("{}\n", json_stringify_pretty_map(&result.explainer.0)),
                        )?;
                    }
                    // `.find(...)`: undefined, which `JSON.stringify` drops, when it is not there
                    Ok(xpl_core::util::arr(result.explainer.0.get(collection))
                        .iter()
                        .find(|item| item.get("id") == Some(&Value::String(id.clone())))
                        .cloned())
                })
            })?;
            match saved {
                Some(saved) => res.send_json(req, 200, &saved),
                // `JSON.stringify(undefined)` is undefined: Node sends no body and a length of 0
                None => res.send(req, 200, "", "application/json; charset=utf-8", &[]),
            }
            return Ok(());
        }
        if pathname == format!("{API}/requests") {
            allow(&["GET", "HEAD", "POST"])?;
            let name = explainer_name(&self.options.explainer_path);
            if method == "POST" {
                let body = req.read_json_body()?;
                if body.contains_key("context") || body.contains_key("outcome") {
                    let request = match parse_feedback_request(&Value::Object(body.clone())) {
                        Ok(request) => request,
                        Err(error) => return Err(http(400, error.message)),
                    };
                    if request
                        .explainer
                        .as_ref()
                        .is_some_and(|explainer| explainer != &name)
                    {
                        return Err(http(400, "feedback names a different guide"));
                    }
                    self.serial(|| {
                        Ok(import_requests(
                            &env.root,
                            std::slice::from_ref(&request),
                            true,
                        )?)
                    })?;
                    let state = self.load_state()?;
                    let fresh = self.fresh_explainer(&state)?;
                    let identity = artifact_identity(&fresh, state.repo.model.index());
                    let context_reason = match feedback_context_reason(&request, &identity) {
                        Some(reason) => Some(reason),
                        None => staleness_of(
                            env,
                            &state.repo.tree,
                            state.repo.model.index(),
                            &state.repo.index_file,
                            Some(&state.loaded),
                        )?
                        .map(|stale| stale.message),
                    };
                    self.check_request_store()?;
                    let saved = read_requests(&env.root).requests;
                    let stored = saved
                        .iter()
                        .find(|r| r.id == request.id)
                        .or_else(|| duplicate_request(&saved, &request));
                    let mut out = JsonMap::new();
                    out.insert("ok".to_string(), Value::Bool(true));
                    // `undefined` when neither is found: `JSON.stringify` leaves the key out
                    if let Some(stored) = stored {
                        out.insert(
                            "request".to_string(),
                            serde_json::to_value(stored).unwrap_or(Value::Null),
                        );
                    }
                    match context_reason {
                        Some(reason) => {
                            out.insert("contextStatus".to_string(), Value::from("outdated"));
                            out.insert("contextReason".to_string(), Value::from(reason));
                        }
                        None => {
                            out.insert("contextStatus".to_string(), Value::from("current"));
                        }
                    }
                    res.send_json(req, 201, &Value::Object(out));
                    return Ok(());
                }
                // Older local viewers have no snapshot contract. Preserve them as unbound legacy feedback.
                // { elementId, note? } (ARCHITECTURE.md §5), or what the viewer sends: { kind, id, view?, label? }.
                let element_id = match body.get("elementId") {
                    None | Some(Value::Null) => body.get("id"),
                    given => given,
                };
                let element_id = match element_id {
                    Some(Value::String(id))
                        if !id.is_empty() && xpl_core::util::utf16_len(id) <= 500 =>
                    {
                        id.clone()
                    }
                    _ => return Err(http(
                        400,
                        "elementId (or id) must be a non-empty string of at most 500 characters",
                    )),
                };
                let text = |field: &str, max: usize| -> Handled<Option<String>> {
                    match body.get(field) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(value)) if xpl_core::util::utf16_len(value) <= max => {
                            Ok(Some(value.clone()))
                        }
                        Some(_) => Err(http(
                            400,
                            format!("{field} must be a string of at most {max} characters"),
                        )),
                    }
                };
                let note = text("note", 5000)?;
                let kind = text("kind", 40)?.unwrap_or_else(|| "expand".to_string());
                if kind != "expand" && kind != "correct" && kind != "explain" {
                    return Err(http(400, "unknown feedback kind"));
                }
                let view = text("view", 200)?;
                let label = text("label", 500)?;
                let mut request = JsonMap::new();
                request.insert("elementId".to_string(), Value::from(element_id));
                if let Some(note) = note {
                    request.insert("note".to_string(), Value::from(note));
                }
                request.insert("kind".to_string(), Value::from(kind));
                if let Some(view) = view {
                    request.insert("view".to_string(), Value::from(view));
                }
                if let Some(label) = label {
                    request.insert("label".to_string(), Value::from(label));
                }
                request.insert("explainer".to_string(), Value::from(name));
                request.insert("context".to_string(), Value::Null);
                let check = || -> CliResult<()> {
                    self.check_request_store().map_err(|failure| match failure {
                        Failure::Thrown(error) => error,
                        // a 403 of the store check: thrown inside the store's transaction, it reaches the
                        // client as what it is
                        Failure::Http { message, .. } => {
                            CliError::new(message).extra("code", "REPOSITORY_ESCAPE")
                        }
                    })
                };
                let saved =
                    self.serial(|| Ok(append_request(&env.root, &request, Some(&check))?))?;
                let mut out = JsonMap::new();
                out.insert("ok".to_string(), Value::Bool(true));
                out.insert(
                    "request".to_string(),
                    serde_json::to_value(&saved.request).unwrap_or(Value::Null),
                );
                out.insert("pending".to_string(), Value::from(saved.pending));
                res.send_json(req, 201, &Value::Object(out));
                return Ok(());
            }
            self.check_request_store()?;
            let stored = read_requests(&env.root);
            if let Some(error) = stored.error {
                return Err(http(500, error));
            }
            let mine: Vec<&xpl_core::FeedbackRequest> = stored
                .requests
                .iter()
                .filter(|r| {
                    r.explainer
                        .as_ref()
                        .is_none_or(|explainer| explainer == &name)
                })
                .collect();
            let state = self.load_state()?;
            let fresh = self.fresh_explainer(&state)?;
            let current = artifact_identity(&fresh, state.repo.model.index());
            let stale = staleness_of(
                env,
                &state.repo.tree,
                state.repo.model.index(),
                &state.repo.index_file,
                Some(&state.loaded),
            )?;
            let requests: Vec<Value> = mine
                .iter()
                .map(|r| {
                    let reason = feedback_context_reason(r, &current)
                        .or_else(|| stale.as_ref().map(|stale| stale.message.clone()));
                    let mut value = match serde_json::to_value(r) {
                        Ok(Value::Object(map)) => map,
                        _ => JsonMap::new(),
                    };
                    set_field(
                        &mut value,
                        "contextStatus",
                        Value::from(if reason.is_some() {
                            "outdated"
                        } else {
                            "current"
                        }),
                    );
                    if let Some(reason) = reason {
                        set_field(&mut value, "contextReason", Value::from(reason));
                    }
                    Value::Object(value)
                })
                .collect();
            let pending = mine
                .iter()
                .filter(|r| r.outcome.status == xpl_core::FeedbackStatus::Pending)
                .count();
            res.send_json(
                req,
                200,
                &json!({ "requests": requests, "pending": pending }),
            );
            return Ok(());
        }
        if pathname == "/favicon.ico" {
            res.write_head(req, 204, &[("Cache-Control", "max-age=3600")], None);
            return Ok(());
        }
        Err(http(404, format!("no such route: {method} {pathname}")))
    }

    /// `withRepositoryLock(env.root, explainerPath, job)` for a job whose errors may be HTTP errors.
    fn with_repository_lock<T>(&self, job: impl FnOnce() -> Handled<T>) -> Handled<T> {
        let mut failure: Option<Failure> = None;
        let result =
            with_repository_lock(
                &self.env().root,
                &self.options.explainer_path,
                || match job() {
                    Ok(value) => Ok(Some(value)),
                    Err(error) => {
                        failure = Some(error);
                        Ok(None)
                    }
                },
            )?;
        match (result, failure) {
            (Some(value), _) => Ok(value),
            (None, Some(failure)) => Err(failure),
            (None, None) => Err(http(500, "lost the result of a locked job")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_jobs(
        &self,
        req: &mut Request,
        res: &mut Response,
        url: &RequestUrl,
        jobs: &RepositoryJobs,
        name: &str,
        parts: &[String],
        answering: bool,
        allow: &dyn Fn(&[&str]) -> Handled,
    ) -> Handled {
        let method = req.method.clone();
        if parts.is_empty() {
            allow(&["GET", "HEAD", "POST"])?;
            if method == "POST" {
                let body = req.read_json_body()?;
                let keys: &[&str] = if answering {
                    &["id", "requestId"]
                } else {
                    &["id", "selectedRequestIds", "include"]
                };
                if body.keys().any(|key| !keys.contains(&key.as_str())) {
                    return Err(http(
                        400,
                        if answering {
                            "Expected id and requestId."
                        } else {
                            "Expected id, selectedRequestIds and optional include."
                        },
                    ));
                }
                let job = self.serial(|| {
                    Ok(if answering {
                        jobs.submit_answer(name, &body)?
                    } else {
                        jobs.submit(name, &body)?
                    })
                })?;
                res.send_json(req, 200, &json!({ "job": job }));
            } else {
                let availability = if answering {
                    jobs.answer_availability()
                } else {
                    jobs.availability()
                };
                let list = if answering {
                    jobs.list_answers(name)?
                } else {
                    jobs.list(name)?
                };
                res.send_json(
                    req,
                    200,
                    &json!({
                        "available": availability.available,
                        "reason": availability.reason,
                        "jobs": list,
                    }),
                );
            }
        } else if parts.len() == 1 {
            allow(&["GET", "HEAD"])?;
            let job = if answering {
                jobs.get_answer(name, &parts[0])?
            } else {
                jobs.get(name, &parts[0])?
            };
            res.send_json(req, 200, &json!({ "job": job }));
        } else if !answering && parts.len() == 2 && (parts[1] == "review" || parts[1] == "accept") {
            allow(&["GET", "HEAD", "POST"])?;
            let accept = parts[1] == "accept";
            if accept && method != "POST" {
                return Err(http(405, "Acceptance requires POST."));
            }
            let body = if method == "POST" {
                req.read_json_body()?
            } else {
                let mut body = JsonMap::new();
                body.insert(
                    "attemptId".to_string(),
                    url.search_param("attemptId")
                        .map_or(Value::Null, Value::from),
                );
                body
            };
            let allowed: &[&str] = if accept {
                &["attemptId", "reviewToken"]
            } else {
                &["attemptId", "decisions"]
            };
            let attempt_id = match body.get("attemptId") {
                Some(Value::String(id)) => id.clone(),
                _ => {
                    return Err(http(
                        400,
                        "Expected attemptId and optional review decisions.",
                    ))
                }
            };
            if body.keys().any(|key| !allowed.contains(&key.as_str())) {
                return Err(http(
                    400,
                    "Expected attemptId and optional review decisions.",
                ));
            }
            let review_token = match body.get("reviewToken") {
                Some(Value::String(token)) => Some(token.clone()),
                _ => None,
            };
            if accept && review_token.is_none() {
                return Err(http(
                    400,
                    "Acceptance requires the reviewToken from the inspected review.",
                ));
            }
            let action = JobReview {
                attempt_id,
                decisions: body.get("decisions").cloned(),
                accept,
                review_token: if accept { review_token } else { None },
            };
            let review = self.serial(|| Ok(jobs.review(name, &parts[0], &action)?))?;
            res.send_json(req, 200, &json!({ "review": review }));
        } else if parts.len() == 2 && ["cancel", "supersede", "retry"].contains(&parts[1].as_str())
        {
            allow(&["POST"])?;
            let body = req.read_json_body()?;
            if body
                .keys()
                .any(|key| parts[1] != "retry" || key != "expectedAttempt")
            {
                return Err(http(
                    400,
                    "Retry expects only expectedAttempt; cancel/supersede expect an empty object.",
                ));
            }
            if answering {
                jobs.get_answer(name, &parts[0])?;
            } else {
                jobs.get(name, &parts[0])?;
            }
            let job = self.serial(|| {
                Ok(if parts[1] == "retry" {
                    jobs.retry(name, &parts[0], body.get("expectedAttempt"))?
                } else {
                    jobs.fence(
                        name,
                        &parts[0],
                        if parts[1] == "cancel" {
                            "cancelled"
                        } else {
                            "superseded"
                        },
                    )?
                })
            })?;
            res.send_json(req, 200, &json!({ "job": job }));
        } else {
            return Err(http(404, "unknown job route"));
        }
        Ok(())
    }

    /// The `catch` of the request listener: an error becomes a JSON answer.
    fn answer_failure(&self, req: &Request, res: &mut Response, failure: Failure) {
        let failure = match failure {
            Failure::Thrown(error) if error.extra_code() == Some("REPOSITORY_ESCAPE") => {
                http(403, error.message.clone())
            }
            other => other,
        };
        if res.headers_sent {
            res.destroy = true;
            return;
        }
        match failure {
            Failure::Http {
                status,
                message,
                mut extra,
            } => {
                let allow = match extra.get("allow") {
                    Some(Value::String(allow)) => Some(allow.clone()),
                    _ => None,
                };
                xpl_core::util::delete_field(&mut extra, "allow");
                let mut body = JsonMap::new();
                body.insert("error".to_string(), Value::from(message));
                for (key, value) in extra {
                    set_field(&mut body, &key, value);
                }
                let mut headers: Vec<(&str, &str)> = Vec::new();
                if let Some(allow) = &allow {
                    headers.push(("Allow", allow));
                }
                if status == 413 {
                    headers.push(("Connection", "close"));
                }
                res.send(
                    req,
                    status,
                    &xpl_core::util::json_stringify(&Value::Object(body.clone())),
                    "application/json; charset=utf-8",
                    &headers,
                );
            }
            Failure::Thrown(error) => {
                res.send_json(req, 500, &json!({ "error": error.message }));
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `startViewServer`.
pub fn start_view_server(options: ViewServerOptions) -> CliResult<ViewServer> {
    let env = &options.env;
    let root = realpath(&env.root)?;
    let mut attachment = JsonMap::new();
    attachment.insert("root".to_string(), Value::from(root.clone()));
    attachment.insert(
        "guide".to_string(),
        Value::from(display_path(&root, &realpath(&options.explainer_path)?)),
    );
    if let Some(control) = &options.control {
        attachment.insert(
            "instanceId".to_string(),
            Value::from(control.instance_id.clone()),
        );
        attachment.insert("backend".to_string(), Value::from(control.backend.clone()));
        attachment.insert(
            "backendAvailable".to_string(),
            Value::Bool(
                control
                    .jobs
                    .as_ref()
                    .is_some_and(|jobs| jobs.availability().available),
            ),
        );
    }

    let host = options.host.clone();
    let listener = listen_on(&host, options.port)?;
    let port = listener.local_addr().map(|addr| addr.port()).unwrap_or(0);
    let display_host = if host == "0.0.0.0" || host == "::" {
        "localhost"
    } else {
        host.as_str()
    };
    let bracketed = if display_host.contains(':') {
        format!("[{display_host}]")
    } else {
        display_host.to_string()
    };
    let allowed_hosts = is_loopback(&host).then(|| {
        [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
            format!("{bracketed}:{port}"),
        ]
        .iter()
        .map(|host| host.to_lowercase())
        .collect()
    });
    let shared = Arc::new(Shared {
        closed: AtomicBool::new(false),
        connections: Mutex::new(Vec::new()),
        accept: Mutex::new(None),
        serial: Mutex::new(()),
    });
    let url = format!("http://{bracketed}:{port}/");
    let explainer_path = options.explainer_path.clone();
    let server = Arc::new(Server {
        options,
        root,
        attachment,
        allowed_hosts,
        shared: shared.clone(),
    });
    let _ = listener.set_nonblocking(true);
    let accept = {
        let shared = shared.clone();
        std::thread::spawn(move || accept_loop(&listener, &server, &shared))
    };
    *shared.accept.lock().unwrap_or_else(|e| e.into_inner()) = Some(accept);
    Ok(ViewServer {
        url,
        host,
        port,
        explainer_path,
        shared,
    })
}

/// `server.listen(port, host)`, with the errors of `startViewServer`.
fn listen_on(host: &str, port: i64) -> CliResult<TcpListener> {
    let failed = |code: &str, message: String| {
        CliError::new(if code == "EADDRINUSE" {
            format!(
                "port {port} on {host} is already in use; pick another with --port (or --port 0 for any free port)"
            )
        } else {
            format!("cannot listen on {host}:{port}: {message}")
        })
        .code(1)
        .extra("code", code)
    };
    let addresses: Vec<std::net::SocketAddr> = match (host, port as u16).to_socket_addrs() {
        Ok(addresses) => addresses.collect(),
        Err(_) => {
            return Err(failed("ENOTFOUND", format!("getaddrinfo ENOTFOUND {host}")));
        }
    };
    let Some(address) = addresses.first() else {
        return Err(failed("ENOTFOUND", format!("getaddrinfo ENOTFOUND {host}")));
    };
    TcpListener::bind(address).map_err(|error| {
        let (code, words) = match error.kind() {
            std::io::ErrorKind::AddrInUse => ("EADDRINUSE", "address already in use"),
            std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
            std::io::ErrorKind::AddrNotAvailable => ("EADDRNOTAVAIL", "address not available"),
            _ => ("EINVAL", "invalid argument"),
        };
        failed(
            code,
            format!("listen {code}: {words} {}:{port}", address.ip()),
        )
    })
}

fn accept_loop(listener: &TcpListener, server: &Arc<Server>, shared: &Arc<Shared>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    while !shared.closed.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                if let Ok(clone) = stream.try_clone() {
                    shared
                        .connections
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((id, clone));
                }
                let server = server.clone();
                let shared = shared.clone();
                std::thread::spawn(move || {
                    serve_connection(stream, &server);
                    shared
                        .connections
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|(other, _)| *other != id);
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// One connection: requests one after another while the client keeps it alive (Node's `keepAliveTimeout` is 5 s).
fn serve_connection(stream: TcpStream, server: &Server) {
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut writer = writer;
    loop {
        let _ = reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)));
        let mut req = match read_request(&mut reader) {
            Ok(Some(req)) => req,
            Ok(None) => return,
            Err(raw) => {
                let _ = writer.write_all(raw.as_bytes());
                let _ = writer.shutdown(Shutdown::Both);
                return;
            }
        };
        // Node's `requireHostHeader`: an HTTP/1.1 request without a Host never reaches the handler
        if req.minor == 1 && req.header("host").is_none_or(|host| host.is_empty()) {
            let answer = format!(
                "HTTP/1.1 400 Bad Request\r\nConnection: close\r\nDate: {}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
                http_date()
            );
            if writer.write_all(answer.as_bytes()).is_ok() {
                linger(&mut reader, &mut writer);
            }
            return;
        }
        // a request may take as long as it needs; only the wait for the next one is bounded
        let _ = reader.get_ref().set_read_timeout(None);
        req.reader = Some(&mut reader);
        let mut res = Response::new(req.keep_alive());
        if let Err(failure) = server.handle(&mut req, &mut res) {
            server.answer_failure(&req, &mut res, failure);
        }
        if res.destroy {
            let _ = writer.shutdown(Shutdown::Both);
            return;
        }
        if writer.write_all(&res.bytes).is_err() || writer.flush().is_err() {
            return;
        }
        if let Some(stop) = res.on_finish.take() {
            stop();
        }
        // a body the handler did not read is dropped, so the next request starts where it should
        if !res.keep_alive || !req.discard_body() {
            drop(req);
            linger(&mut reader, &mut writer);
            return;
        }
    }
}

/// Closes a connection the way Node does after `Connection: close`: the response is sent, then what the client
/// still sends is read and dropped for a while, so a client that is still uploading (a body over the limit)
/// reads the response instead of a reset.
fn linger(reader: &mut BufReader<TcpStream>, writer: &mut TcpStream) {
    let _ = writer.shutdown(Shutdown::Write);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut sink = [0u8; 64 * 1024];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let _ = reader
            .get_ref()
            .set_read_timeout(Some(left.max(Duration::from_millis(1))));
        match reader.get_mut().read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let _ = writer.shutdown(Shutdown::Both);
}

// ─── HTTP/1.1 ───────────────────────────────────────────────────────────────────────────────────

/// Node's `maxHeaderSize`.
const MAX_HEADER_BYTES: usize = 16 * 1024;

/// How the body of a request is framed.
enum Framing {
    Length(usize),
    Chunked,
}

struct Request<'a> {
    method: String,
    target: String,
    /// 0 for HTTP/1.0, 1 for HTTP/1.1.
    minor: u8,
    /// Names in lower case, in the order they came.
    headers: Vec<(String, String)>,
    framing: Framing,
    /// The connection while the request is handled, for its body.
    reader: Option<&'a mut BufReader<TcpStream>>,
    body_read: bool,
}

/// Headers Node keeps once (`IncomingMessage` discards a second one); others are joined with `, `.
const SINGLE_HEADERS: [&str; 18] = [
    "age",
    "authorization",
    "content-length",
    "content-type",
    "etag",
    "expires",
    "from",
    "host",
    "if-modified-since",
    "if-unmodified-since",
    "last-modified",
    "location",
    "max-forwards",
    "proxy-authorization",
    "referer",
    "retry-after",
    "server",
    "user-agent",
];

impl Request<'_> {
    /// `req.headers[name]`.
    fn header(&self, name: &str) -> Option<String> {
        let mut values = self
            .headers
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.clone());
        if SINGLE_HEADERS.contains(&name) {
            return values.next();
        }
        let values: Vec<String> = values.collect();
        if values.is_empty() {
            None
        } else {
            Some(values.join(", "))
        }
    }

    fn keep_alive(&self) -> bool {
        let connection = self.header("connection").unwrap_or_default().to_lowercase();
        let tokens: Vec<&str> = connection.split(',').map(str::trim).collect();
        if self.minor == 0 {
            tokens.contains(&"keep-alive")
        } else {
            !tokens.contains(&"close")
        }
    }

    /// `readBody`: the whole body, refused past `MAX_BODY_BYTES`.
    fn read_body(&mut self) -> Handled<String> {
        self.body_read = true;
        let Some(reader) = self.reader.as_deref_mut() else {
            return Ok(String::new());
        };
        let mut body: Vec<u8> = Vec::new();
        let too_large = || http(413, "request body too large");
        match self.framing {
            Framing::Length(length) => {
                if length > MAX_BODY_BYTES {
                    return Err(too_large());
                }
                body.resize(length, 0);
                reader
                    .read_exact(&mut body)
                    .map_err(|_| Failure::Thrown(CliError::other("aborted")))?;
            }
            Framing::Chunked => loop {
                let size = read_chunk_size(reader)
                    .ok_or_else(|| Failure::Thrown(CliError::other("aborted")))?;
                if size == 0 {
                    // trailers up to the empty line
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                    }
                    break;
                }
                if body.len() + size > MAX_BODY_BYTES {
                    return Err(too_large());
                }
                let start = body.len();
                body.resize(start + size, 0);
                reader
                    .read_exact(&mut body[start..])
                    .map_err(|_| Failure::Thrown(CliError::other("aborted")))?;
                let mut crlf = String::new();
                let _ = reader.read_line(&mut crlf);
            },
        }
        self.framing = Framing::Length(0);
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// `readJsonBody`.
    fn read_json_body(&mut self) -> Handled<JsonMap> {
        let content_type = self
            .header("content-type")
            .unwrap_or_default()
            .to_lowercase();
        if !content_type.starts_with("application/json") {
            return Err(http(
                415,
                "send the body as application/json (Content-Type: application/json)",
            ));
        }
        if let Some(origin) = self.header("origin") {
            if origin
                != format!(
                    "http://{}",
                    self.header("host")
                        .unwrap_or_else(|| "undefined".to_string())
                )
            {
                return Err(http(
                    403,
                    format!("refusing a cross-origin request from {origin}"),
                ));
            }
        }
        let text = self.read_body()?;
        let body: Value = match serde_json::from_str(&text) {
            Ok(body) => body,
            Err(error) => {
                let message =
                    crate::fsutil::json_parse_message(&text).unwrap_or_else(|| error.to_string());
                return Err(http(400, format!("the body is not valid JSON: {message}")));
            }
        };
        match body {
            Value::Object(map) => Ok(map),
            _ => Err(http(400, "the body must be a JSON object")),
        }
    }

    /// Reads what is left of the body. False when the connection cannot be reused.
    fn discard_body(&mut self) -> bool {
        if self.body_read {
            return matches!(self.framing, Framing::Length(0));
        }
        match self.framing {
            Framing::Length(0) => true,
            Framing::Length(length) => {
                if length > MAX_BODY_BYTES {
                    return false;
                }
                let mut sink = vec![0u8; length];
                self.reader
                    .as_deref_mut()
                    .is_some_and(|reader| reader.read_exact(&mut sink).is_ok())
            }
            Framing::Chunked => self.read_body().is_ok(),
        }
    }
}

fn read_chunk_size(reader: &mut dyn BufRead) -> Option<usize> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let size = line.trim_end().split(';').next()?.trim();
    usize::from_str_radix(size, 16).ok()
}

const BAD_REQUEST: &str = "HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n";
const HEADERS_TOO_LARGE: &str =
    "HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n";

/// The next request of a connection: `Ok(None)` when the client closed it or went quiet, `Err` with Node's raw
/// answer to a request it cannot parse.
fn read_request(
    reader: &mut BufReader<TcpStream>,
) -> Result<Option<Request<'static>>, &'static str> {
    let mut head: Vec<String> = Vec::new();
    let mut size = 0;
    loop {
        let mut line: Vec<u8> = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => {
                return if head.is_empty() {
                    Ok(None)
                } else {
                    Err(BAD_REQUEST)
                }
            }
            Ok(_) => {}
            Err(_) => return Ok(None),
        }
        size += line.len();
        if size > MAX_HEADER_BYTES {
            return Err(HEADERS_TOO_LARGE);
        }
        if !line.ends_with(b"\n") {
            return Err(BAD_REQUEST);
        }
        line.pop();
        if line.ends_with(b"\r") {
            line.pop();
        }
        // latin1, as Node reads header bytes
        let line: String = line.iter().map(|&byte| byte as char).collect();
        if line.is_empty() {
            // empty lines before the request line are skipped
            if head.is_empty() {
                continue;
            }
            break;
        }
        head.push(line);
    }
    let mut request_line = head[0].split(' ');
    let (Some(method), Some(target), Some(version), None) = (
        request_line.next(),
        request_line.next(),
        request_line.next(),
        request_line.next(),
    ) else {
        return Err(BAD_REQUEST);
    };
    let minor = match version {
        "HTTP/1.1" => 1,
        "HTTP/1.0" => 0,
        _ => return Err(BAD_REQUEST),
    };
    if method.is_empty()
        || !method
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'-')
        || target.is_empty()
        || target.chars().any(|c| (c as u32) < 0x21 || c == '\u{7f}')
    {
        return Err(BAD_REQUEST);
    }
    let mut headers = Vec::new();
    for line in &head[1..] {
        let Some((name, value)) = line.split_once(':') else {
            return Err(BAD_REQUEST);
        };
        if name.is_empty() || name.contains([' ', '\t']) {
            return Err(BAD_REQUEST);
        }
        headers.push((
            name.to_ascii_lowercase(),
            value.trim_matches([' ', '\t']).to_string(),
        ));
    }
    let mut req = Request {
        method: method.to_string(),
        target: target.to_string(),
        minor,
        headers,
        framing: Framing::Length(0),
        reader: None,
        body_read: false,
    };
    let chunked = req.header("transfer-encoding").is_some_and(|value| {
        value
            .to_lowercase()
            .split(',')
            .any(|t| t.trim() == "chunked")
    });
    req.framing = if chunked {
        Framing::Chunked
    } else {
        match req.header("content-length") {
            None => Framing::Length(0),
            Some(length) => match length.parse::<usize>() {
                Ok(length) if length.to_string() == length.to_string() => Framing::Length(length),
                _ => return Err(BAD_REQUEST),
            },
        }
    };
    Ok(Some(req))
}

/// What a handler writes: the bytes of the whole answer.
struct Response {
    bytes: Vec<u8>,
    headers_sent: bool,
    keep_alive: bool,
    destroy: bool,
    /// `res.once("finish", ...)`.
    on_finish: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Response {
    fn new(keep_alive: bool) -> Response {
        Response {
            bytes: Vec::new(),
            headers_sent: false,
            keep_alive,
            destroy: false,
            on_finish: None,
        }
    }

    /// `res.writeHead(status, headers); res.end(body)`, with the headers Node adds.
    fn write_head(
        &mut self,
        req: &Request,
        status: u16,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) {
        let mut head = format!("HTTP/1.1 {status} {}\r\n", status_text(status));
        let mut connection_set = false;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("connection") {
                connection_set = true;
                if value.eq_ignore_ascii_case("close") {
                    self.keep_alive = false;
                }
            }
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str(&format!("Date: {}\r\n", http_date()));
        if !connection_set {
            if self.keep_alive {
                head.push_str("Connection: keep-alive\r\nKeep-Alive: timeout=5\r\n");
            } else {
                head.push_str("Connection: close\r\n");
            }
        }
        head.push_str("\r\n");
        self.bytes = head.into_bytes();
        if req.method != "HEAD" {
            if let Some(body) = body {
                self.bytes.extend_from_slice(body.as_bytes());
            }
        }
        self.headers_sent = true;
    }

    /// `send(req, res, status, body, type, headers)`.
    fn send(
        &mut self,
        req: &Request,
        status: u16,
        body: &str,
        content_type: &str,
        headers: &[(&str, &str)],
    ) {
        let length = body.len().to_string();
        let mut all: Vec<(&str, &str)> = vec![
            ("Content-Type", content_type),
            ("Content-Length", &length),
            ("Cache-Control", "no-store"),
            ("X-Content-Type-Options", "nosniff"),
        ];
        all.extend_from_slice(headers);
        self.write_head(req, status, &all, Some(body));
    }

    /// `sendJson`.
    fn send_json(&mut self, req: &Request, status: u16, value: &Value) {
        self.send(
            req,
            status,
            &json_stringify(value),
            "application/json; charset=utf-8",
            &[],
        );
    }
}

/// `http.STATUS_CODES`.
fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "unknown",
    }
}

/// `new Date().toUTCString()`: `Fri, 04 Dec 2026 09:36:44 GMT`.
fn http_date() -> String {
    let iso = crate::requests::iso_now();
    // 2026-12-04T09:36:44.123Z
    let (year, month, day) = (&iso[0..4], &iso[5..7], &iso[8..10]);
    let days = {
        let (y, m, d) = (
            year.parse::<i64>().unwrap_or(1970),
            month.parse::<i64>().unwrap_or(1),
            day.parse::<i64>().unwrap_or(1),
        );
        // days from civil (Howard Hinnant)
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    };
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month_name = months[month.parse::<usize>().unwrap_or(1).clamp(1, 12) - 1];
    format!("{weekday}, {day} {month_name} {year} {} GMT", &iso[11..19])
}

// ─── URL ────────────────────────────────────────────────────────────────────────────────────────

/// `new URL(req.url, "http://localhost")`: the parts the routes read.
struct RequestUrl {
    pathname: String,
    /// The query without `?`, percent-encoded as WHATWG does.
    query: Option<String>,
}

fn is_c0_or_space(c: char) -> bool {
    c <= ' '
}

/// Percent-encodes `c` into `out` when it is in `set`, as UTF-8 bytes.
fn encode_into(out: &mut String, c: char, set: fn(char) -> bool) {
    if set(c) {
        let mut buffer = [0u8; 4];
        for byte in c.encode_utf8(&mut buffer).bytes() {
            out.push_str(&format!("%{byte:02X}"));
        }
    } else {
        out.push(c);
    }
}

/// The path percent-encode set.
fn path_set(c: char) -> bool {
    (c as u32) < 0x20
        || (c as u32) > 0x7e
        || matches!(c, ' ' | '"' | '#' | '<' | '>' | '?' | '`' | '{' | '}')
}

/// The special-query percent-encode set.
fn query_set(c: char) -> bool {
    (c as u32) < 0x21 || (c as u32) > 0x7e || matches!(c, '"' | '#' | '<' | '>' | '\'')
}

/// The C0 control percent-encode set (an opaque path).
fn c0_set(c: char) -> bool {
    (c as u32) < 0x20 || (c as u32) > 0x7e
}

impl RequestUrl {
    /// `None` where `new URL` throws.
    fn parse(target: &str) -> Option<RequestUrl> {
        let trimmed = target.trim_matches(is_c0_or_space);
        let input: String = trimmed
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
            .collect();
        // drop the fragment
        let input = match input.find('#') {
            Some(at) => &input[..at],
            None => input.as_str(),
        };
        let slash = |c: char| c == '/' || c == '\\';
        let scheme_end = input.find(':').filter(|&at| {
            let scheme = &input[..at];
            !scheme.is_empty()
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        });
        let rest: &str = if let Some(at) = scheme_end {
            let scheme = input[..at].to_ascii_lowercase();
            let rest = &input[at + 1..];
            match scheme.as_str() {
                "http" | "https" | "ws" | "wss" | "ftp" => {
                    let after = rest.trim_start_matches(slash);
                    if scheme == "http" && !rest.starts_with("//") && !rest.starts_with(slash) {
                        // `http:api/x` is relative to the base
                        return Some(Self::relative(rest));
                    }
                    Self::authority(after)?
                }
                "file" => {
                    let after = rest.trim_start_matches(slash);
                    let host_end = after.find(['/', '\\', '?']).unwrap_or(after.len());
                    &after[host_end..]
                }
                _ => {
                    // an opaque path: what follows the scheme, up to the query
                    let (path, query) = match rest.find('?') {
                        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
                        None => (rest, None),
                    };
                    let mut pathname = String::new();
                    for c in path.chars() {
                        encode_into(&mut pathname, c, c0_set);
                    }
                    return Some(RequestUrl {
                        pathname,
                        query: query.map(Self::encode_query),
                    });
                }
            }
        } else if input.starts_with("//")
            || input.starts_with("\\\\")
            || input.starts_with("/\\")
            || input.starts_with("\\/")
        {
            Self::authority(&input[2..])?
        } else {
            input
        };
        Some(Self::relative(rest))
    }

    /// Skips the authority after `//`, checking the host as the URL parser does; the path and query after it.
    fn authority(input: &str) -> Option<&str> {
        let end = input.find(['/', '\\', '?']).unwrap_or(input.len());
        let authority = &input[..end];
        let host_port = match authority.rfind('@') {
            Some(at) => &authority[at + 1..],
            None => authority,
        };
        let (host, port) = if host_port.starts_with('[') {
            let close = host_port.find(']')?;
            let host = &host_port[..=close];
            host[1..close].parse::<std::net::Ipv6Addr>().ok()?;
            match &host_port[close + 1..] {
                "" => (host, None),
                port => (host, Some(port.strip_prefix(':')?)),
            }
        } else {
            match host_port.rfind(':') {
                Some(at) => (&host_port[..at], Some(&host_port[at + 1..])),
                None => (host_port, None),
            }
        };
        if host.is_empty() {
            return None;
        }
        if !host.starts_with('[') {
            let decoded = percent_decode_bytes(host);
            let decoded = String::from_utf8(decoded).ok()?;
            if decoded.chars().any(|c| {
                (c as u32) <= 0x20
                    || c == '\u{7f}'
                    || matches!(
                        c,
                        '#' | '%'
                            | '/'
                            | ':'
                            | '<'
                            | '>'
                            | '?'
                            | '@'
                            | '['
                            | '\\'
                            | ']'
                            | '^'
                            | '|'
                    )
            }) {
                return None;
            }
        }
        if let Some(port) = port.filter(|port| !port.is_empty()) {
            if !port.bytes().all(|byte| byte.is_ascii_digit()) || port.parse::<u32>().ok()? > 65535
            {
                return None;
            }
        }
        Some(&input[end..])
    }

    fn encode_query(query: &str) -> String {
        let mut out = String::new();
        for c in query.chars() {
            encode_into(&mut out, c, query_set);
        }
        out
    }

    /// A path (and query) relative to `http://localhost/`.
    fn relative(input: &str) -> RequestUrl {
        let (path, query) = match input.find('?') {
            Some(at) => (&input[..at], Some(&input[at + 1..])),
            None => (input, None),
        };
        let mut segments: Vec<String> = Vec::new();
        let pieces: Vec<&str> = path.split(['/', '\\']).collect();
        // a path that starts with a slash: the first piece is empty
        let pieces = if path.starts_with(['/', '\\']) {
            &pieces[1..]
        } else {
            &pieces[..]
        };
        let last = pieces.len().saturating_sub(1);
        for (at, piece) in pieces.iter().enumerate() {
            let lower = piece.to_ascii_lowercase();
            let single = lower == "." || lower == "%2e";
            let double = matches!(lower.as_str(), ".." | ".%2e" | "%2e." | "%2e%2e");
            if double {
                segments.pop();
                if at == last {
                    segments.push(String::new());
                }
            } else if single {
                if at == last {
                    segments.push(String::new());
                }
            } else {
                let mut segment = String::new();
                for c in piece.chars() {
                    encode_into(&mut segment, c, path_set);
                }
                segments.push(segment);
            }
        }
        RequestUrl {
            pathname: format!("/{}", segments.join("/")),
            query: query.map(Self::encode_query),
        }
    }

    /// `url.searchParams.get(name)`.
    fn search_param(&self, name: &str) -> Option<String> {
        let query = self.query.as_deref()?;
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if form_decode(key) == name {
                return Some(form_decode(value));
            }
        }
        None
    }
}

fn percent_decode_bytes(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).ok();
            if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    out
}

/// application/x-www-form-urlencoded: `+` is a space, then percent-decoding, then UTF-8 with replacement.
fn form_decode(text: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(&text.replace('+', " "))).into_owned()
}

/// `decodeURIComponent`: `None` where it throws `URIError: URI malformed`.
pub fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'%' {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        let byte = |at: usize| -> Option<u8> {
            let hex = bytes.get(at + 1..at + 3)?;
            u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
        };
        let first = byte(at)?;
        let width = match first {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return None,
        };
        let mut sequence = vec![first];
        for k in 1..width {
            if bytes.get(at + 3 * k) != Some(&b'%') {
                return None;
            }
            sequence.push(byte(at + 3 * k)?);
        }
        let decoded = std::str::from_utf8(&sequence).ok()?;
        out.extend_from_slice(decoded.as_bytes());
        at += 3 * width;
    }
    String::from_utf8(out).ok()
}

// ─── fetch ──────────────────────────────────────────────────────────────────────────────────────

/// What [`fetch`] gives back.
#[derive(Clone, Debug)]
pub struct FetchResponse {
    pub status: u16,
    /// Names in lower case.
    pub headers: IndexMap<String, String>,
    pub body: Vec<u8>,
}

impl FetchResponse {
    /// `response.ok`.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// `response.json()`: `None` when the body is no JSON.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// `fetch(url, { method, headers, body, redirect: "error", signal: AbortSignal.timeout(timeout) })` for an
/// `http://` URL, which is what `xpl service` asks of a server of its own. `Err` is any failure (no answer in
/// time, a refused connection, a redirect).
pub fn fetch(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    timeout: Duration,
) -> Result<FetchResponse, String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "fetch failed".to_string())?;
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let address = authority
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .next()
        .ok_or_else(|| "fetch failed".to_string())?;
    let deadline = std::time::Instant::now() + timeout;
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).map_err(|error| error.to_string())?;
    let left = || {
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .max(Duration::from_millis(1))
    };
    let _ = stream.set_write_timeout(Some(left()));
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    // a server may answer before it has read the whole body (413) and stop reading; its answer still counts
    let written = stream.write_all(request.as_bytes());
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let _ = reader.get_ref().set_read_timeout(Some(left()));
    if let Err(error) = reader.read_line(&mut line) {
        return Err(written.err().unwrap_or(error).to_string());
    }
    let status: u16 = line
        .split(' ')
        .nth(1)
        .and_then(|status| status.parse().ok())
        .ok_or_else(|| "bad response".to_string())?;
    let mut response_headers = IndexMap::new();
    loop {
        let mut line = String::new();
        let _ = reader.get_ref().set_read_timeout(Some(left()));
        reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            response_headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
        }
    }
    if (300..400).contains(&status) && response_headers.contains_key("location") {
        return Err("redirect mode is set to error".to_string());
    }
    let mut body = Vec::new();
    let _ = reader.get_ref().set_read_timeout(Some(left()));
    match response_headers
        .get("content-length")
        .and_then(|length| length.parse::<usize>().ok())
    {
        Some(_) if method == "HEAD" => {}
        Some(length) => {
            body.resize(length, 0);
            reader
                .read_exact(&mut body)
                .map_err(|error| error.to_string())?;
        }
        None => {
            reader
                .read_to_end(&mut body)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(FetchResponse {
        status,
        headers: response_headers,
        body,
    })
}
