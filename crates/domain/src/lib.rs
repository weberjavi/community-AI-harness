//! Core domain vocabulary for Community AI Harness.
//!
//! This crate intentionally has no UI, persistence, or model-provider dependencies.

mod findings;
mod profile;
mod provider;

pub use findings::{
    Finding, FindingSeverity, FindingSignalKind, RawUserInput, SafeUserInput, SensitiveSpan,
};
pub use profile::{AgeBand, AppSettings, HistoryMode, SettingsValidationError, UserProfile};
pub use provider::{ProviderKind, SelectedProvider};
