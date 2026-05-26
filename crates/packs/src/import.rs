use crate::{GuardrailPack, PackSource, PackTrustLevel};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;

const GUARDRAIL_PACK_SCHEMA: &str = include_str!("../../../schemas/guardrail-pack.schema.json");

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedPack {
    pub pack: GuardrailPack,
    pub trust_level: PackTrustLevel,
    pub source: PackSource,
    pub source_sha256: String,
}

pub fn import_pack_yaml(
    raw_yaml: &str,
    trust_level: PackTrustLevel,
    source: PackSource,
) -> Result<ValidatedPack, PackImportError> {
    let yaml_value = parse_yaml_value(raw_yaml)?;
    reject_disallowed_capability_fields(&yaml_value)?;
    validate_json_schema(&yaml_value)?;

    let pack: GuardrailPack = serde_yaml::from_str(raw_yaml)
        .map_err(|error| PackImportError::InvalidYaml(error.to_string()))?;

    if !pack.is_supported_contract() {
        return Err(PackImportError::UnsupportedContract {
            api_version: pack.api_version,
            kind: pack.kind,
        });
    }

    validate_pack_semantics(&pack)?;

    Ok(ValidatedPack {
        pack,
        trust_level,
        source,
        source_sha256: sha256_hex(raw_yaml.as_bytes()),
    })
}

fn parse_yaml_value(raw_yaml: &str) -> Result<Value, PackImportError> {
    serde_yaml::from_str(raw_yaml).map_err(|error| PackImportError::InvalidYaml(error.to_string()))
}

fn validate_json_schema(instance: &Value) -> Result<(), PackImportError> {
    let schema: Value = serde_json::from_str(GUARDRAIL_PACK_SCHEMA)
        .map_err(|error| PackImportError::InternalSchema(error.to_string()))?;
    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema)
        .map_err(|error| PackImportError::InternalSchema(error.to_string()))?;

    let errors = validator
        .iter_errors(instance)
        .map(|error| format!("{}: {}", error.instance_path(), error))
        .collect::<Vec<_>>();

    if errors.is_empty() {
        Ok(())
    } else {
        Err(PackImportError::SchemaInvalid(errors))
    }
}

fn validate_pack_semantics(pack: &GuardrailPack) -> Result<(), PackImportError> {
    let mut rule_ids = BTreeSet::new();
    for rule in pack
        .spec
        .input_rules
        .iter()
        .chain(pack.spec.output_rules.iter())
    {
        if !rule_ids.insert(rule.id.as_str()) {
            return Err(PackImportError::SemanticInvalid(format!(
                "duplicate rule id `{}`",
                rule.id
            )));
        }

        if let Some(message_ref) = rule.message_ref.as_ref() {
            if !pack.spec.messages.contains_key(message_ref) {
                return Err(PackImportError::SemanticInvalid(format!(
                    "rule `{}` references missing message `{}`",
                    rule.id, message_ref
                )));
            }
        }
    }

    Ok(())
}

fn reject_disallowed_capability_fields(value: &Value) -> Result<(), PackImportError> {
    fn visit(value: &Value, path: &mut Vec<String>) -> Result<(), PackImportError> {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if is_disallowed_capability_key(key) {
                        let mut full_path = path.join(".");
                        if !full_path.is_empty() {
                            full_path.push('.');
                        }
                        full_path.push_str(key);
                        return Err(PackImportError::DisallowedCapabilityField(full_path));
                    }

                    path.push(key.clone());
                    visit(child, path)?;
                    path.pop();
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    path.push(index.to_string());
                    visit(child, path)?;
                    path.pop();
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }

        Ok(())
    }

    visit(value, &mut Vec::new())
}

fn is_disallowed_capability_key(key: &str) -> bool {
    matches!(
        key,
        "script"
            | "scripts"
            | "command"
            | "commands"
            | "shell"
            | "exec"
            | "execute"
            | "plugin"
            | "plugins"
            | "httpRequest"
            | "webhook"
            | "fileAccess"
            | "filesystemAccess"
            | "dynamicImport"
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    to_hex(&hash)
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[derive(Debug, Eq, PartialEq)]
pub enum PackImportError {
    InvalidYaml(String),
    SchemaInvalid(Vec<String>),
    UnsupportedContract { api_version: String, kind: String },
    DisallowedCapabilityField(String),
    SemanticInvalid(String),
    InternalSchema(String),
}

impl fmt::Display for PackImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidYaml(error) => write!(f, "invalid YAML: {error}"),
            Self::SchemaInvalid(errors) => write!(f, "pack schema invalid: {}", errors.join("; ")),
            Self::UnsupportedContract { api_version, kind } => write!(
                f,
                "unsupported Guardrail Pack contract apiVersion={api_version}, kind={kind}"
            ),
            Self::DisallowedCapabilityField(path) => {
                write!(
                    f,
                    "pack contains disallowed executable capability field `{path}`"
                )
            }
            Self::SemanticInvalid(error) => write!(f, "pack semantic validation failed: {error}"),
            Self::InternalSchema(error) => write!(f, "internal pack schema error: {error}"),
        }
    }
}

impl std::error::Error for PackImportError {}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_PACK: &str = r#"
apiVersion: safeharness.dev/v1alpha1
kind: GuardrailPack
metadata:
  id: local_pack
  name: Local Pack
  version: "0.1.0"
  language: es
  license: CC0
spec:
  priority: 10
  inputRules:
    - id: block_email
      when:
        detectorsAny: [email]
      action: block
"#;

    #[test]
    fn validates_schema_and_imports_yaml_pack() {
        let imported = import_pack_yaml(
            MINIMAL_PACK,
            PackTrustLevel::Community,
            PackSource::PastedYaml,
        )
        .expect("valid pack imports");

        assert_eq!(imported.pack.metadata.id, "local_pack");
        assert_eq!(imported.trust_level, PackTrustLevel::Community);
        assert_eq!(imported.source_sha256.len(), 64);
    }

    #[test]
    fn rejects_unknown_schema_fields() {
        let raw = MINIMAL_PACK.replace("spec:\n", "spec:\n  surprise: nope\n");
        let error = import_pack_yaml(&raw, PackTrustLevel::Community, PackSource::PastedYaml)
            .expect_err("invalid pack rejected");

        assert!(matches!(error, PackImportError::SchemaInvalid(_)));
    }

    #[test]
    fn rejects_disallowed_capability_fields() {
        let raw = MINIMAL_PACK.replace("spec:\n", "spec:\n  scripts: []\n");
        let error = import_pack_yaml(&raw, PackTrustLevel::Community, PackSource::PastedYaml)
            .expect_err("executable capability rejected");

        assert_eq!(
            error,
            PackImportError::DisallowedCapabilityField("spec.scripts".to_owned())
        );
    }

    #[test]
    fn rejects_missing_message_reference() {
        let raw = MINIMAL_PACK.replace(
            "      action: block\n",
            "      action: block\n      messageRef: missing_message\n",
        );
        let error = import_pack_yaml(&raw, PackTrustLevel::Community, PackSource::PastedYaml)
            .expect_err("missing message ref rejected");

        assert!(matches!(error, PackImportError::SemanticInvalid(_)));
    }
}
