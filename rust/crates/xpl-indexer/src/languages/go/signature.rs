//! Port of `packages/indexer/src/languages/go/signature.ts`.
//!
//! Coarse method signatures, the pack-private data (`FileFacts.data`) that lets `infer_refs` tell methods of the
//! same name apart.
//!
//! A method satisfies an interface method only with an identical signature. Full type identity needs a type
//! checker; what can be compared syntactically is the number of parameters and results and the shape of each
//! type, with package qualifiers and pointers'/generics' arguments left out or made lenient so that the same
//! type spelled `*queue.Job` in one package and `*Job` in another still matches. A type that cannot be told
//! (a type parameter, a locally declared alias) is a wildcard `?` that matches anything.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// Normalised parameter types; a variadic one starts with `...`.
    pub params: Vec<String>,
    /// Normalised result types.
    pub results: Vec<String>,
}

/// What the Go extractor puts in `FileFacts.data`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoFileData {
    /// Signatures of the methods of the file (receiver methods and interface methods), by symbol path.
    pub signatures: IndexMap<String, Signature>,
    /// Paths of the interfaces that declare a type set (`~int | string`): they are constraints, not interfaces.
    pub constraints: Vec<String>,
}

pub fn is_go_file_data(data: Option<&Value>) -> bool {
    // An array is an object in JavaScript too, but `"signatures" in []` is false.
    let Some(Value::Object(data)) = data else {
        return false;
    };
    data.contains_key("signatures") && data.get("constraints").is_some_and(Value::is_array)
}

/// Same spelling, or one of them is not known precisely (contains a wildcard).
fn types_compatible(a: &str, b: &str) -> bool {
    a == b || a.contains('?') || b.contains('?')
}

/// Could a method with signature `have` satisfy an interface method with signature `required`?
pub fn signatures_compatible(required: &Signature, have: &Signature) -> bool {
    if required.params.len() != have.params.len() {
        return false;
    }
    if required.results.len() != have.results.len() {
        return false;
    }
    required
        .params
        .iter()
        .zip(&have.params)
        .all(|(p, h)| types_compatible(p, h))
        && required
            .results
            .iter()
            .zip(&have.results)
            .all(|(r, h)| types_compatible(r, h))
}
