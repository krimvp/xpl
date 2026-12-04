//! Port of `packages/cli/src/index-options.ts`.
//!
//! One SCIP artifact selection for manual indexing and watching; reload the attested pair each build.
//!
//! Both functions return what TypeScript throws as an `Err` that is not a `CliError`: the message of the
//! file error, of `JSON.parse`, or of the provider.

use std::sync::Arc;

use serde_json::Value;
use xpl_indexer::providers::ProviderMode;
use xpl_indexer::{index_providers, scip_artifact_provider, IndexProvider, ScipArtifactOptions};

use crate::errors::{CliError, CliResult};
use crate::fsutil::{fs_error, json_parse_message, read_utf8};
use crate::node_path::{dirname, resolve};

/// `JSON.parse(readFileSync(path, "utf8"))`.
fn read_manifest(path: &str) -> CliResult<Value> {
    let text = read_utf8(path)?;
    serde_json::from_str(&text).map_err(|error| {
        CliError::other(json_parse_message(&text).unwrap_or_else(|| error.to_string()))
    })
}

pub fn scip_input_paths(path: Option<&str>) -> CliResult<Vec<String>> {
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Ok(Vec::new());
    };
    if !path.ends_with(".json") {
        return Ok(vec![path.to_string()]);
    }
    let manifest = read_manifest(path)?;
    // an array has no `artifact` either
    let artifact = manifest
        .as_object()
        .and_then(|manifest| manifest.get("artifact"))
        .and_then(Value::as_str)
        .filter(|artifact| !artifact.is_empty());
    let Some(artifact) = artifact else {
        return Err(CliError::other(
            "SCIP manifest requires an artifact path relative to the manifest",
        ));
    };
    Ok(vec![path.to_string(), resolve(&dirname(path), artifact)])
}

pub fn scip_providers(path: &str) -> CliResult<Vec<Arc<dyn IndexProvider>>> {
    let inputs = scip_input_paths(Some(path))?;
    let last = inputs.last().map_or(path, String::as_str);
    let artifact = std::fs::read(last).map_err(|error| {
        // Node opens, then reads: a directory opens and fails at the read
        if error.kind() == std::io::ErrorKind::IsADirectory {
            CliError::other("EISDIR: illegal operation on a directory, read")
        } else {
            fs_error(&error, "open", last).into()
        }
    })?;
    let mut providers: Vec<Arc<dyn IndexProvider>> = index_providers()
        .into_iter()
        .filter(|provider| provider.mode() == ProviderMode::Syntax)
        .collect();
    let manifest = if inputs.len() == 2 {
        Some(read_manifest(path)?)
    } else {
        None
    };
    providers.push(Arc::new(scip_artifact_provider(ScipArtifactOptions {
        artifact,
        manifest,
        languages: None,
    })?));
    Ok(providers)
}
