//! Port of `packages/cli/test/claude-runner.test.ts`: the configured Claude adapter, with a stub `claude` (a Node
//! script, as in TypeScript) and no provider. The tests that run the stub run with `XPL_DIFF=1` only
//! (`common::node_allowed`).
//!
//! The TypeScript launcher is `node -e`; the Rust one is the `xpl` binary (`--xpl-claude-launcher`). These tests
//! link the crate, so they name the binary with `set_launcher_program`. "bounds attempt cleanup" runs the Rust
//! service as its own process, as TypeScript runs `src/main.ts`. Three of its cases inject a failure into the
//! service's reads of `/proc` with a Node `--import` preload; Rust has no such seam, so they are ignored.

mod common;
mod service_common;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use common::{
    apply_stdin, clone_dir, make_temp_dir, read_file, read_json, write_file, write_viewer_stub, xpl,
};
use regex::Regex;
use serde_json::{json, Value};
use service_common::{
    alive, append, eventually, identity, map, poll, post, quiet_ctx, spread, uuid, write_instance,
};
use sha2::{Digest, Sha256};
use xpl_cli::claude_runner::{
    claude_answer_runner, claude_live_agent, claude_runner, live_agent_prompt,
    set_launcher_program, LiveWhere, RunnerOptions,
};
use xpl_cli::context::{process_env, AbortController, Ctx};
use xpl_cli::jobs::{open_jobs, JobReview, RepositoryJobs};
use xpl_cli::live::LiveRun;
use xpl_cli::node_path::join;
use xpl_cli::server::fetch;
use xpl_core::FeedbackRequest;

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = common::indexed_copy("ts-jobrunner");
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    let applied = apply_stdin(
        &demo,
        &json!({
            "nodes": [{ "id": "file:src/queue.ts", "summary": "Queue holds pending jobs." }],
            "views": [
                {
                    "id": "view:queue",
                    "type": "graph",
                    "title": "Queue",
                    "scope": { "root": "repo", "depth": 1 },
                    "edgeKinds": [],
                    "stubs": { "mode": "none" },
                    "include": ["file:src/queue.ts"],
                },
            ],
        }),
        &[],
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    assert_eq!(xpl(&demo, &["ready", "demo"]).code, 0);
    demo
});

/// `process.execPath`: the Node that runs the stub.
static NODE: LazyLock<String> = LazyLock::new(|| {
    let output = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .expect("node runs");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
});

struct Setup {
    root: String,
    tooling: String,
    skill_dir: String,
    ctx: Ctx,
    instance_id: String,
    request: FeedbackRequest,
    name: String,
}

fn setup(body: &str, creation: bool) -> Setup {
    set_launcher_program(env!("CARGO_BIN_EXE_xpl"));
    let root = clone_dir(&DEMO);
    if creation {
        assert_eq!(xpl(&root, &["new", "creation"]).code, 0);
    }
    let name = if creation { "creation" } else { "demo" };
    let tooling = make_temp_dir();
    let skill_dir = join(&[&tooling, "skill"]);
    let files = [
        ("SKILL.md", "Installed code-explainer instructions"),
        ("bin/xpl", "installed launcher"),
    ];
    for (file, text) in files {
        write_file(&skill_dir, file, text);
    }
    let hashes: serde_json::Map<String, Value> = files
        .iter()
        .map(|(path, text)| {
            (
                (*path).to_string(),
                json!(format!("{:x}", Sha256::digest(text.as_bytes()))),
            )
        })
        .collect();
    write_file(
        &skill_dir,
        "xpl-install.json",
        &json!({ "version": "0.0.0", "cli": *NODE, "files": hashes }).to_string(),
    );
    let executable = write_file(
        &tooling,
        "claude",
        &format!(
            "#!{}\nimport fs from 'node:fs';\nconst args=process.argv.slice(2);\nconst prompt=fs.readFileSync(0,'utf8');\nconst output=JSON.parse(prompt.match(/^Output: (.+)$/m)[1]);\nfs.writeFileSync(process.env.STUB_CAPTURE,JSON.stringify({{args,prompt,cwd:process.cwd(),output,pid:process.pid}}));\n{body}\n",
            *NODE
        ),
    );
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let mut env = process_env();
    env.insert("PATH".to_string(), tooling.clone());
    env.insert(
        "STUB_CAPTURE".to_string(),
        join(&[&tooling, "capture.json"]),
    );
    let ctx = quiet_ctx(&root, env);
    let request = append(
        &root,
        json!({
            "id": "request-original",
            "elementId": "file:src/queue.ts",
            "kind": "correct",
            "note": "Explain the queued job.",
            "explainer": name,
            "context": identity(&ctx, name),
        }),
    );
    let instance_id = uuid();
    write_instance(&root, &instance_id);
    Setup {
        root,
        tooling,
        skill_dir,
        ctx,
        instance_id,
        request,
        name: name.to_string(),
    }
}

const VALID: &str = "fs.writeFileSync(output,JSON.stringify([{id:'request-original',patch:{nodes:[{id:'file:src/queue.ts',summary:'Stores jobs until a worker claims them.'}]}}]));\nconsole.log(JSON.stringify({type:'result',is_error:false,result:'Proposal written'}));";

fn options(skill_dir: &str, timeout_ms: Option<u64>) -> RunnerOptions {
    RunnerOptions {
        skill_dir: Some(skill_dir.to_string()),
        timeout_ms,
    }
}

fn submit(
    jobs: &RepositoryJobs,
    name: &str,
    request: &str,
    more: Value,
) -> serde_json::Map<String, Value> {
    let mut submission = json!({ "id": uuid(), "selectedRequestIds": [request] });
    if let (Value::Object(target), Value::Object(more)) = (&mut submission, more) {
        target.extend(more);
    }
    jobs.submit(name, &map(submission)).expect("a job")
}

fn id_of(job: &serde_json::Map<String, Value>) -> String {
    job["id"].as_str().expect("an id").to_string()
}

fn field(jobs: &RepositoryJobs, name: &str, id: &str, key: &str) -> Value {
    jobs.get(name, id).expect("the job")[key].clone()
}

// ─── bounds attempt cleanup ─────────────────────────────────────────────────────────────────────

fn kill(signal: &str, target: &str) {
    let _ = Command::new("kill")
        .args([signal, "--", target])
        .stderr(Stdio::null())
        .status();
}

fn bounds_attempt_cleanup_and_fences_any_unsafe_retry(guard: &str) {
    if !common::node_allowed() {
        return;
    }
    let mut body = vec![
        "const {spawn}=await import('node:child_process');".to_string(),
        "const active=(pid)=>{try{return !/\\) Z /.test(fs.readFileSync('/proc/'+pid+'/stat','utf8'));}catch{return false;}};".to_string(),
        "if(fs.existsSync(process.env.STUB_RETRY)){".to_string(),
        "const prior=JSON.parse(fs.readFileSync(process.env.STUB_PRIOR,'utf8'));".to_string(),
        "const capture=JSON.parse(fs.readFileSync(process.env.STUB_CAPTURE,'utf8'));".to_string(),
        "fs.writeFileSync(process.env.STUB_CAPTURE,JSON.stringify({...capture,overlap:[prior.pid,prior.grandchild].some(active)}));".to_string(),
        VALID.to_string(),
        "}else{".to_string(),
        format!(
            "const grandchild=spawn(process.execPath,['-e','setInterval(()=>{{}},1000)'],{{stdio:{}}});",
            if guard == "detached inherited pipe" {
                "'inherit',detached:true"
            } else {
                "'ignore'"
            }
        ),
        "const capture=JSON.parse(fs.readFileSync(process.env.STUB_CAPTURE,'utf8'));".to_string(),
        "fs.writeFileSync(process.env.STUB_CAPTURE,JSON.stringify({...capture,grandchild:grandchild.pid}));".to_string(),
        "grandchild.unref();".to_string(),
    ];
    match guard {
        "normal exit" => body.extend([VALID.to_string(), "process.exit(0);}".to_string()]),
        "rate-limit exit" => {
            body.push("console.error('Rate limit 429');process.exit(2);}".to_string());
        }
        _ => body.push("setInterval(()=>{},1000);}".to_string()),
    }
    let Setup {
        root,
        tooling,
        skill_dir,
        ctx,
        request,
        ..
    } = setup(&body.join("\n"), false);
    std::fs::remove_file(join(&[&root, ".explainer/service/instance.json"])).expect("removed");
    let mut env = ctx.env.clone();
    env.insert(
        "PATH".to_string(),
        format!("{tooling}:{}", std::env::var("PATH").unwrap_or_default()),
    );
    env.insert("XPL_VIEWER_HTML".to_string(), write_viewer_stub());
    for (name, file) in [
        ("STUB_RETRY", "retry"),
        ("STUB_PRIOR", "prior.json"),
        ("STUB_LAUNCHER", "launcher.json"),
        ("STUB_CLEANUP_HANG", "cleanup-hang"),
    ] {
        env.insert(name.to_string(), join(&[&tooling, file]));
    }
    let timeout = if ["timeout", "detached inherited pipe", "cleanup deadline"].contains(&guard) {
        "1"
    } else {
        "30"
    };
    let start = |recover: bool| -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xpl"));
        command
            .args([
                "service",
                "start",
                "demo",
                "--root",
                &root,
                "--port",
                "0",
                "--backend",
                "claude",
                "--skill-dir",
                &skill_dir,
                "--job-timeout",
                timeout,
            ])
            .env_clear()
            .envs(&env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // What the service says, to read when a test fails.
            .stderr(
                std::fs::File::create(join(&[
                    &tooling,
                    if recover {
                        "recovered.err"
                    } else {
                        "service.err"
                    },
                ]))
                .expect("a log"),
            );
        if recover {
            command.arg("--recover");
        }
        command.spawn().expect("the service starts")
    };
    let ready = |pid: u32| -> String {
        let url = || {
            let Ok(text) =
                std::fs::read_to_string(join(&[&root, ".explainer/service/instance.json"]))
            else {
                return None;
            };
            let instance: Value = serde_json::from_str(&text).ok()?;
            (instance["pid"] == pid && instance["state"] == "running")
                .then(|| instance["url"].as_str().map(str::to_string))
                .flatten()
        };
        poll(Duration::from_secs(10), || url().is_some(), true);
        let url = url().expect("a URL");
        assert!(url.starts_with("http://127.0.0.1:"));
        url
    };
    let token = || {
        read_json(&root, ".explainer/service/instance.json")["token"]
            .as_str()
            .expect("a token")
            .to_string()
    };
    let stop_request = |url: &str| {
        fetch(
            &format!("{url}api/service/stop"),
            "POST",
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &format!("Bearer {}", token())),
            ],
            Some("{}"),
            Duration::from_secs(30),
        )
        .expect("an answer")
        .status
    };
    let first_job = || read_json(&root, ".explainer/service/jobs.json")["jobs"][0].clone();
    let mut service = start(false);
    let mut recovered: Option<Child> = None;
    let mut capture = Value::Null;
    let mut group_id: Option<i64> = None;
    let exited = |child: &mut Child| matches!(child.try_wait(), Ok(Some(_)));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let url = ready(service.id());
        let id = uuid();
        let response = post(
            &format!("{url}api/jobs"),
            &json!({ "id": id, "selectedRequestIds": [request.id] }),
        );
        assert_eq!(response.status, 200);
        let capture_file = join(&[&tooling, "capture.json"]);
        poll(
            Duration::from_secs(10),
            || {
                std::fs::read_to_string(&capture_file)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .is_some_and(|c| c["grandchild"].is_number())
            },
            true,
        );
        capture = read_json(&tooling, "capture.json");
        write_file(&tooling, "prior.json", &capture.to_string());
        let pid = capture["pid"].as_i64().expect("a pid");
        let grandchild = capture["grandchild"].as_i64().expect("a pid");
        let attempt = first_job();
        group_id = Some(
            attempt["owner"]["process"]["groupId"]
                .as_i64()
                .unwrap_or(pid),
        );
        let group = group_id.expect("a group");
        let mut current_url = url.clone();
        let crashed = guard == "parent death" || guard == "recovery";
        if crashed {
            if guard == "recovery" {
                kill("-STOP", &group.to_string());
            }
            let _ = service.kill();
            let _ = service.wait();
            if guard == "parent death" {
                poll(
                    Duration::from_secs(5),
                    || [alive(pid), alive(grandchild)],
                    [false, false],
                );
            }
            let child = start(true);
            current_url = ready(child.id());
            recovered = Some(child);
        } else if guard == "cancelled" || guard == "superseded" {
            let fenced = post(
                &format!(
                    "{url}api/jobs/{id}/{}",
                    if guard == "cancelled" {
                        "cancel"
                    } else {
                        "supersede"
                    }
                ),
                &json!({}),
            );
            assert_eq!(fenced.status, 200);
        }
        if guard == "service stop" {
            assert_eq!(stop_request(&url), 200);
            poll(Duration::from_secs(5), || exited(&mut service), true);
            let child = start(false);
            current_url = ready(child.id());
            recovered = Some(child);
        }
        let terminal = if crashed || guard == "service stop" {
            "interrupted"
        } else if guard == "normal exit" {
            "completed"
        } else if guard == "cancelled" || guard == "superseded" {
            guard
        } else {
            "failed"
        };
        poll(
            Duration::from_secs(10),
            || first_job()["state"].clone(),
            json!(terminal),
        );
        // A terminal receipt must already be drained; polling for death here hides early finalization.
        if guard == "detached inherited pipe" {
            assert!(!alive(pid));
            assert!(
                alive(grandchild),
                "it escaped the group; held pipes cannot delay teardown"
            );
            kill("-KILL", &grandchild.to_string());
            poll(Duration::from_secs(5), || alive(grandchild), false);
        } else {
            assert_eq!([alive(pid), alive(grandchild)], [false, false]);
        }
        let finished = first_job();
        assert_eq!(finished["owner"]["process"]["groupId"], group);
        assert!(Regex::new(r"^[a-f0-9-]{36}:\d+$")
            .expect("a pattern")
            .is_match(
                finished["owner"]["process"]["startTime"]
                    .as_str()
                    .unwrap_or_default()
            ));
        let error = finished["error"].as_str().unwrap_or_default();
        if guard == "rate-limit exit" {
            assert!(error.contains("Claude is rate limited"), "{error}");
            assert!(error.contains("Claude exit code 2"), "{error}");
        }
        if guard == "timeout" {
            assert!(error.contains("timed out after 1 s"), "{error}");
        }
        write_file(&tooling, "retry", "retry");
        let retryable = terminal == "failed" || terminal == "interrupted";
        let next_id = if retryable { id.clone() } else { uuid() };
        let retry = if retryable {
            post(
                &format!("{current_url}api/jobs/{id}/retry"),
                &json!({ "expectedAttempt": 1 }),
            )
        } else {
            post(
                &format!("{current_url}api/jobs"),
                &json!({ "id": next_id, "selectedRequestIds": [request.id] }),
            )
        };
        assert_eq!(retry.status, 200);
        let next = || {
            read_json(&root, ".explainer/service/jobs.json")["jobs"]
                .as_array()
                .and_then(|jobs| jobs.iter().find(|j| j["id"] == next_id.as_str()).cloned())
                .unwrap_or(Value::Null)
        };
        poll(
            Duration::from_secs(10),
            || next()["state"].clone(),
            json!("completed"),
        );
        assert_eq!(read_json(&tooling, "capture.json")["overlap"], false);
        assert_eq!(next()["attempt"], if retryable { 2 } else { 1 });
        assert_eq!(
            read_json(&root, ".explainer/requests.json")[0]["outcome"]["status"],
            "pending"
        );
        assert_eq!(stop_request(&current_url), 200);
        let running = recovered.as_mut().unwrap_or(&mut service);
        poll(Duration::from_secs(5), || exited(running), true);
    }));
    for child in [Some(&mut service), recovered.as_mut()]
        .into_iter()
        .flatten()
    {
        if !exited(child) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    // Also clean up the orphan on the red run, including a stopped process.
    let pids = [
        group_id,
        capture["pid"].as_i64(),
        capture["grandchild"].as_i64(),
    ];
    for pid in pids.into_iter().flatten() {
        kill("-KILL", &format!("-{pid}"));
        kill("-KILL", &pid.to_string());
    }
    if let Err(panic) = outcome {
        for log in ["service.err", "recovered.err"] {
            if let Ok(text) = std::fs::read_to_string(join(&[&tooling, log])) {
                eprintln!("{log}:\n{text}");
            }
        }
        std::panic::resume_unwind(panic);
    }
}

macro_rules! guards {
    ($($name:ident: $guard:literal;)*) => {$(
        #[test]
        fn $name() {
            bounds_attempt_cleanup_and_fences_any_unsafe_retry($guard);
        }
    )*};
}

guards! {
    bounds_attempt_cleanup_after_normal_exit_and_fences_any_unsafe_retry: "normal exit";
    bounds_attempt_cleanup_after_rate_limit_exit_and_fences_any_unsafe_retry: "rate-limit exit";
    bounds_attempt_cleanup_after_timeout_and_fences_any_unsafe_retry: "timeout";
    bounds_attempt_cleanup_after_cancelled_and_fences_any_unsafe_retry: "cancelled";
    bounds_attempt_cleanup_after_superseded_and_fences_any_unsafe_retry: "superseded";
    bounds_attempt_cleanup_after_service_stop_and_fences_any_unsafe_retry: "service stop";
    bounds_attempt_cleanup_after_parent_death_and_fences_any_unsafe_retry: "parent death";
    bounds_attempt_cleanup_after_recovery_and_fences_any_unsafe_retry: "recovery";
    bounds_attempt_cleanup_after_detached_inherited_pipe_and_fences_any_unsafe_retry: "detached inherited pipe";
}

#[test]
#[ignore = "needs a seam to fail the service's read of /proc/sys/kernel/random/boot_id: TypeScript preloads a Node module"]
fn bounds_attempt_cleanup_after_identity_read_failure_and_fences_any_unsafe_retry() {}

#[test]
#[ignore = "needs a seam to hang the service's read of /proc/sys/kernel/random/boot_id: TypeScript preloads a Node module"]
fn bounds_attempt_cleanup_after_cleanup_deadline_and_fences_any_unsafe_retry() {}

#[test]
#[ignore = "needs a seam to hang the service's read of /proc/sys/kernel/random/boot_id: TypeScript preloads a Node module"]
fn bounds_attempt_cleanup_after_shutdown_cleanup_deadline_and_fences_any_unsafe_retry() {}

// ─── the adapter in-process ─────────────────────────────────────────────────────────────────────

#[test]
fn writes_a_validated_reviewable_revision_without_changing_the_guide_or_outcomes() {
    if !common::node_allowed() {
        return;
    }
    let Setup {
        root,
        ctx,
        skill_dir,
        tooling,
        instance_id,
        request,
        ..
    } = setup(VALID, false);
    let original = read_file(&root, ".explainer/demo.explainer.json");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(claude_runner(&ctx, options(&skill_dir, None))),
        None,
    )
    .expect("jobs");
    let submitted = submit(&jobs, "demo", &request.id, json!({}));
    let id = id_of(&submitted);
    eventually(
        || {
            let current = jobs.get("demo", &id).expect("the job");
            (current["state"].clone(), current["error"].clone())
        },
        (json!("completed"), Value::Null),
    );
    let run = submitted["input"]["revisionRunId"].as_str().expect("a run");
    let journal = read_json(&root, &format!(".explainer/revisions/{run}/run.json"));
    assert_eq!(journal["state"], "proposed");
    assert_eq!(journal["serviceJob"]["id"], id.as_str());
    let completed = jobs.get("demo", &id).expect("the job");
    let reviewed = jobs
        .review(
            "demo",
            &id,
            &JobReview {
                attempt_id: completed["owner"]["attemptId"]
                    .as_str()
                    .expect("an attempt")
                    .to_string(),
                decisions: Some(
                    json!([{ "id": request.id, "status": "addressed", "reason": "Checked the proposal." }]),
                ),
                ..JobReview::default()
            },
        )
        .expect("a review");
    assert_eq!(reviewed["state"], "reviewed");
    jobs.fence("demo", &id, "superseded").expect("fenced");
    let accepted = xpl(&root, &["revise", "demo", "--run", run, "--accept"]);
    assert_eq!(accepted.code, 1);
    assert!(accepted
        .err
        .contains("manual --accept cannot bypass cancellation or supersession"));
    assert_eq!(
        journal["proposals"][0]["patch"]["nodes"][0]["summary"],
        "Stores jobs until a worker claims them."
    );
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), original);
    assert_eq!(
        read_json(&root, ".explainer/requests.json")[0]["outcome"]["status"],
        "pending"
    );
    let capture = read_json(&tooling, "capture.json");
    let args: Vec<&str> = capture["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let after = |flag: &str| args[args.iter().position(|a| *a == flag).expect("the flag") + 1];
    assert!(args.contains(&"--print"));
    assert!(args.contains(&"--restricted"));
    assert_eq!(after("--permission-mode"), "dontAsk");
    assert_eq!(after("--tools"), "Read,Glob,Grep,Write");
    let settings: Value = serde_json::from_str(after("--settings")).expect("JSON");
    assert_eq!(settings["disableAllHooks"], true);
    assert_eq!(
        settings["permissions"]["allow"],
        json!([format!(
            "Edit(/{})",
            capture["output"].as_str().expect("an output")
        )])
    );
    assert_ne!(capture["cwd"], root.as_str());
    assert!(capture["prompt"]
        .as_str()
        .is_some_and(|prompt| prompt.contains(&skill_dir)));
    jobs.close().expect("closed");
}

#[test]
fn creates_a_guide_proposal_from_an_initialized_empty_guide_through_the_same_revision_journal() {
    if !common::node_allowed() {
        return;
    }
    let body = "fs.writeFileSync(output,JSON.stringify([{id:'request-original',patch:{nodes:[{id:'file:src/queue.ts',summary:'Stores jobs until a worker claims them.'}],views:[{id:'view:creation',type:'graph',title:'Queue',scope:{root:'repo',depth:1},edgeKinds:[],stubs:{mode:'none'},include:['file:src/queue.ts']}]}}]));console.log(JSON.stringify({is_error:false,result:'Creation proposal written'}));";
    let Setup {
        root,
        ctx,
        skill_dir,
        instance_id,
        request,
        name,
        ..
    } = setup(body, true);
    let original = read_file(&root, ".explainer/creation.explainer.json");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(claude_runner(&ctx, options(&skill_dir, None))),
        None,
    )
    .expect("jobs");
    let job = submit(
        &jobs,
        &name,
        &request.id,
        json!({ "include": ["view:creation"] }),
    );
    let id = id_of(&job);
    eventually(
        || {
            let current = jobs.get(&name, &id).expect("the job");
            (current["state"].clone(), current["error"].clone())
        },
        (json!("completed"), Value::Null),
    );
    let run = job["input"]["revisionRunId"].as_str().expect("a run");
    let journal = read_json(&root, &format!(".explainer/revisions/{run}/run.json"));
    assert_eq!(journal["previous"]["views"], json!([]));
    assert_eq!(
        journal["proposals"][0]["patch"]["views"][0]["id"],
        "view:creation"
    );
    assert_eq!(journal["state"], "proposed");
    assert_eq!(
        read_file(&root, ".explainer/creation.explainer.json"),
        original
    );
    jobs.close().expect("closed");
}

fn reports_as_a_failed_job_without_modifying_guide_or_outcomes(body: &str, message: &str) {
    if !common::node_allowed() {
        return;
    }
    let Setup {
        root,
        ctx,
        skill_dir,
        instance_id,
        request,
        ..
    } = setup(body, false);
    let original = read_file(&root, ".explainer/demo.explainer.json");
    let requests = read_file(&root, ".explainer/requests.json");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(claude_runner(&ctx, options(&skill_dir, None))),
        None,
    )
    .expect("jobs");
    let id = id_of(&submit(&jobs, "demo", &request.id, json!({})));
    eventually(|| field(&jobs, "demo", &id, "state"), json!("failed"));
    let error = field(&jobs, "demo", &id, "error");
    assert!(
        error.as_str().is_some_and(|error| error.contains(message)),
        "{error}"
    );
    assert_eq!(field(&jobs, "demo", &id, "result"), Value::Null);
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), original);
    assert_eq!(read_file(&root, ".explainer/requests.json"), requests);
    jobs.close().expect("closed");
}

macro_rules! failures {
    ($($name:ident: $body:expr, $message:literal;)*) => {$(
        #[test]
        fn $name() {
            reports_as_a_failed_job_without_modifying_guide_or_outcomes($body, $message);
        }
    )*};
}

failures! {
    reports_plain_authentication_error_as_a_failed_job_without_modifying_guide_or_outcomes:
        "console.log('Not logged in');", "Claude authentication failed";
    reports_malformed_output_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.writeFileSync(output,'{invalid');console.log('{}');", "proposal contains invalid JSON";
    reports_authentication_as_a_failed_job_without_modifying_guide_or_outcomes:
        "console.log(JSON.stringify({is_error:true,result:'Not logged in: 401'}));", "Claude authentication failed";
    reports_rate_limit_as_a_failed_job_without_modifying_guide_or_outcomes:
        "console.error('Rate limit 429');process.exitCode=1;", "Claude is rate limited";
    reports_missing_output_as_a_failed_job_without_modifying_guide_or_outcomes:
        "console.log(JSON.stringify({is_error:false,result:'Could not write'}));", "produced no proposal file";
    reports_wrong_selection_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.writeFileSync(output,JSON.stringify([{id:'unselected',patch:{}}]));console.log('{}');", "one proposal per selected request";
    reports_invalid_anchor_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.writeFileSync(output,JSON.stringify([{id:'request-original',patch:{nodes:[{id:'file:src/queue.ts',anchors:[{file:'missing.ts',span:{from:1,to:2}}]}]}}]));console.log('{}');", "revision patch rejected";
    reports_scope_escape_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.writeFileSync(output,JSON.stringify([{id:'request-original',patch:{nodes:[{id:'file:src/worker.ts',summary:'Out of scope.'}]}}]));console.log('{}');", "outside its selected scope";
    reports_unfinished_output_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.writeFileSync(output,JSON.stringify([{id:'request-original',patch:{nodes:[{id:'file:src/queue.ts',summary:'TODO explain this'}]}}]));console.log('{}');", "not ready for review";
    reports_symlink_output_as_a_failed_job_without_modifying_guide_or_outcomes:
        "fs.symlinkSync(process.env.STUB_CAPTURE,output);console.log('{}');", "regular owned file";
}

#[test]
fn fails_when_claude_is_absent_from_path_instead_of_guessing_authentication_from_version() {
    if !common::node_allowed() {
        return;
    }
    let Setup {
        root,
        ctx,
        skill_dir,
        tooling,
        instance_id,
        request,
        ..
    } = setup(VALID, false);
    std::fs::remove_file(join(&[&tooling, "claude"])).expect("removed");
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(claude_runner(&ctx, options(&skill_dir, None))),
        None,
    )
    .expect("jobs");
    let job = submit(&jobs, "demo", &request.id, json!({}));
    let id = id_of(&job);
    eventually(|| field(&jobs, "demo", &id, "state"), json!("failed"));
    assert!(field(&jobs, "demo", &id, "error")
        .as_str()
        .is_some_and(|error| error.contains("not installed on PATH")));
    let run = job["input"]["revisionRunId"].as_str().expect("a run");
    assert_eq!(
        read_json(&root, &format!(".explainer/revisions/{run}/run.json"))["state"],
        "selected"
    );
    jobs.close().expect("closed");
}

fn kills_child_and_never_journals_its_already_written_output(action: &str) {
    if !common::node_allowed() {
        return;
    }
    let Setup {
        root,
        ctx,
        skill_dir,
        tooling,
        instance_id,
        request,
        ..
    } = setup(&format!("{VALID}\nsetInterval(()=>{{}},1000);"), false);
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        Some(claude_runner(
            &ctx,
            options(
                &skill_dir,
                Some(if action == "timeout" { 1000 } else { 5000 }),
            ),
        )),
        None,
    )
    .expect("jobs");
    let job = submit(&jobs, "demo", &request.id, json!({}));
    let id = id_of(&job);
    let capture_file = join(&[&tooling, "capture.json"]);
    eventually(|| Path::new(&capture_file).exists(), true);
    let capture = read_json(&tooling, "capture.json");
    let output = capture["output"].as_str().expect("an output").to_string();
    eventually(|| Path::new(&output).exists(), true);
    if action == "timeout" {
        // Observe the configured deadline before checking death; a one-second poll would race it.
        poll(
            Duration::from_secs(3),
            || field(&jobs, "demo", &id, "state"),
            json!("failed"),
        );
    } else {
        jobs.fence("demo", &id, action).expect("fenced");
    }
    let pid = capture["pid"].as_i64().expect("a pid");
    eventually(|| !alive(pid), true);
    let stored = jobs.get("demo", &id).expect("the job");
    assert_eq!(stored["result"], Value::Null);
    if action == "timeout" {
        assert!(stored["error"]
            .as_str()
            .is_some_and(|error| error.contains("timed out after 1 s")));
    } else {
        assert_eq!(stored["state"], action);
    }
    let cwd = capture["cwd"].as_str().expect("a cwd").to_string();
    eventually(|| Path::new(&cwd).exists(), false);
    let run = job["input"]["revisionRunId"].as_str().expect("a run");
    assert_eq!(
        read_json(&root, &format!(".explainer/revisions/{run}/run.json"))["state"],
        "selected"
    );
    jobs.close().expect("closed");
}

#[test]
fn kills_cancelled_child_and_never_journals_its_already_written_output() {
    kills_child_and_never_journals_its_already_written_output("cancelled");
}

#[test]
fn kills_superseded_child_and_never_journals_its_already_written_output() {
    kills_child_and_never_journals_its_already_written_output("superseded");
}

#[test]
fn kills_timeout_child_and_never_journals_its_already_written_output() {
    kills_child_and_never_journals_its_already_written_output("timeout");
}

#[test]
fn uses_the_installed_claude_process_adapter_for_frozen_source_linked_answers_without_a_revision_journal(
) {
    if !common::node_allowed() {
        return;
    }
    let body = "const input=JSON.parse(fs.readFileSync('input.json','utf8')); const source=input.sources.find(s=>s.file==='src/queue.ts' && s.side==='head'); fs.writeFileSync(output, JSON.stringify({text:'Queue holds pending jobs.',references:[{file:source.file,side:source.side,fromLine:1,toLine:1,quote:source.text.split(/\\r?\\n/)[0]}]})); console.log(JSON.stringify({is_error:false,result:'Answer written'}));";
    let Setup {
        root,
        ctx,
        skill_dir,
        tooling,
        instance_id,
        request,
        ..
    } = setup(body, false);
    let question = append(
        &root,
        spread(&request, json!({ "id": "question-1", "kind": "explain" })),
    );
    let jobs = open_jobs(
        &ctx,
        &instance_id,
        None,
        Some(claude_answer_runner(&ctx, options(&skill_dir, None))),
    )
    .expect("jobs");
    let before = read_file(&root, ".explainer/demo.explainer.json");
    let job = jobs
        .submit_answer(
            "demo",
            &map(json!({ "id": uuid(), "requestId": question.id })),
        )
        .expect("a job");
    let id = id_of(&job);
    poll(
        Duration::from_secs(5),
        || jobs.get_answer("demo", &id).expect("the job")["state"].clone(),
        json!("completed"),
    );
    assert_eq!(
        jobs.get_answer("demo", &id).expect("the job")["result"]["text"],
        "Queue holds pending jobs."
    );
    let capture = read_json(&tooling, "capture.json");
    let prompt = capture["prompt"].as_str().expect("a prompt");
    assert!(prompt.contains("Use only the recorded sources"));
    assert!(prompt.contains("No patches, guide changes or author outcome decisions"));
    assert!(capture["output"]
        .as_str()
        .is_some_and(|output| output.ends_with("/answer.json")));
    assert!(capture["args"]
        .as_array()
        .is_some_and(|args| args.contains(&json!("--restricted"))));
    assert!(!Path::new(&join(&[&root, ".explainer/revisions"])).exists());
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), before);
    jobs.close().expect("closed");
}

// ─── the prompt of a background live run ────────────────────────────────────────────────────────

fn live_run(unassigned: &[&str], change: bool) -> LiveRun {
    LiveRun {
        root: "/r".to_string(),
        guide_path: "/r/.explainer/live.explainer.json".to_string(),
        base: Some("a".repeat(40)),
        change: change.then(
            || json!({ "base": "a".repeat(40), "head": "wt-1", "worktree": true, "files": [] }),
        ),
        before: Default::default(),
        findings: Vec::new(),
        unassigned: unassigned.iter().map(|f| (*f).to_string()).collect(),
    }
}

#[test]
fn asks_for_the_design_level_of_a_change_and_names_the_added_files_no_design_box_holds() {
    let place = LiveWhere {
        output: "/t/patch.json",
        skill_dir: "/s",
        root: "/r",
        before: "/t/before",
    };
    let prompt = live_agent_prompt(
        &live_run(&["src/retry/policy.ts", "src/retry/clock.ts"], true),
        &place,
    );
    assert!(prompt.contains(
        "When the change spans two or more parts, write or refresh the design level (reference/live.md, \"The design level\"): grp:design-<slug> boxes with members, view:design, and the steps design and design-<slug>."
    ));
    assert!(prompt.contains(
        "These added files are in no design box: src/retry/policy.ts, src/retry/clock.ts."
    ));
    let none = live_agent_prompt(&live_run(&[], false), &place);
    assert!(none.contains("It records no change: write the TODO texts only, and no tour."));
    assert!(!none.contains("design"));
}

// Not in the TypeScript file: found by rust/parity (`live --once --backend claude --skill-dir <missing>`).
// claude-runner.ts calls `realpath` of node:fs/promises, whose error names the whole path as given;
// `realpathSync` would name the first missing part (`lstat '<dir>'`).
#[test]
fn names_the_whole_missing_skill_folder_as_the_async_realpath_does() {
    let tooling = make_temp_dir();
    let missing = join(&[&tooling, "absent", "skill"]);
    let ctx = quiet_ctx(&tooling, process_env());
    let agent = claude_live_agent(&ctx, options(&missing, None));
    let signal = AbortController::new().signal;
    let error = agent(&live_run(&[], false), &signal).expect_err("no skill");
    assert_eq!(
        error.message,
        format!(
            "the installed code-explainer skill is missing: ENOENT: no such file or directory, realpath '{missing}'. Run `xpl skill install`, or pass `xpl live --skill-dir <folder>`."
        )
    );
}
