//! Shims for core modules being ported in parallel (`TODO(wire): core::<module>`): each mirrors the C header's API
//! in Rust naming, with the least implementation the app needs, and is replaced by `briareus_core::<module>` once
//! that lands. Nothing outside `wire` should depend on a shim's internals.

pub mod board;
pub mod cache;
pub mod credentials;
pub mod markdown;
pub mod ssh_approval;
pub mod stats;
pub mod usage;
