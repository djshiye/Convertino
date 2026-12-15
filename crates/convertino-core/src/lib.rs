//! Convertino's conversion engine.
//!
//! - [`detect`] works out what a file really is.
//! - [`plan`] lists the conversions offered for a format and the tools they need.
//! - [`Engine`] runs a conversion in a sandbox (see [`sandbox`]) through the
//!   `convertino-worker` program and publishes the result without ever
//!   overwriting an existing file (see [`publish`]).
//! - [`capability`] checks, inside the sandbox, what the installed
//!   converters can really do.
//! - [`worker`] is the code that runs inside the sandbox.
//!
//! This crate has no GTK dependency; the app crate builds the UI on top of it.

pub mod capability;
pub mod detect;
pub mod engine;
pub mod error;
pub mod format;
pub mod job;
pub mod naming;
pub mod options;
pub mod plan;
pub mod preview;
pub mod procfs;
pub mod protocol;
pub mod publish;
pub mod run;
pub mod sandbox;
pub mod tools;
pub mod worker;

pub use capability::{Capabilities, Capability};
pub use detect::detect;
pub use engine::{CancelToken, Engine, Outcome, Request};
pub use error::ConvertError;
pub use format::{Family, Format};
pub use options::{Options, Quality};
pub use plan::{Recipe, Target};
pub use preview::Preview;
pub use sandbox::SandboxKind;
pub use tools::{Tool, ToolSet};
