//! Overseers: the Environment Overseer (Command Lab) and per-Lab Lab Overseers.
//!
//! Overseers act through fenced `agentlab-actions` JSON blocks in their final
//! reply. The app parses, validates and applies them when the turn completes.

pub mod knowledge;
pub mod snapshot;
