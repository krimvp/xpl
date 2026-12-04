//! The SCIP cases recorded from the TypeScript tests, replayed on the Rust port.
//!
//! `packages/indexer/test/scip-map.test.ts`, `scip-artifact.test.ts`, `java-scip.test.ts` and the block
//! "buildIndex with the SCIP resolvers" of `scip-run.test.ts` build a repository with `buildIndex` and the
//! real language packs, then assert on the index. This crate has neither yet, so each `it(...)` is one test
//! here that replays what the TypeScript test gave `mapScip` or a provider (`tests/golden/scip/record.ts`
//! wrote it down while the vitest file ran) and compares everything that came back: the whole result as JSON,
//! the warnings, the `classify` and `readText` calls, and for a tool run the command, its arguments, working
//! directory, environment and the files written for it. That covers the literals of the TypeScript
//! assertions that are about `mapScip` and the providers. What `java-scip.test.ts` and the `buildIndex`
//! block of `scip-run.test.ts` assert about the built index is tested on `build_index` in tests/java_scip.rs
//! and tests/scip_run.rs. What `scip-map.test.ts` and `scip-artifact.test.ts` assert about the built index
//! is not ported yet.
//!
//! `tests/golden/scip/regenerate.sh` rewrites the recorded cases.

mod common;

use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use common::scip::{base64, Replay};
use common::{empty_dir, golden_dir, sorted_keys};
use indexmap::IndexMap;
use serde_json::Value;
use xpl_core::util::json_stringify;
use xpl_core::Error;
use xpl_indexer::providers::IndexProvider;
use xpl_indexer::scip::artifact::{scip_artifact_provider, ScipArtifactOptions};
use xpl_indexer::scip::map::{document_path, map_scip, MapInput, ScipSource};
use xpl_indexer::scip::resolvers::{
    scip_go_provider, scip_python_provider, scip_typescript_provider, ScipOptions,
};
use xpl_indexer::scip::run::{process_env, CommandOptions, CommandResult, CommandRunner, Env};

/// The records of `tests/golden/scip/<file>.json`.
fn records(file: &str) -> &'static [Value] {
    static FILES: OnceLock<Mutex<HashMap<String, &'static [Value]>>> = OnceLock::new();
    let mut files = FILES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    files.entry(file.to_string()).or_insert_with(|| {
        let path = golden_dir().join("scip").join(format!("{file}.json"));
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let list: Vec<Value> = serde_json::from_str(&text).expect("the recorded cases");
        Vec::leak(list)
    })
}

/// Replay every call the TypeScript test `test` of `file` made. Returns how many there were.
fn replay(file: &str, test: &str) -> usize {
    let mut count = 0;
    for record in records(file) {
        if record["test"] != test {
            continue;
        }
        count += match record["kind"].as_str() {
            Some("map") => replay_map(record),
            Some("artifact") => replay_artifact(record),
            _ => replay_resolver(record),
        };
    }
    count
}

/// The same JSON, whatever the order of the keys of an object: the objects compared here live in memory
/// (a `Range` is `{startLine, endLine, startCol, endCol}` in one place of the TypeScript and in another order
/// elsewhere), and what is written to an index gets its key order from the writer.
fn same_json(actual: &Value, expected: &Value, what: &str) {
    let (actual, expected) = (
        json_stringify(&sorted_keys(actual)),
        json_stringify(&sorted_keys(expected)),
    );
    assert!(
        actual == expected,
        "{what} differs\n  rust:       {actual}\n  typescript: {expected}"
    );
}

/// The same JSON, key order included.
fn same_text(actual: &Value, expected: &Value, what: &str) {
    let (actual, expected) = (json_stringify(actual), json_stringify(expected));
    assert!(
        actual == expected,
        "{what} differs\n  rust:       {actual}\n  typescript: {expected}"
    );
}

fn replay_map(record: &Value) -> usize {
    let replay = Replay::new(record, None);
    let sources: Vec<ScipSource> =
        serde_json::from_value(record["scip"].clone()).expect("the SCIP sources");
    let (result, log) = replay.run(|input| {
        map_scip(MapInput {
            root: input.root,
            languages: input.languages,
            files: input.files,
            lookup: input.lookup,
            read_text: input.read_text,
            classify: input.classify,
            warn: input.warn,
            sources: &sources,
        })
    });
    assert_eq!(log, Replay::recorded(record));
    let result = serde_json::to_value(&result).expect("a result as JSON");
    same_json(&result, &record["result"], "the result of mapScip");
    1
}

fn replay_artifact(record: &Value) -> usize {
    let options = &record["options"];
    let provider = scip_artifact_provider(ScipArtifactOptions {
        artifact: base64(options["artifact"].as_str().unwrap_or("")),
        manifest: options.get("manifest").cloned(),
        languages: options
            .get("languages")
            .map(|languages| serde_json::from_value(languages.clone()).expect("languages")),
    });
    let provider = match provider {
        Ok(provider) => {
            assert_eq!(record.get("error"), None, "TypeScript rejects the artifact");
            provider
        }
        Err(error) => {
            assert_eq!(Some(error.message.as_str()), record["error"].as_str());
            return 1;
        }
    };
    let calls = record["calls"].as_array().expect("calls");
    for call in calls {
        let replay = Replay::new(call, None);
        let (output, log) = replay.run(|input| provider.analyze(input));
        compare_call(call, output, log, &|value| value);
    }
    calls.len()
}

/// Compare what `analyze` gave with the recorded call. `rename` writes this run's paths the recorded way.
fn compare_call(
    call: &Value,
    output: Result<xpl_indexer::providers::ProviderOutput, Error>,
    mut log: common::scip::ReplayLog,
    rename: &dyn Fn(String) -> String,
) {
    log.warnings = log.warnings.into_iter().map(rename).collect();
    assert_eq!(log, Replay::recorded(call));
    match output {
        Ok(output) => {
            assert_eq!(call.get("error"), None, "TypeScript fails here");
            let text = rename(json_stringify(
                &serde_json::to_value(&output).expect("an output as JSON"),
            ));
            let output: Value = serde_json::from_str(&text).expect("JSON");
            same_json(&output, &call["output"], "the provider output");
            // a report is written to the index with the keys in this order
            same_text(
                &output["analysis"],
                &call["output"]["analysis"],
                "the analysis",
            );
        }
        Err(error) => assert_eq!(Some(rename(error.message).as_str()), call["error"].as_str()),
    }
}

/// What the environment `env` adds to `base`, the way `record.ts` writes it: changed and new variables with
/// their value, removed ones with `null`.
fn env_delta(env: &Env, base: &Env, ignore: &[&str]) -> Value {
    let mut delta = serde_json::Map::new();
    for (name, value) in env {
        if base.get(name) != Some(value) && !ignore.contains(&name.as_str()) {
            delta.insert(name.clone(), Value::String(value.clone()));
        }
    }
    for name in base.keys() {
        if !env.contains_key(name) && !ignore.contains(&name.as_str()) {
            delta.insert(name.clone(), Value::Null);
        }
    }
    Value::Object(delta)
}

/// The files below `dir` the way `record.ts` lists them.
fn tree(dir: &str, prefix: &str, rename: &dyn Fn(String) -> String, rows: &mut Vec<Value>) {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    // JavaScript's default sort: by UTF-16 code units
    names.sort_by(|a, b| xpl_core::util::cmp(a, b));
    for name in names {
        let path = format!("{dir}/{name}");
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path).expect("a link target");
            rows.push(serde_json::json!({ "path": format!("{prefix}{name}"), "link": target.to_string_lossy() }));
        } else if meta.is_dir() {
            tree(&path, &format!("{prefix}{name}/"), rename, rows);
        } else if meta.is_file() {
            let bytes = fs::read(&path).expect("a file");
            match String::from_utf8(bytes) {
                Ok(text) => rows.push(
                    serde_json::json!({ "path": format!("{prefix}{name}"), "text": rename(text) }),
                ),
                Err(_) => rows
                    .push(serde_json::json!({ "path": format!("{prefix}{name}"), "base64": "" })),
            }
        }
    }
}

/// Write the recorded files of a root.
fn write_tree(root: &str, rows: &Value) {
    for row in rows.as_array().expect("a tree") {
        let path = format!("{root}/{}", row["path"].as_str().expect("a path"));
        if let Some(parent) = std::path::Path::new(&path).parent() {
            fs::create_dir_all(parent).expect("a directory");
        }
        if let Some(link) = row["link"].as_str() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(link, &path).expect("a link");
        } else if let Some(text) = row["text"].as_str() {
            fs::write(&path, text).expect("a file");
        } else {
            fs::write(&path, base64(row["base64"].as_str().unwrap_or(""))).expect("a file");
        }
    }
}

/// A number the way JSON has it when it is whole: `600000`, not `600000.0`.
fn whole(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9e15 {
        serde_json::json!(number as i64)
    } else {
        serde_json::json!(number)
    }
}

/// Variables that copy the environment of the process when the options name none: they differ between the
/// process that recorded and this one.
const INHERITED: [&str; 3] = ["NODE_OPTIONS", "PYTHONPATH", "GOFLAGS"];

fn replay_resolver(record: &Value) -> usize {
    let options = &record["options"];
    if options["run"] != true {
        // "real processes": the test runs whatever `npx` and `go` the machine has
        return 0;
    }
    let calls = record["calls"].as_array().expect("calls");
    assert!(calls.len() <= 1, "a provider that is asked twice");
    let Some(call) = calls.first() else {
        return 0;
    };
    let root_dir = empty_dir();
    let root = root_dir.path().to_string();
    // the name of the root is a project name (scip-python): `$NAME` in the record
    let name = root.rsplit('/').next().unwrap_or("").to_string();
    write_tree(&root, &call["tree"]);
    let temp_root = empty_dir();
    let env: Option<Env> = options.get("env").map(|env| {
        let env: IndexMap<String, String> = serde_json::from_value(env.clone()).expect("env");
        env
    });
    let base = env.clone().unwrap_or_else(process_env);
    let ignore: &[&str] = if env.is_none() { &INHERITED } else { &[] };
    let runs: Vec<Value> = record["runs"].as_array().cloned().unwrap_or_default();
    // what the runner saw that TypeScript's did not, and how many runs there were
    let seen: Arc<Mutex<(usize, Vec<String>)>> = Arc::default();
    let temp: Arc<Mutex<Option<String>>> = Arc::default();
    let runner: CommandRunner = {
        let (seen, temp, root, base) = (seen.clone(), temp.clone(), root.clone(), base.clone());
        let name = name.clone();
        let ignore: Vec<&'static str> = ignore.to_vec();
        Arc::new(
            move |command: &str, args: &[String], options: &CommandOptions<'_>| {
                let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                let index = seen.0;
                seen.0 += 1;
                let Some(run) = runs.get(index) else {
                    seen.1
                        .push(format!("run {index}: TypeScript did not run {command}"));
                    return Err(Error::new("not recorded"));
                };
                let output = args
                    .iter()
                    .position(|a| a == "--output")
                    .and_then(|at| args.get(at + 1))
                    .cloned();
                let dir = output
                    .as_deref()
                    .and_then(|o| o.rsplit_once('/'))
                    .map(|(d, _)| d.to_string());
                if let Some(dir) = &dir {
                    *temp.lock().unwrap_or_else(PoisonError::into_inner) = Some(dir.clone());
                }
                let rename = |text: String| -> String {
                    let text = match &dir {
                        Some(dir) => text.replace(dir.as_str(), "$TMP"),
                        None => text,
                    };
                    text.replace(root.as_str(), "$ROOT")
                        .replace(name.as_str(), "$NAME")
                };
                let mut given = Vec::new();
                if let Some(dir) = &dir {
                    tree(dir, "", &rename, &mut given);
                }
                let mut expected_env = run["env"].clone();
                if let Some(expected) = expected_env.as_object_mut() {
                    expected.retain(|name, _| !ignore.contains(&name.as_str()));
                }
                let mut expected_given = run["given"].clone();
                // a file that is not text is compared by its presence
                for row in expected_given.as_array_mut().into_iter().flatten() {
                    if row.get("base64").is_some() {
                        row["base64"] = Value::String(String::new());
                    }
                }
                let rename_value = |value: Value| -> Value {
                    serde_json::from_str(&rename(value.to_string())).expect("JSON")
                };
                let actual = serde_json::json!({
                    "command": command,
                    "args": rename_value(serde_json::json!(args)),
                    "cwd": rename(options.cwd.to_string()),
                    "env": rename_value(env_delta(options.env, &base, &ignore)),
                    "timeoutMs": whole(options.timeout_ms),
                    "given": given,
                });
                let expected = serde_json::json!({
                    "command": run["command"],
                    "args": run["args"],
                    "cwd": run["cwd"],
                    "env": expected_env,
                    "timeoutMs": run["timeoutMs"],
                    "given": expected_given,
                });
                if actual != expected {
                    seen.1.push(format!(
                        "run {index} differs\n  rust:       {actual}\n  typescript: {expected}"
                    ));
                }
                if let (Some(output), Some(bytes)) = (&output, run["output"].as_str()) {
                    fs::write(output, base64(bytes)).expect("the index of the tool");
                }
                if let Some(error) = run["error"].as_str() {
                    return Err(Error::new(error));
                }
                let result = &run["result"];
                Ok(CommandResult {
                    code: result["code"].as_i64(),
                    stdout: result["stdout"].as_str().unwrap_or("").to_string(),
                    stderr: result["stderr"].as_str().unwrap_or("").to_string(),
                    timed_out: result["timedOut"].as_bool().unwrap_or(false),
                })
            },
        )
    };
    let scip_options = ScipOptions {
        timeout_ms: options["timeoutMs"].as_f64(),
        run: Some(runner),
        temp_root: Some(temp_root.path().to_string()),
        env,
    };
    let provider: Arc<dyn IndexProvider> = match record["kind"].as_str() {
        Some("scip-typescript") => scip_typescript_provider(scip_options),
        Some("scip-python") => scip_python_provider(scip_options),
        Some("scip-go") => scip_go_provider(scip_options),
        other => panic!("a record of kind {other:?}"),
    };
    let replay = Replay::new(call, Some(&root));
    let (output, log) = replay.run(|input| provider.analyze(input));
    let temp = temp.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let rename = |text: String| -> String {
        let text = match &temp {
            Some(temp) => text.replace(temp.as_str(), "$TMP"),
            None => text,
        };
        text.replace(root.as_str(), "$ROOT")
            .replace(name.as_str(), "$NAME")
    };
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(seen.1.is_empty(), "{}", seen.1.join("\n"));
    assert_eq!(
        seen.0,
        record["runs"].as_array().map_or(0, Vec::len),
        "tool runs"
    );
    compare_call(call, output, log, &rename);
    // the temp directory of the tools is gone
    let left: Vec<_> = fs::read_dir(temp_root.path())
        .expect("the temp root")
        .collect();
    assert!(left.is_empty(), "left in the temp root: {left:?}");
    1
}

// ─── packages/indexer/test/scip-map.test.ts ───

#[test]
fn map_maps_calls_imports_and_type_references_with_innermost_from_to_symbols() {
    assert!(replay("scip-map", "mapScip: references from occurrences > maps calls, imports and type references with innermost from/to symbols") > 0);
}

#[test]
fn map_classifies_imports_by_the_syntax_of_the_statement_import_type_and_type_x_are_type_references(
) {
    assert!(replay("scip-map", "mapScip: references from occurrences > classifies imports by the syntax of the statement: `import type` and `{ type X }` are type references") > 0);
}

#[test]
fn map_takes_kind_and_site_from_the_language_pack_the_whole_multi_line_call_expression() {
    assert!(replay("scip-map", "mapScip: references from occurrences > takes kind and site from the language pack (the whole multi-line call expression)") > 0);
}

#[test]
fn map_keeps_plain_reads_of_fields_as_read_references_at_the_member_expression_but_no_parameter_property(
) {
    assert!(replay("scip-map", "mapScip: references from occurrences > keeps plain reads of fields as `read` references, at the member expression, but no parameter property") > 0);
}

#[test]
fn map_returns_the_references_sorted_and_deduplicated() {
    assert!(
        replay(
            "scip-map",
            "mapScip: references from occurrences > returns the references sorted and deduplicated"
        ) > 0
    );
}

#[test]
fn map_reports_the_stats_and_the_files_no_document_described() {
    assert!(replay("scip-map", "mapScip: references from occurrences > reports the stats and the files no document described") > 0);
}

#[test]
fn map_falls_back_to_the_kinds_the_roles_and_symbols_give_when_classifysite_throws() {
    assert!(replay("scip-map", "mapScip: a language pack that fails > falls back to the kinds the roles and symbols give when classifySite throws") > 0);
}

#[test]
fn map_warns_and_keeps_the_fallback_kinds_of_a_file_the_pack_cannot_parse_without_losing_the_others(
) {
    assert!(replay("scip-map", "mapScip: a language pack that fails > warns and keeps the fallback kinds of a file the pack cannot parse, without losing the others") > 0);
}

#[test]
fn map_skips_symbols_defined_outside_the_repository() {
    assert!(
        replay(
            "scip-map",
            "mapScip: targets > skips symbols defined outside the repository"
        ) > 0
    );
}

#[test]
fn map_resolves_local_symbols_only_when_they_are_symbols_of_ours_nested_functions_not_variables_or_parameters(
) {
    assert!(replay("scip-map", "mapScip: targets > resolves local symbols only when they are symbols of ours (nested functions), not variables or parameters") > 0);
}

#[test]
fn map_reports_a_file_whose_positions_do_not_fit_it_as_misplaced_and_calls_of_what_it_defines_as_blind(
) {
    assert!(replay("scip-map", "mapScip: targets > reports a file whose positions do not fit it as misplaced, and calls of what it defines as blind") > 0);
}

#[test]
fn map_typescript_a_name_imported_from_a_module_the_tool_could_not_find_a_package_s_own_name_is_blind(
) {
    assert!(replay("scip-map", "mapScip: targets > TypeScript: a name imported from a module the tool could not find (a package's own name) is blind") > 0);
}

#[test]
fn map_a_local_declared_in_a_function_with_the_function_s_own_name_is_not_the_function_no_invented_recursion(
) {
    assert!(replay("scip-map", "mapScip: targets > a local declared in a function with the function's own name is not the function: no invented recursion") > 0);
}

#[test]
fn map_does_not_attribute_definitions_nested_in_another_symbol_to_that_symbol_python_style_instance_attributes(
) {
    assert!(replay("scip-map", "mapScip: targets > does not attribute definitions nested in another symbol to that symbol (Python-style instance attributes)") > 0);
}

#[test]
fn map_python_a_call_x_name_whose_target_is_named_otherwise_is_left_to_the_heuristic_resolver_of_a_symbol_defined(
) {
    assert!(replay("scip-map", "mapScip: targets > Python: a call `x.Name()` whose target is named otherwise is left to the heuristic resolver; of a symbol defined twice, the one nested around the call, else the one at its own path") > 0);
}

#[test]
fn map_python_a_dunder_the_indexer_defines_at_the_class_name_doc_is_not_the_class() {
    assert!(replay("scip-map", "mapScip: targets > Python: a dunder the indexer defines at the class name (`__doc__`) is not the class") > 0);
}

#[test]
fn map_finds_the_implementation_of_overloaded_functions_several_definitions_of_one_symbol_or_one_per_signature(
) {
    assert!(replay("scip-map", "mapScip: targets > finds the implementation of overloaded functions (several definitions of one symbol, or one per signature)") > 0);
}

#[test]
fn map_uses_the_first_defining_file_for_a_module_defined_in_several_files_go_packages() {
    assert!(replay("scip-map", "mapScip: targets > uses the first defining file for a module defined in several files (Go packages)") > 0);
}

#[test]
fn map_drops_references_to_module_symbols_that_are_not_import_specifiers() {
    assert!(
        replay(
            "scip-map",
            "mapScip: targets > drops references to module symbols that are not import specifiers"
        ) > 0
    );
}

#[test]
fn map_re_exports_export_from_and_side_effect_imports_become_imports_of_the_module_scope() {
    assert!(replay("scip-map", "mapScip: module imports > re-exports (`export * from`) and side-effect imports become imports of the module scope") > 0);
}

#[test]
fn map_a_reference_to_a_module_that_is_not_a_quoted_specifier_is_an_import_only_when_the_indexer_says_so(
) {
    assert!(replay("scip-map", "mapScip: module imports > a reference to a module that is not a quoted specifier is an import only when the indexer says so") > 0);
}

#[test]
fn map_from_import_cli_scip_python_names_the_module_relative_to_the_importer_reaches_its_sibling() {
    assert!(replay("scip-map", "mapScip: module imports > `from . import cli` (scip-python names the module relative to the importer) reaches its sibling") > 0);
}

#[test]
fn map_a_module_scope_never_references_itself() {
    assert!(
        replay(
            "scip-map",
            "mapScip: module imports > a module scope never references itself"
        ) > 0
    );
}

#[test]
fn map_type_like_symbols_in_value_positions_become_type_refs_at_the_occurrence() {
    assert!(replay("scip-map", "mapScip: fallback kinds > type-like symbols in value positions become type-refs, at the occurrence") > 0);
}

#[test]
fn map_role_import_gives_an_import_role_writeaccess_a_write() {
    assert!(
        replay(
            "scip-map",
            "mapScip: fallback kinds > role Import gives an import, role WriteAccess a write"
        ) > 0
    );
}

#[test]
fn map_a_function_value_remains_a_read_including_its_own_name_it_does_not_establish_recursion() {
    assert!(replay("scip-map", "mapScip: fallback kinds > a function value remains a read, including its own name; it does not establish recursion") > 0);
}

#[test]
fn map_a_plain_read_of_a_variable_is_a_read_the_pack_says_it_is_one_the_symbol_says_it_is_a_variable(
) {
    assert!(replay("scip-map", "mapScip: fallback kinds > a plain read of a variable is a `read` (the pack says it is one, the symbol says it is a variable)") > 0);
}

#[test]
fn map_turns_relationships_into_implements_references_from_the_implementer_s_definition() {
    assert!(replay("scip-map", "mapScip: is_implementation relationships > turns relationships into implements references from the implementer's definition") > 0);
}

#[test]
fn map_does_not_add_implements_next_to_extends_nor_for_overrides() {
    assert!(replay("scip-map", "mapScip: is_implementation relationships > does not add implements next to extends, nor for overrides") > 0);
}

#[test]
fn map_works_for_go_where_interfaces_are_satisfied_implicitly_and_only_the_relationship_says_so() {
    assert!(replay("scip-map", "mapScip: is_implementation relationships > works for Go, where interfaces are satisfied implicitly and only the relationship says so") > 0);
}

#[test]
fn map_utf_16_by_default() {
    assert!(
        replay(
            "scip-map",
            "mapScip: position encodings > UTF-16 by default"
        ) > 0
    );
}

#[test]
fn map_utf_8_bytes_by_the_source_s_default() {
    assert!(
        replay(
            "scip-map",
            "mapScip: position encodings > UTF-8 bytes by the source's default"
        ) > 0
    );
}

#[test]
fn map_utf_8_stated_by_the_document_beats_the_default() {
    assert!(
        replay(
            "scip-map",
            "mapScip: position encodings > UTF-8 stated by the document beats the default"
        ) > 0
    );
}

#[test]
fn map_utf_16_stated_by_the_document_beats_the_default() {
    assert!(
        replay(
            "scip-map",
            "mapScip: position encodings > UTF-16 stated by the document beats the default"
        ) > 0
    );
}

#[test]
fn map_utf_32_code_points_stated_by_the_document() {
    assert!(
        replay(
            "scip-map",
            "mapScip: position encodings > UTF-32 code points stated by the document"
        ) > 0
    );
}

#[test]
fn map_does_not_clamp_a_scip_occurrence_beyond_the_line_into_valid_source_evidence() {
    assert!(replay("scip-map", "mapScip: position encodings > does not clamp a SCIP occurrence beyond the line into valid source evidence") > 0);
}

#[test]
fn map_would_misplace_the_reference_if_the_columns_were_misread_sanity_check_of_the_scenario() {
    assert!(replay("scip-map", "mapScip: position encodings > would misplace the reference if the columns were misread (sanity check of the scenario)") > 0);
}

#[test]
fn map_does_not_count_a_byte_order_mark_the_indexer_did_not_see_scip_typescript_and_counts_one_it_did(
) {
    assert!(replay("scip-map", "mapScip: position encodings > does not count a byte order mark the indexer did not see (scip-typescript), and counts one it did") > 0);
}

#[test]
fn map_ignores_occurrences_that_do_not_fit_the_file_it_changed_since_it_was_indexed_and_malformed_ranges(
) {
    assert!(replay("scip-map", "mapScip: position encodings > ignores occurrences that do not fit the file (it changed since it was indexed) and malformed ranges") > 0);
}

#[test]
fn map_prefixes_document_paths_with_the_module_directory_and_ignores_documents_of_files_we_did_not_index(
) {
    assert!(replay("scip-map", "mapScip: documents > prefixes document paths with the module directory and ignores documents of files we did not index") > 0);
}

#[test]
fn map_combines_several_indexes_definitions_in_one_references_in_another() {
    assert!(replay("scip-map", "mapScip: documents > combines several indexes: definitions in one, references in another") > 0);
}

#[test]
fn map_matches_symbols_across_indexes_whatever_package_version_each_index_gives_them_go_modules() {
    assert!(replay("scip-map", "mapScip: documents > matches symbols across indexes whatever package version each index gives them (Go modules)") > 0);
}

#[test]
fn map_finds_an_interface_method_that_one_module_defines_as_a_term_and_another_refers_to_as_a_method_scip_go(
) {
    assert!(replay("scip-map", "mapScip: documents > finds an interface method that one module defines as a term and another refers to as a method (scip-go)") > 0);
}

#[test]
fn map_only_produces_references_from_files_of_the_covered_languages() {
    assert!(
        replay(
            "scip-map",
            "mapScip: documents > only produces references from files of the covered languages"
        ) > 0
    );
}

// `describe("documentPath")`: the two tests that call no mapper.

#[test]
fn map_document_path_joins_the_prefix_and_normalises() {
    assert_eq!(document_path("", "src/a.ts").as_deref(), Some("src/a.ts"));
    assert_eq!(
        document_path("services/api", "internal/x.go").as_deref(),
        Some("services/api/internal/x.go")
    );
    assert_eq!(
        document_path("", "./src//a.ts").as_deref(),
        Some("src/a.ts")
    );
    assert_eq!(
        document_path("svc", "a/../b.go").as_deref(),
        Some("svc/b.go")
    );
    assert_eq!(document_path("", "src\\a.ts").as_deref(), Some("src/a.ts"));
}

#[test]
fn map_document_path_rejects_paths_that_leave_the_root() {
    assert_eq!(document_path("", "../x.go"), None);
    assert_eq!(
        document_path("", "../../../root/.cache/go-build/49/abc-d"),
        None
    );
    assert_eq!(document_path("svc", "../../x"), None);
    assert_eq!(document_path("", ""), None);
    assert_eq!(document_path("", "/etc/passwd"), None);
    assert_eq!(document_path("svc", "/etc/passwd"), None);
    assert_eq!(document_path("", "C:\\Users\\x.go"), None);
}

// ─── packages/indexer/test/scip-artifact.test.ts ───

#[test]
fn artifact_a_partial_duplicate_declaration_updates_only_its_source_matched_canonical_symbol() {
    assert!(
        replay(
            "scip-artifact",
            "a partial duplicate declaration updates only its source-matched canonical symbol"
        ) > 0
    );
}

#[test]
fn artifact_a_same_name_type_parameter_cannot_attach_a_precise_reference_to_its_enclosing_class() {
    assert!(
        replay(
            "scip-artifact",
            "a same-name type parameter cannot attach a precise reference to its enclosing class"
        ) > 0
    );
}

#[test]
fn artifact_artifacts_with_full_ranges_false_preserve_syntax_symbols_and_attach_supported_references(
) {
    assert!(replay("scip-artifact", "artifacts with full ranges: false preserve syntax symbols and attach supported references") > 0);
}

#[test]
fn artifact_artifacts_with_full_ranges_true_preserve_syntax_symbols_and_attach_supported_references(
) {
    assert!(replay("scip-artifact", "artifacts with full ranges: true preserve syntax symbols and attach supported references") > 0);
}

#[test]
fn artifact_standalone_range_less_artifacts_cannot_claim_structure_or_earn_precise_relationship_coverage(
) {
    assert!(replay("scip-artifact", "standalone range-less artifacts cannot claim structure or earn precise relationship coverage") > 0);
}

#[test]
fn artifact_a_checked_declaration_permits_explicit_precise_analysis_with_zero_relationships() {
    assert!(
        replay(
            "scip-artifact",
            "a checked declaration permits explicit precise analysis with zero relationships"
        ) > 0
    );
}

#[test]
fn artifact_a_stale_range_less_artifact_cannot_attach_references_to_current_syntax_symbols() {
    assert!(
        replay(
            "scip-artifact",
            "a stale range-less artifact cannot attach references to current syntax symbols"
        ) > 0
    );
}

#[test]
fn artifact_imports_source_backed_declarations_nesting_and_type_mentions_without_a_language_pack() {
    assert!(
        replay(
            "scip-artifact",
            "imports source-backed declarations, nesting and type mentions without a language pack"
        ) > 0
    );
}

#[test]
fn artifact_preserves_embedded_source_identity_for_matching_bom_bearing_source() {
    assert!(
        replay(
            "scip-artifact",
            "preserves embedded source identity for matching BOM-bearing source"
        ) > 0
    );
}

#[test]
fn artifact_preserves_embedded_source_identity_for_source_whose_leading_bom_was_removed() {
    assert!(
        replay(
            "scip-artifact",
            "preserves embedded source identity for source whose leading BOM was removed"
        ) > 0
    );
}

#[test]
fn artifact_preserves_overload_targets_nested_declarations_and_document_scoped_local_identities() {
    assert!(
        replay(
            "scip-artifact",
            "preserves overload targets, nested declarations and document-scoped local identities"
        ) > 0
    );
}

#[test]
fn artifact_converts_utf8_columns_after_non_ascii_text_to_exact_utf_16_evidence() {
    assert!(
        replay(
            "scip-artifact",
            "converts utf8 columns after non-ASCII text to exact UTF-16 evidence"
        ) > 0
    );
}

#[test]
fn artifact_converts_utf16_columns_after_non_ascii_text_to_exact_utf_16_evidence() {
    assert!(
        replay(
            "scip-artifact",
            "converts utf16 columns after non-ASCII text to exact UTF-16 evidence"
        ) > 0
    );
}

#[test]
fn artifact_converts_utf32_columns_after_non_ascii_text_to_exact_utf_16_evidence() {
    assert!(
        replay(
            "scip-artifact",
            "converts utf32 columns after non-ASCII text to exact UTF-16 evidence"
        ) > 0
    );
}

#[test]
fn artifact_refuses_stale_source_evidence_while_retaining_file_anchors() {
    assert!(
        replay(
            "scip-artifact",
            "refuses stale source evidence while retaining file anchors"
        ) > 0
    );
}

#[test]
fn artifact_refuses_missing_source_evidence_while_retaining_file_anchors() {
    assert!(
        replay(
            "scip-artifact",
            "refuses missing source evidence while retaining file anchors"
        ) > 0
    );
}

#[test]
fn artifact_refuses_embedded_stale_source_evidence_while_retaining_file_anchors() {
    assert!(
        replay(
            "scip-artifact",
            "refuses embedded stale source evidence while retaining file anchors"
        ) > 0
    );
}

#[test]
fn artifact_accepts_embedded_source_without_a_manifest_and_never_imports_unverified_bytes() {
    assert!(
        replay(
            "scip-artifact",
            "accepts embedded source without a manifest and never imports unverified bytes"
        ) > 0
    );
}

#[test]
fn artifact_filters_identifier_only_malformed_and_unclassified_facts_before_they_can_remove_valid_coverage(
) {
    assert!(replay("scip-artifact", "filters identifier-only, malformed and unclassified facts before they can remove valid coverage") > 0);
}

#[test]
fn artifact_requires_verified_defaults_for_unspecified_encoding_without_treating_utf_8_source_encoding_as_positio(
) {
    assert!(replay("scip-artifact", "requires verified defaults for unspecified encoding, without treating UTF-8 source encoding as positions") > 0);
}

#[test]
fn artifact_rejects_unsafe_undiscovered_generated_paths_and_foreign_project_roots() {
    assert!(
        replay(
            "scip-artifact",
            "rejects unsafe, undiscovered generated paths and foreign project roots"
        ) > 0
    );
}

#[test]
fn artifact_retains_only_role_backed_reads_writes_and_imports_and_reports_unmapped_implementation_flags(
) {
    assert!(replay("scip-artifact", "retains only role-backed reads, writes and imports and reports unmapped implementation flags") > 0);
}

#[test]
fn artifact_omits_unchecked_parents_while_keeping_independently_checked_nesting_and_honest_unknown_kinds(
) {
    assert!(replay("scip-artifact", "omits unchecked parents while keeping independently checked nesting and honest unknown kinds") > 0);
}

// ─── packages/indexer/test/java-scip.test.ts ───
//
// Its `beforeAll` builds the index of fixtures/java-jobrunner with the recorded scip-java artifact; three of
// the four tests then assert on that index (tests/java_scip.rs). Here the provider call of `beforeAll` is
// replayed once.

#[test]
fn java_the_recorded_scip_java_artifact_gives_the_provider_output_typescript_gives() {
    assert!(replay("java-scip", "") > 0);
}

// ───  ───

#[test]
fn java_leaves_an_uncompiled_java_file_at_file_anchors_and_reports_incomplete_artifact_coverage() {
    assert!(replay("java-scip", "leaves an uncompiled Java file at file anchors and reports incomplete artifact coverage") > 0);
}

// ─── packages/indexer/test/scip-run.test.ts, "buildIndex with the SCIP resolvers" ───

#[test]
fn resolvers_auto_a_failing_tool_becomes_a_warning_and_the_language_keeps_its_heuristic_references()
{
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > auto: a failing tool becomes a warning and the language keeps its heuristic references") > 0);
}

#[test]
fn resolvers_require_a_failing_tool_fails_the_build() {
    assert!(
        replay(
            "scip-run",
            "buildIndex with the SCIP resolvers > require: a failing tool fails the build"
        ) > 0
    );
}

#[test]
fn resolvers_names_the_tool_from_the_index_metadata_and_marks_the_language_precise() {
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > names the tool from the index metadata and marks the language precise") > 0);
}

#[test]
fn resolvers_falls_back_to_the_pinned_version_when_the_index_carries_no_tool_information() {
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > falls back to the pinned version when the index carries no tool information") > 0);
}

#[test]
fn resolvers_a_failing_tool_only_costs_its_own_languages_their_precise_references() {
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > a failing tool only costs its own languages their precise references") > 0);
}

#[test]
fn resolvers_a_file_with_occurrences_that_do_not_fit_it_changed_while_indexing_line_directives_keeps_heuristic_re(
) {
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > a file with occurrences that do not fit it (changed while indexing, `//line` directives) keeps heuristic references") > 0);
}

#[test]
fn resolvers_files_the_tool_did_not_describe_keep_their_heuristic_references_and_are_counted_and_named_in_a_warni(
) {
    assert!(replay("scip-run", "buildIndex with the SCIP resolvers > files the tool did not describe keep their heuristic references and are counted, and named in a warning (not vendored or test data)") > 0);
}

// "real processes: tools that are not installed degrade to a warning (auto) or fail (require)" runs whatever
// `npx` and `go` the machine has, through `buildIndex`: tests/scip_run.rs covers a command that cannot be
// started, the rest belongs to the port of `build.ts`.

#[test]
fn resolvers_passes_the_configured_timeout_to_the_tools() {
    assert!(
        replay(
            "scip-run",
            "buildIndex with the SCIP resolvers > passes the configured timeout to the tools"
        ) > 0
    );
}

// ─── The real indexers (tests/golden/scip/real.json) ───
//
// scip-typescript 0.4.0, scip-python 0.6.6 and scip-go v0.2.7 ran on copies of the jobrunner fixtures through
// the TypeScript providers (`regenerate.sh --tools`). The record holds the bytes each tool wrote; here the
// Rust provider gets them from a runner that checks the command line and plays the tool.

#[test]
fn real_scip_typescript_on_ts_jobrunner() {
    assert!(replay("real", "ts-jobrunner") > 0);
}

#[test]
fn real_scip_python_on_py_jobrunner() {
    assert!(replay("real", "py-jobrunner") > 0);
}

#[test]
fn real_scip_go_on_go_jobrunner() {
    assert!(replay("real", "go-jobrunner") > 0);
}

/// Records of a run that is not in the repository (a private project): XPL_SCIP_RECORDS names their file.
#[test]
fn records_of_xpl_scip_records() {
    let Ok(path) = std::env::var("XPL_SCIP_RECORDS") else {
        return;
    };
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let list: Vec<Value> = serde_json::from_str(&text).expect("records");
    let mut count = 0;
    for record in &list {
        count += match record["kind"].as_str() {
            Some("map") => replay_map(record),
            Some("artifact") => replay_artifact(record),
            _ => replay_resolver(record),
        };
    }
    eprintln!("{path}: {count} recorded calls replayed");
    assert!(count > 0);
}
