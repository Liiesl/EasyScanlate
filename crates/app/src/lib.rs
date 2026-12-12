//! Library surface of the GPUI binary (issue #147 test seam).
//!
//! The binary target in main.rs keeps its own module
//! declarations, exactly as before. This lib target mirrors
//! the same module tree with public visibility so the
//! integration suites under tests/ can link the production
//! viewer surface: an integration test crate links the lib
//! built WITHOUT cfg(test), so the modules' inner unit
//! suites still run exactly once, in the bin harness, as
//! they do on main. (The alternative, mirroring the tree
//! inside each test crate via #[path], re-ran the whole
//! inner suite inside every new binary and amplified a
//! known load-sensitive flake in unrelated modules.)
//!
//! Visibility widening for this seam is confined to the
//! viewer subtree and the two enums / bootstrap init the
//! suites name; widening is additive and changes no
//! behavior of the shipped binary.

pub mod bootstrap;
pub(crate) mod bgra;
pub mod crash;
pub mod features;
pub mod fonts;
pub mod platform;
pub mod preflight;
#[allow(dead_code)]
pub mod services;
#[allow(dead_code)]
pub mod settings_state;
pub mod shell;
