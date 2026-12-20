//! Adapters: concrete implementations of the `app::ports` traits.

#[cfg(feature = "live")]
pub mod api;
#[cfg(feature = "live")]
pub mod auth;
#[cfg(feature = "live")]
pub mod paths;
#[cfg(feature = "live")]
pub mod player;
#[cfg(feature = "live")]
pub mod system_volume;

#[cfg(feature = "mock")]
pub mod mock;
#[cfg(feature = "mock")]
pub mod sample;
