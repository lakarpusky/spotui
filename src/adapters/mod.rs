//! Adapters: concrete implementations of the `app::ports` traits.

pub mod api;
pub mod auth;
pub mod disk_cache;
pub mod find;
pub mod paths;
pub mod player;
pub mod system_volume;
#[cfg(test)]
mod tests;
