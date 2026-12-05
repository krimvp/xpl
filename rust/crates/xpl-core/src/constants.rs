//! Schema names, ordered lists of kinds and reasons, and defaults that several modules share.

use crate::schema::{EdgeKind, ExclusionReason, NodeRole};

/// Value of `SymbolIndex.schema`.
pub const INDEX_SCHEMA: &str = "code-explainer/index@0";

/// Every `ExclusionReason`, in the order reports list them.
pub const EXCLUSION_REASONS: [ExclusionReason; 7] = [
    ExclusionReason::Generated,
    ExclusionReason::Dependency,
    ExclusionReason::Lockfile,
    ExclusionReason::Oversized,
    ExclusionReason::Binary,
    ExclusionReason::NonFile,
    ExclusionReason::Unreadable,
];

/// Value of `Explainer.schema`.
pub const EXPLAINER_SCHEMA: &str = "code-explainer@0";

/// Derived edge kinds a GraphView shows when its `edgeKinds` is omitted (ARCHITECTURE.md §2.7).
/// Stored edges are always shown, whatever their kind.
pub const DEFAULT_EDGE_KINDS: [EdgeKind; 3] =
    [EdgeKind::Calls, EdgeKind::Extends, EdgeKind::Implements];

/// Glob patterns (see glob.rs) that mark test code: Go, JS/TS and Python conventions, type tests included (tsd's
/// `test-d/` and `index.test-d.ts`, Vitest's `*.test-d.ts` and `*.spec-d.ts`). The CLI hides test doubles behind
/// them (`xpl refs`), and they are the suggested `GraphView.excludeFiles` of an overview.
pub const TEST_FILE_GLOBS: [&str; 12] = [
    "**/*_test.go",
    "**/test/**",
    "**/tests/**",
    "**/__tests__/**",
    "**/*.test.*",
    "**/*.spec.*",
    "**/test-d/**",
    "**/*.test-d.*",
    "**/*.spec-d.*",
    "**/test_*.py",
    "**/*_test.py",
    "**/conftest.py",
];

/// Every `Node.role`, in the order the skill and the docs list them.
pub const NODE_ROLES: [NodeRole; 9] = [
    NodeRole::Person,
    NodeRole::System,
    NodeRole::Service,
    NodeRole::Component,
    NodeRole::Database,
    NodeRole::Cache,
    NodeRole::Queue,
    NodeRole::Storage,
    NodeRole::External,
];

/// Roles of boxes that stand for something outside the repo's code: a group with one of them may have no members.
pub const OUTSIDE_ROLES: [NodeRole; 7] = [
    NodeRole::Person,
    NodeRole::System,
    NodeRole::Database,
    NodeRole::Cache,
    NodeRole::Queue,
    NodeRole::Storage,
    NodeRole::External,
];
