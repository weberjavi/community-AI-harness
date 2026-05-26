//! Local guardrail engine.
//!
//! Phase 3 starts with deterministic offline detectors. Model providers and UI
//! concerns remain outside this crate.

mod detectors;
mod engine;
mod output_review;
mod prompt_envelope;
mod redaction;

pub use detectors::LocalDetectors;
pub use engine::{evaluate_input, InputDecision, MatchedRule};
pub use output_review::{review_output, OutputDecision};
pub use prompt_envelope::{build_prompt_envelope, build_prompt_envelope_with_history};
pub use redaction::{redact_findings, RedactionResult};
