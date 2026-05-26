//! Core domain vocabulary for Community AI Harness.
//!
//! This crate intentionally has no UI, persistence, or model-provider dependencies.

mod profile;
mod provider;

pub use profile::{AgeBand, AppSettings, HistoryMode, SettingsValidationError, UserProfile};
pub use provider::{ProviderKind, SelectedProvider};
