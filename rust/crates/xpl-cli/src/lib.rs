//! The `xpl` command.
//!
//! Where a comment in `repo`, `stage`, `setup` or `claude_runner` says "TypeScript" about xpl itself, it means
//! xpl's Node implementation, removed after merge b1e33af (rust/PORTING.md).

pub mod answers;
pub mod args;
pub mod attention;
pub mod bundle_data;
pub mod claude_runner;
pub mod cli;
pub mod command;
pub mod commands;
pub mod context;
pub mod control_blocks;
pub mod draft;
pub mod draft_class;
pub mod draft_data;
pub mod draft_map;
pub mod draft_states;
pub mod embedded;
pub mod errors;
pub mod format;
pub mod fsutil;
pub mod git;
pub mod guide_library;
pub mod index_options;
pub mod inventory;
pub mod job_process;
pub mod jobs;
pub mod lint;
pub mod live;
pub mod live_draft;
pub mod node_path;
pub mod outline_tree;
pub mod outside;
pub mod pr;
pub mod pr_checkout;
pub mod pr_creation;
pub mod pr_link;
pub mod readiness;
pub mod ref_data;
pub mod repo;
pub mod repo_name;
pub mod requests;
pub mod revision;
pub mod server;
pub mod setup;
pub mod stage;
pub mod target;
pub mod viewer_html;
pub mod watch;
pub mod watch_control;
pub mod watch_state;
