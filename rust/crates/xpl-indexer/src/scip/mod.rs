//! Port of `packages/indexer/src/scip/index.ts`.
//!
//! Precise references from SCIP indexes (ARCHITECTURE.md §3, "Precise resolution").
//!
//! Rust: TypeScript registers the three providers (`scip-typescript`, `scip-python`, `scip-go`) when this
//! module is imported, which is how `buildIndex` uses them by default. Rust has no import side effects, so
//! whoever builds an index calls `register_scip_providers(&ScipOptions::default())` once before.
//! `register_scip_providers(options)` registers differently configured ones (timeout, command runner, ...).

pub mod artifact;
pub mod map;
pub mod node;
pub mod proto;
pub mod resolvers;
pub mod run;
pub mod symbol;

use crate::providers::register_provider;

pub use map::{map_scip, ColumnEncoding, MapInput, MapResult, ScipSource};
pub use proto::{
    decode_index, parse_scip_range, ProtoError, ProtoReader, ScipDocument, ScipIndex,
    ScipOccurrence, ScipSymbolInformation,
};
pub use resolvers::{
    create_scip_providers, scip_go_provider, scip_python_provider, scip_typescript_provider,
    ScipOptions,
};
pub use symbol::parse_scip_symbol;

/// Register the SCIP providers (replacing earlier ones with the same ids).
pub fn register_scip_providers(options: &ScipOptions) {
    for resolver in create_scip_providers(options) {
        register_provider(resolver);
    }
}
