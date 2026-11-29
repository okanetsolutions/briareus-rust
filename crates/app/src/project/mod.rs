//! The project tab families (app/project_*.c), laid out inside a project's board screen. Each is a component with
//! its own state, not a screen: the host screen forwards layout, header, actions, timers and placement to it.

pub mod board;
pub mod db;
pub mod files;
pub mod forge;
pub mod github;
pub mod run;
pub mod sftp;
pub mod ssh;
