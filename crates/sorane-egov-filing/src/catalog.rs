use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::package::SignatureMode;
use crate::skeleton_form::{
    CharWidth, DynamicFormSchema, FieldConstraints, FieldMetadataOverride, FieldOption, FieldType,
};

/// Built-in metadata profile for a representative e-Gov filing procedure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureProfile {
    pub proc_id: String,
    pub proc_name: String,
    pub category: String,
    pub signature_mode: SignatureModeSerde,
    pub field_overrides: BTreeMap<String, FieldMetadataOverride>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureModeSerde {
    Standard,
    IndividualFile,
}

impl From<SignatureModeSerde> for SignatureMode {
    fn from(v: SignatureModeSerde) -> Self {
        match v {
            SignatureModeSerde::Standard => Self::Standard,
            SignatureModeSerde::IndividualFile => Self::IndividualFile,
        }
    }
}

/// Return built-in profiles for representative labor & social insurance procedures.
pub fn builtin_procedure_profiles() -> Vec<ProcedureProfile> {
    vec![
        ProcedureProfile {
            proc_id: "4950086801020000".into(),
            proc_name: "雇用保険被保険者資格取得届".into(),
            category: "雇用保険".into(),
            signature_mode: SignatureModeSerde::Standard,
            field_overrides: BTreeMap::from([
                (
                    "/個人番号".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        field_type: Some(FieldType::Code),
                        vc_claim: Some("my_number".into()),
                        constraints: Some(FieldConstraints {
                            max_length: Some(12),
                            pattern: Some(r"^\d{12}$".into()),
                            char_width: Some(CharWidth::DigitsOnly),
                        }),
                        ..Default::default()
                    },
                ),
                (
                    "/被保険者氏名".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        vc_claim: Some("full_name".into()),
                        constraints: Some(FieldConstraints {
                            char_width: Some(CharWidth::FullWidth),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
                (
                    "/取得区分".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        field_type: Some(FieldType::Code),
                        options: vec![
                            FieldOption {
                                value: "1".into(),
                                label: "新規".into(),
                            },
                            FieldOption {
                                value: "2".into(),
                                label: "再取得".into(),
                            },
                        ],
                        ..Default::default()
                    },
                ),
            ]),
        },
        ProcedureProfile {
            proc_id: "4950086801030000".into(),
            proc_name: "雇用保険被保険者資格喪失届".into(),
            category: "雇用保険".into(),
            signature_mode: SignatureModeSerde::Standard,
            field_overrides: BTreeMap::from([
                (
                    "/個人番号".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        field_type: Some(FieldType::Code),
                        vc_claim: Some("my_number".into()),
                        constraints: Some(FieldConstraints {
                            max_length: Some(12),
                            pattern: Some(r"^\d{12}$".into()),
                            char_width: Some(CharWidth::DigitsOnly),
                        }),
                        ..Default::default()
                    },
                ),
                (
                    "/喪失原因".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        field_type: Some(FieldType::Code),
                        options: vec![
                            FieldOption {
                                value: "1".into(),
                                label: "離職以外の理由".into(),
                            },
                            FieldOption {
                                value: "2".into(),
                                label: "事業主都合以外の離職".into(),
                            },
                            FieldOption {
                                value: "3".into(),
                                label: "事業主都合による離職".into(),
                            },
                        ],
                        ..Default::default()
                    },
                ),
            ]),
        },
        ProcedureProfile {
            proc_id: "0010001000000001".into(),
            proc_name: "健康保険・厚生年金保険 被保険者報酬月額算定基礎届".into(),
            category: "社会保険".into(),
            signature_mode: SignatureModeSerde::Standard,
            field_overrides: BTreeMap::from([
                (
                    "/事業所名称".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        vc_claim: Some("organization_name".into()),
                        constraints: Some(FieldConstraints {
                            char_width: Some(CharWidth::FullWidth),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
                (
                    "/氏名".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        vc_claim: Some("full_name".into()),
                        constraints: Some(FieldConstraints {
                            char_width: Some(CharWidth::FullWidth),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
            ]),
        },
        ProcedureProfile {
            proc_id: "0010002000000001".into(),
            proc_name: "時間外労働・休日労働に関する協定届（36協定届）".into(),
            category: "労働基準".into(),
            signature_mode: SignatureModeSerde::Standard,
            field_overrides: BTreeMap::from([
                (
                    "/事業の名称".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        vc_claim: Some("organization_name".into()),
                        constraints: Some(FieldConstraints {
                            char_width: Some(CharWidth::FullWidth),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
                (
                    "/事業場所在地".into(),
                    FieldMetadataOverride {
                        required: Some(true),
                        vc_claim: Some("address.full".into()),
                        constraints: Some(FieldConstraints {
                            char_width: Some(CharWidth::FullWidth),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ),
            ]),
        },
    ]
}

/// Find a built-in procedure profile by `proc_id`.
pub fn find_procedure_profile(proc_id: &str) -> Option<ProcedureProfile> {
    builtin_procedure_profiles()
        .into_iter()
        .find(|p| p.proc_id == proc_id.trim())
}

impl DynamicFormSchema {
    /// Apply a built-in procedure profile (matching field XPaths by exact path or suffix).
    /// Returns `true` if a matching profile was found.
    pub fn apply_procedure_profile(&mut self, proc_id: &str) -> bool {
        let Some(profile) = find_procedure_profile(proc_id) else {
            return false;
        };
        let mut expanded = BTreeMap::new();
        for field in &self.fields {
            for (suffix, ov) in &profile.field_overrides {
                if field.xpath == *suffix || field.xpath.ends_with(suffix) {
                    expanded.insert(field.xpath.clone(), ov.clone());
                }
            }
        }
        self.apply_metadata_overrides(&expanded);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_builtin_procedure_profile_by_id() {
        let xml = r#"<雇用保険資格取得届>
  <被保険者>
    <被保険者氏名/>
    <個人番号/>
    <取得区分/>
  </被保険者>
</雇用保険資格取得届>"#
            .as_bytes();

        let mut schema = DynamicFormSchema::from_skeleton_xml(xml).unwrap();
        assert!(schema.apply_procedure_profile("4950086801020000"));
        assert!(!schema.apply_procedure_profile("9999999999999999"));

        assert!(schema.fields[0].required);
        assert_eq!(schema.fields[1].constraints.as_ref().unwrap().max_length, Some(12));
        assert_eq!(schema.fields[2].options.len(), 2);
        assert_eq!(schema.fields[2].options[0].label, "新規");
    }
}
