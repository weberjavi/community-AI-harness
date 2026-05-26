//! Local guardrail engine.
//!
//! Phase 3 starts with deterministic offline detectors. Model providers and UI
//! concerns remain outside this crate.

mod detectors;
mod engine;
mod redaction;

pub use detectors::LocalDetectors;
pub use engine::{evaluate_input, InputDecision, MatchedRule};
pub use redaction::{redact_findings, RedactionResult};
