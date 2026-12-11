//! Briareus for Windows: the core. Domain parsing, filtering and state calculations, plus the Windows adapters for HTTP,
//! credentials, caching and updates. No window state or drawing lives here; that is the app's.
//!
//! One module per C module of `core/`, named after it. `core/str.c` is [`strutil`], since `str` would shadow the
//! primitive type. A `foo_internal.h` belongs to its owning module as `pub(crate)` items.

pub mod api;
pub mod board;
pub mod browser;
pub mod cache;
pub mod ci;
pub mod code_reviews;
pub mod credentials;
pub mod deployments;
pub mod diff;
pub mod envoyer;
pub mod github_account;
pub mod highlight;
pub mod issue_pages;
pub mod json;
pub mod mail;
pub mod mail_group;
pub mod mail_reply;
pub mod mail_wake;
pub mod markdown;
pub mod mcp;
pub mod memories;
pub mod models;
pub mod personal_connections;
pub mod provider_settings;
pub mod preview;
pub mod provider_status;
pub mod pull_attention;
pub mod pull_conversation;
pub mod pull_details;
pub mod remote_image;
pub mod repo;
pub mod repo_index;
pub mod review_approvals;
pub mod review_outcome;
pub mod review_quality;
pub mod review_security;
pub mod saved_prompt;
pub mod server_admin;
pub mod server_stats;
pub mod server_stats_view;
pub mod session_overview;
pub mod session_tools;
pub mod session_tree;
pub mod session_working;
pub mod sftp;
pub mod sleep;
pub mod sleep_inbox;
pub mod sleep_records;
pub mod slack;
pub mod ssh_approval;
pub mod ssh_servers;
pub mod ssh_settings;
pub mod stats;
pub mod stats_internal;
pub mod stats_view;
pub mod strutil;
pub mod update;
pub mod usage;
pub mod vt;
pub mod webhook;
pub mod whatsapp;

pub use json::Json;
