//! Fast, offline-first CLI for explaining shell commands with OS-accurate local docs and explicit source provenance.
//!
//! Pipeline: [`parser`] validates POSIX/Bash syntax with `brush-parser`, [`matcher`] walks
//! segments (unwrapping wrappers and applying command quirks), [`resolver`] fetches normalized
//! documentation from [`builtins`], [`extractor`], [`storage`], and [`remote`], and [`render`]
//! formats the resulting [`model::Explanation`] as a Unicode diagram, plain text, or JSON.
//!
//! See `docs/developer/architecture.md` for the full overview and crate layout.

pub mod builtins;
pub mod cli;
pub mod extractor;
pub mod init;
pub mod matcher;
pub mod model;
pub mod parser;
pub mod remote;
pub mod render;
pub mod resolver;
pub mod setup;
pub mod storage;
