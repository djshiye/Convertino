//! Convertino's conversion engine.
//!
//! - [`detect`] works out what a file really is.
//! - [`plan`] lists the conversions offered for a format and the tools they need.
//! - [`Engine`] runs a conversion in a Bubblewrap sandbox through the
//!   `convertino-worker` program and moves the result into place without
//!   ever overwriting an existing file.
//! - [`worker`] is the code that runs inside the sandbox.
//!
//! This crate has no GTK dependency; the app crate builds the UI on top of it.

pub mod detect;
pub mod engine;
pub mod error;
pub mod format;
pub mod naming;
pub mod plan;
pub mod protocol;
pub mod sandbox;
pub mod tools;
pub mod worker;

pub use detect::detect;
pub use engine::{CancelToken, Engine, Outcome, Request};
pub use error::ConvertError;
pub use format::{Family, Format};
pub use plan::{Recipe, Target};
pub use tools::{Tool, ToolSet};
