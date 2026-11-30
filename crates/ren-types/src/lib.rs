//! Shared, wasm-safe domain and wire types for ren.
//!
//! This crate has no IO and no async runtime so the Leptos client can use it.

pub mod config;
pub mod domain;
pub mod wire;

pub use config::*;
pub use domain::*;
pub use wire::*;
