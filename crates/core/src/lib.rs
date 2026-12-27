//! The GPU-free half of milkdroxide: preset parsing, equations, audio analysis
//! and frame geometry. A renderer draws the [`engine::Frame`] this produces.

pub mod audio;
pub mod blend;
pub mod constants;
pub mod eel;
pub mod engine;
pub mod geometry;
pub mod hlsl;
pub mod milk;
pub mod noise;
mod ribbon;
