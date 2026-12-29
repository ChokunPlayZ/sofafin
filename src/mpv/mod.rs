//! libmpv playback: the state machine, the C library binding, and OpenGL rendering.

pub mod api;
pub mod player;
pub mod render;

pub use player::{Player, PlayerEvent};
