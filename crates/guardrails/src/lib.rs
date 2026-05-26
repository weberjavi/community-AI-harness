//! Local guardrail engine.
//!
//! Phase 3 starts with deterministic offline detectors. Model providers and UI
//! concerns remain outside this crate.

mod detectors;

pub use detectors::LocalDetectors;
