//! Guardrail Pack governance boundary.
//!
//! This crate owns the typed representation of YAML Guardrail Packs, trust
//! levels, and deterministic policy-stack composition. Persistence, UI, and
//! model-provider details stay outside this boundary.

mod import;
mod official;
mod policy_stack;
mod types;

pub use import::{import_pack_yaml, PackImportError, ValidatedPack};
pub use official::{load_official_pack, load_official_packs, OfficialPacks};
pub use policy_stack::{compose_policy_stack, ActivePolicyStack, PackInstruction, ResolvedRule};
pub use types::{
    EvaluationExpectation, GuardrailPack, GuardrailSpec, IntendedUse, InterventionAction, PackEval,
    PackMetadata, PackSource, PackTrustLevel, Rule, RuleCondition,
};
