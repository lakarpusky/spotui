pub mod action;
#[expect(clippy::module_inception)]
pub mod app;
pub mod commands;
pub mod edits;
pub mod filter;
pub mod loading;
pub mod model;
pub mod nav;
pub mod open;
pub mod playback;
pub mod player;
pub mod ports;
pub mod replies;
pub mod search;
pub mod session;
pub mod settings;
pub mod store;
pub mod sync;
#[cfg(test)]
mod tests;

pub use action::{Action, Effect};
pub use app::{bootstrap_effects, update, App};
pub use commands::Intent;
pub use session::snapshot;
