//! Human-like input: key table (always available) and, with the `humanize`
//! feature, SigmaDrift trajectories, pacing on the browser's move interval,
//! and per-concern planners for mouse, keyboard, wheel and interval checks.

pub mod keys;

#[cfg(feature = "humanize")]
pub mod document;
#[cfg(feature = "humanize")]
pub mod interval;
#[cfg(feature = "humanize")]
pub mod keyboard;
#[cfg(feature = "humanize")]
pub mod mouse;
#[cfg(feature = "humanize")]
pub mod pacing;
#[cfg(feature = "humanize")]
pub mod profile;
#[cfg(feature = "humanize")]
pub mod rng;
#[cfg(feature = "humanize")]
pub mod sigmadrift;
#[cfg(feature = "humanize")]
pub mod wheel;

#[cfg(feature = "humanize")]
mod humanizer;
#[cfg(feature = "humanize")]
pub use humanizer::{ActionReport, HumanizeError, Humanizer, Interruption, OFFICIAL_WARNING};
