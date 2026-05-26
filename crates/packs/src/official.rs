use crate::{import_pack_yaml, GuardrailPack, PackImportError, PackSource, PackTrustLevel};

const SAFETY_FLOOR_ES: &str = include_str!("../../../official-packs/safety-floor-es.yaml");
const COOPERATIVE_COMMUNITY_LENS_ES: &str =
    include_str!("../../../official-packs/cooperative-community-lens-es.yaml");

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfficialPacks {
    pub safety_floor_es: GuardrailPack,
    pub cooperative_community_lens_es: GuardrailPack,
}

impl OfficialPacks {
    pub fn all(&self) -> [&GuardrailPack; 2] {
        [&self.safety_floor_es, &self.cooperative_community_lens_es]
    }

    pub fn safety_floor(&self) -> &GuardrailPack {
        &self.safety_floor_es
    }
}

pub fn load_official_packs() -> Result<OfficialPacks, PackImportError> {
    Ok(OfficialPacks {
        safety_floor_es: load_official_pack("safety_floor_es")?,
        cooperative_community_lens_es: load_official_pack("cooperative_community_lens_es")?,
    })
}

pub fn load_official_pack(pack_id: &str) -> Result<GuardrailPack, PackImportError> {
    let raw = match pack_id {
        "safety_floor_es" => SAFETY_FLOOR_ES,
        "cooperative_community_lens_es" => COOPERATIVE_COMMUNITY_LENS_ES,
        other => {
            return Err(PackImportError::SemanticInvalid(format!(
                "unknown official pack `{other}`"
            )))
        }
    };

    let imported = import_pack_yaml(raw, PackTrustLevel::Official, PackSource::OfficialBundled)?;
    Ok(imported.pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_packs_are_schema_valid() {
        let packs = load_official_packs().expect("official packs load");

        assert_eq!(packs.safety_floor_es.metadata.id, "safety_floor_es");
        assert_eq!(
            packs.cooperative_community_lens_es.metadata.id,
            "cooperative_community_lens_es"
        );
    }
}
