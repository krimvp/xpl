//! Port of `packages/cli/src/lint.ts`: the lint rules of core, under the name the commands import
//! (`codeLike`, `isLiteral`, `lintExplainer`, `LINT_RULES`, `LINT_LIMITS`, `FILLER_WORDS`, `ABSOLUTE_WORDS` and
//! the types). A glob, because core's `lint.rs` is being ported at the same time: its names arrive here with it.

#[allow(unused_imports)]
pub use xpl_core::lint::*;
