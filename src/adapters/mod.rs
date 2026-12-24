//! Adapters: concrete implementations of the `app::ports` traits.

pub mod api;
pub mod auth;
mod browser;
pub mod client_id;
pub mod disk_cache;
pub mod find;
pub mod paths;
pub mod player;
pub mod session;
pub mod settings;
#[cfg(test)]
mod tests;
pub mod vault;
