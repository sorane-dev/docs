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

fn preset_my_number() -> FieldMetadataOverride {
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
    }
}

fn preset_basic_pension_number() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Code),
        vc_claim: Some("basic_pension_number".into()),
        constraints: Some(FieldConstraints {
            max_length: Some(10),
            pattern: Some(r"^\d{10}$".into()),
            char_width: Some(CharWidth::DigitsOnly),
        }),
        ..Default::default()
    }
}

fn preset_insured_person_number() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Code),
        vc_claim: Some("insured_person_number".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::HalfWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_full_name() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        vc_claim: Some("full_name".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::FullWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_org_name() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        vc_claim: Some("organization_name".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::FullWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_address() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        vc_claim: Some("address.full".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::FullWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_establishment_number() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Code),
        vc_claim: Some("establishment_number".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::HalfWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_bank_name() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        vc_claim: Some("bank_name".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::FullWidth),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_account_number() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Code),
        vc_claim: Some("account_number".into()),
        constraints: Some(FieldConstraints {
            max_length: Some(8),
            char_width: Some(CharWidth::DigitsOnly),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_employee_count() -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Number),
        vc_claim: Some("employee_count".into()),
        constraints: Some(FieldConstraints {
            char_width: Some(CharWidth::DigitsOnly),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn preset_code_options(options: &[(&str, &str)]) -> FieldMetadataOverride {
    FieldMetadataOverride {
        required: Some(true),
        field_type: Some(FieldType::Code),
        options: options
            .iter()
            .map(|(v, l)| FieldOption {
                value: (*v).into(),
                label: (*l).into(),
            })
            .collect(),
        ..Default::default()
    }
}

fn profile(
    proc_id: &str,
    proc_name: &str,
    category: &str,
    overrides: Vec<(&str, FieldMetadataOverride)>,
) -> ProcedureProfile {
    ProcedureProfile {
        proc_id: proc_id.into(),
        proc_name: proc_name.into(),
        category: category.into(),
        signature_mode: SignatureModeSerde::Standard,
        field_overrides: overrides
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    }
}

/// Return built-in profiles for 32 high-volume labor & social insurance procedures across 4 categories:
/// 雇用保険, 社会保険, 労働基準, 労働保険適用徴収.
pub fn builtin_procedure_profiles() -> Vec<ProcedureProfile> {
    vec![
        // --- 雇用保険 (10) ---
        profile(
            "4950086801020000",
            "雇用保険被保険者資格取得届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/取得区分", preset_code_options(&[("1", "新規"), ("2", "再取得")])),
            ],
        ),
        profile(
            "4950086801030000",
            "雇用保険被保険者資格喪失届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                (
                    "/喪失原因",
                    preset_code_options(&[
                        ("1", "離職以外の理由"),
                        ("2", "事業主都合以外の離職"),
                        ("3", "事業主都合による離職"),
                    ]),
                ),
            ],
        ),
        profile(
            "4950086801040000",
            "雇用保険被保険者転勤届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "4950086801050000",
            "雇用保険被保険者氏名変更・個人番号登録届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "4950086801060000",
            "雇用保険適用事業所設置届",
            "雇用保険",
            vec![
                ("/事業所名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
        profile(
            "4950086801070000",
            "雇用保険事業主事業所各種変更届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "4950086802010000",
            "育児休業給付金支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802020000",
            "高年齢雇用継続給付支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802030000",
            "介護休業給付金支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802040000",
            "雇用保険被保険者六十歳到達時等賃金証明書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
            ],
        ),
        // --- 社会保険 (10) ---
        profile(
            "0010001000000001",
            "健康保険・厚生年金保険 被保険者報酬月額算定基礎届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000002",
            "健康保険・厚生年金保険 被保険者資格取得届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/基礎年金番号", preset_basic_pension_number()),
            ],
        ),
        profile(
            "0010001000000003",
            "健康保険・厚生年金保険 被保険者資格喪失届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "0010001000000004",
            "健康保険・厚生年金保険 被保険者報酬月額変更届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000005",
            "健康保険・厚生年金保険 被保険者賞与支払届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000006",
            "健康保険 被扶養者（異動）届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/基礎年金番号", preset_basic_pension_number()),
            ],
        ),
        profile(
            "0010001000000007",
            "健康保険・厚生年金保険 新規適用届",
            "社会保険",
            vec![
                ("/事業所名称", preset_org_name()),
                ("/所在地", preset_address()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000008",
            "健康保険・厚生年金保険 育児休業等取得者申出書",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "0010001000000009",
            "健康保険 傷病手当金支給申請書",
            "社会保険",
            vec![
                ("/被保険者氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010001000000010",
            "国民年金 第3号被保険者関係届",
            "社会保険",
            vec![
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/基礎年金番号", preset_basic_pension_number()),
            ],
        ),
        // --- 労働基準・安全衛生 (6) ---
        profile(
            "0010002000000001",
            "時間外労働・休日労働に関する協定届（36協定届）",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000002",
            "就業規則（変更）届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000003",
            "1年単位の変形労働時間制に関する協定届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000004",
            "1箇月単位の変形労働時間制に関する協定届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000005",
            "定期健康診断結果報告書",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/常時使用労働者数", preset_employee_count()),
                ("/産業医氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000006",
            "総括安全衛生管理者・安全管理者・衛生管理者・産業医選任報告",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/常時使用労働者数", preset_employee_count()),
                ("/産業医氏名", preset_full_name()),
            ],
        ),
        // --- 労働保険適用徴収 (6) ---
        profile(
            "0010003000000001",
            "労働保険 保険関係成立届",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010003000000002",
            "労働保険 概算・増加概算・確定保険料申告書（年度更新）",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010003000000003",
            "労働保険 名称、所在地等変更届",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010003000000004",
            "労働保険 代理人選任・解任届",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010003000000005",
            "労働保険 一括有期事業開始届",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010003000000006",
            "労働保険 継続事業一括認可・追加・取消申請書",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        // --- 社会保険・健康保険組合追加 (4) ---
        profile(
            "0010001000000011",
            "健康保険 出産手当金支給申請書",
            "社会保険",
            vec![
                ("/被保険者氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010001000000012",
            "健康保険 出産育児一時金支給申請書",
            "社会保険",
            vec![
                ("/被保険者氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010001000000013",
            "健康保険 任意継続被保険者資格取得申出書",
            "社会保険",
            vec![
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/住所", preset_address()),
            ],
        ),
        profile(
            "0010001000000014",
            "健康保険・厚生年金保険 産前産後休業取得者申出書",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        // --- 労働基準・安全衛生追加 (3) ---
        profile(
            "0010002000000007",
            "労働者死傷病報告（休業4日以上）",
            "労働基準",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000008",
            "心理的な負担の程度を把握するための検査結果等報告書（ストレスチェック）",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/常時使用労働者数", preset_employee_count()),
                ("/産業医氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000009",
            "専門業務型裁量労働制に関する協定届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        // --- 労災保険 (5) ---
        profile(
            "0010004000000001",
            "療養補償給付たる療養の給付請求書（様式第5号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/住所", preset_address()),
            ],
        ),
        profile(
            "0010004000000002",
            "療養補償給付たる療養の費用請求書（様式第7号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000003",
            "休業補償給付支給請求書（様式第8号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000004",
            "通勤災害 療養給付たる療養の給付請求書（様式第16号の3）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/住所", preset_address()),
            ],
        ),
        profile(
            "0010004000000005",
            "通勤災害 休業給付支給請求書（様式第16号の6）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        // --- 雇用保険追加 (8) ---
        profile(
            "4950086801080000",
            "雇用保険被保険者離職証明書（離職票交付）",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
            ],
        ),
        profile(
            "4950086801090000",
            "雇用保険適用事業所廃止届",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "4950086802050000",
            "出生時育児休業給付金（産後パパ育休）支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802060000",
            "出生後休業支援給付金支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "4950086802070000",
            "育児時短就業給付金支給申請書",
            "雇用保険",
            vec![
                ("/事業所番号", preset_establishment_number()),
                ("/被保険者番号", preset_insured_person_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "4950086802080000",
            "教育訓練給付金支給申請書（一般教育訓練）",
            "雇用保険",
            vec![
                ("/被保険者番号", preset_insured_person_number()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802090000",
            "教育訓練給付金支給申請書（専門実践教育訓練）",
            "雇用保険",
            vec![
                ("/被保険者番号", preset_insured_person_number()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "4950086802100000",
            "再就職手当・就業促進定着手当支給申請書",
            "雇用保険",
            vec![
                ("/被保険者番号", preset_insured_person_number()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        // --- 社会保険・健康保険組合追加 (10) ---
        profile(
            "0010001000000015",
            "健康保険・厚生年金保険 被保険者氏名変更（訂正）届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "0010001000000016",
            "健康保険・厚生年金保険 被保険者住所変更届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/住所", preset_address()),
            ],
        ),
        profile(
            "0010001000000017",
            "健康保険・厚生年金保険 育児休業等終了時報酬月額変更届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000018",
            "健康保険・厚生年金保険 産前産後休業終了時報酬月額変更届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010001000000019",
            "厚生年金保険 養育期間標準報酬月額特例申出書",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "0010001000000020",
            "健康保険・厚生年金保険 賞与不支給報告書",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
            ],
        ),
        profile(
            "0010001000000021",
            "健康保険・厚生年金保険 適用事業所全喪届",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/事業所名称", preset_org_name()),
                ("/所在地", preset_address()),
            ],
        ),
        profile(
            "0010001000000022",
            "健康保険 資格確認書交付・再交付申請書",
            "社会保険",
            vec![
                ("/適用事業所番号", preset_establishment_number()),
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
            ],
        ),
        profile(
            "0010001000000023",
            "健康保険 限度額適用認定申請書",
            "社会保険",
            vec![
                ("/被保険者氏名", preset_full_name()),
                ("/個人番号", preset_my_number()),
                ("/住所", preset_address()),
            ],
        ),
        profile(
            "0010001000000024",
            "健康保険 埋葬料（費）・高額療養費支給申請書",
            "社会保険",
            vec![
                ("/被保険者氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        // --- 労働基準・安全衛生追加 (9) ---
        profile(
            "0010002000000010",
            "労働者死傷病報告（休業4日未満）",
            "労働基準",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010002000000011",
            "事業場外労働に関するみなし労働時間制に関する協定届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000012",
            "企画業務型裁量労働制に関する決議届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000013",
            "賃金控除に関する協定届（労使協定）",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000014",
            "一斉休憩の適用除外に関する協定届",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000015",
            "預金管理状況報告（貯蓄金管理）",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/使用者職氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000016",
            "適用事業報告",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/常時使用労働者数", preset_employee_count()),
            ],
        ),
        profile(
            "0010002000000017",
            "解雇予告除外認定申請書",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010002000000018",
            "特定機械等設置・変更・廃止届（ボイラー・クレーン等）",
            "労働基準",
            vec![
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
        // --- 労働保険適用徴収追加 (6) ---
        profile(
            "0010003000000007",
            "労働保険 保険関係消滅申請書",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010003000000008",
            "労働保険 確定保険料・一般拠出金申告書",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
            ],
        ),
        profile(
            "0010003000000009",
            "労働保険 概算保険料延納申請書",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
            ],
        ),
        profile(
            "0010003000000010",
            "労働保険 口座振替納付申出書",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010003000000011",
            "労働保険 特別加入申請書（中小事業主等・一人親方等）",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010003000000012",
            "労働保険 特別加入変更・脱退届",
            "労働保険適用徴収",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/事業の名称", preset_org_name()),
                ("/氏名", preset_full_name()),
            ],
        ),
        // --- 労災保険追加 (7) ---
        profile(
            "0010004000000006",
            "障害補償給付支給請求書（様式第10号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000007",
            "遺族補償年金支給請求書（様式第12号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000008",
            "遺族補償一時金支給請求書（様式第15号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000009",
            "葬祭料請求書（様式第16号）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000010",
            "傷病補償年金関連届・変更届",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
            ],
        ),
        profile(
            "0010004000000011",
            "通勤災害 障害給付支給請求書（様式第16号の7）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        profile(
            "0010004000000012",
            "通勤災害 遺族給付・葬祭給付請求書（様式第16号の8・10）",
            "労災保険",
            vec![
                ("/労働保険番号", preset_establishment_number()),
                ("/氏名", preset_full_name()),
                ("/金融機関名", preset_bank_name()),
                ("/口座番号", preset_account_number()),
            ],
        ),
        // --- 電子送達・共通手続 (4) ---
        profile(
            "0000000000000001",
            "電子送達 受領確認・公文書取得",
            "電子送達・共通",
            vec![
                ("/申請者氏名", preset_full_name()),
                ("/事業所名称", preset_org_name()),
            ],
        ),
        profile(
            "0000000000000002",
            "補正書・補正再提出届",
            "電子送達・共通",
            vec![
                ("/申請者氏名", preset_full_name()),
                ("/事業所名称", preset_org_name()),
            ],
        ),
        profile(
            "0000000000000003",
            "電子申請 取下げ願",
            "電子送達・共通",
            vec![
                ("/申請者氏名", preset_full_name()),
                ("/事業所名称", preset_org_name()),
            ],
        ),
        profile(
            "0000000000000004",
            "委任状（社会保険労務士・提出代行）",
            "電子送達・共通",
            vec![
                ("/事業所名称", preset_org_name()),
                ("/事業場所在地", preset_address()),
                ("/事業主氏名", preset_full_name()),
            ],
        ),
    ]
}

/// Find a built-in procedure profile by `proc_id`.
pub fn find_procedure_profile(proc_id: &str) -> Option<ProcedureProfile> {
    builtin_procedure_profiles()
        .into_iter()
        .find(|p| p.proc_id == proc_id.trim())
}

fn normalize_proc_hint(s: &str) -> String {
    s.chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '・' | '（' | '）' | '(' | ')' | '＿' | '_'))
        .collect()
}

/// Find a built-in procedure profile by `proc_id`, procedure name, or XML root element name.
pub fn find_procedure_profile_by_name_or_root(hint: &str) -> Option<ProcedureProfile> {
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = find_procedure_profile(trimmed) {
        return Some(exact);
    }
    let norm = normalize_proc_hint(trimmed);
    if norm.is_empty() {
        return None;
    }
    let all = builtin_procedure_profiles();
    if let Some(found) = all
        .iter()
        .find(|p| normalize_proc_hint(&p.proc_name) == norm)
    {
        return Some(found.clone());
    }
    // Prefer the longest matching procedure name when matching substrings.
    all.into_iter()
        .filter(|p| {
            let p_norm = normalize_proc_hint(&p.proc_name);
            p_norm.contains(&norm) || norm.contains(&p_norm)
        })
        .max_by_key(|p| p.proc_name.len())
}

/// Search built-in procedure profiles by optional keyword and/or category.
pub fn search_procedure_profiles(
    keyword: Option<&str>,
    category: Option<&str>,
) -> Vec<ProcedureProfile> {
    let kw = keyword.map(str::trim).filter(|s| !s.is_empty());
    let cat = category.map(str::trim).filter(|s| !s.is_empty());

    builtin_procedure_profiles()
        .into_iter()
        .filter(|p| {
            let cat_ok = cat.is_none_or(|c| p.category == c);
            let kw_ok = kw.is_none_or(|k| {
                p.proc_name.contains(k) || p.proc_id.contains(k) || p.category.contains(k)
            });
            cat_ok && kw_ok
        })
        .collect()
}

impl DynamicFormSchema {
    fn apply_profile_struct(&mut self, profile: &ProcedureProfile) {
        let mut expanded = BTreeMap::new();
        for field in &self.fields {
            for (suffix, ov) in &profile.field_overrides {
                if field.xpath == *suffix || field.xpath.ends_with(suffix) {
                    expanded.insert(field.xpath.clone(), ov.clone());
                }
            }
        }
        self.apply_metadata_overrides(&expanded);
    }

    /// Apply a built-in procedure profile (matching field XPaths by exact path or suffix).
    /// Returns `true` if a matching profile was found.
    pub fn apply_procedure_profile(&mut self, proc_id: &str) -> bool {
        let Some(profile) = find_procedure_profile(proc_id) else {
            return false;
        };
        self.apply_profile_struct(&profile);
        true
    }

    /// Apply a built-in procedure profile by `proc_id_or_name` if provided,
    /// falling back to matching this schema's `root_name` when `proc_id` is unknown or omitted.
    /// Returns the matched `proc_id` if a profile was applied.
    pub fn apply_matching_procedure_profile(
        &mut self,
        proc_id_or_name: Option<&str>,
    ) -> Option<String> {
        let profile = proc_id_or_name
            .and_then(find_procedure_profile_by_name_or_root)
            .or_else(|| find_procedure_profile_by_name_or_root(&self.root_name))?;
        self.apply_profile_struct(&profile);
        Some(profile.proc_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_contains_88_unique_procedures_across_6_categories() {
        let all = builtin_procedure_profiles();
        assert_eq!(all.len(), 88);

        let ids: BTreeSet<&str> = all.iter().map(|p| p.proc_id.as_str()).collect();
        assert_eq!(ids.len(), 88);

        let cats: BTreeSet<&str> = all.iter().map(|p| p.category.as_str()).collect();
        assert_eq!(
            cats,
            BTreeSet::from([
                "雇用保険",
                "社会保険",
                "労働基準",
                "労働保険適用徴収",
                "労災保険",
                "電子送達・共通",
            ])
        );

        assert_eq!(search_procedure_profiles(Some("賞与"), None).len(), 2);
        assert_eq!(search_procedure_profiles(None, Some("雇用保険")).len(), 18);
        assert_eq!(search_procedure_profiles(None, Some("社会保険")).len(), 24);
        assert_eq!(search_procedure_profiles(None, Some("労働基準")).len(), 18);
        assert_eq!(search_procedure_profiles(None, Some("労働保険適用徴収")).len(), 12);
        assert_eq!(search_procedure_profiles(None, Some("労災保険")).len(), 12);
        assert_eq!(search_procedure_profiles(None, Some("電子送達・共通")).len(), 4);
    }

    #[test]
    fn applies_high_volume_vocabularies_and_profiles() {
        let ikuji_xml = r#"<育児休業給付金支給申請書>
  <事業所番号/>
  <被保険者番号/>
  <被保険者氏名/>
  <個人番号/>
  <金融機関名/>
  <預金種目/>
  <口座番号/>
</育児休業給付金支給申請書>"#
            .as_bytes();
        let mut schema = DynamicFormSchema::from_skeleton_xml(ikuji_xml).unwrap();
        assert!(schema.apply_procedure_profile("4950086802010000"));
        assert_eq!(schema.fields[1].vc_claim.as_deref(), Some("insured_person_number"));
        assert_eq!(schema.fields[4].vc_claim.as_deref(), Some("bank_name"));
        assert_eq!(schema.fields[5].options.len(), 2); // 預金種目: 普通 / 当座
        assert_eq!(schema.fields[6].constraints.as_ref().unwrap().max_length, Some(8));

        let kenkou_xml = r#"<定期健康診断結果報告書>
  <事業の名称/>
  <事業場所在地/>
  <常時使用労働者数/>
  <産業医氏名/>
</定期健康診断結果報告書>"#
            .as_bytes();
        let mut k_schema = DynamicFormSchema::from_skeleton_xml(kenkou_xml).unwrap();
        assert!(k_schema.apply_procedure_profile("0010002000000005"));
        assert_eq!(k_schema.fields[2].field_type, FieldType::Number);
        assert_eq!(k_schema.fields[2].vc_claim.as_deref(), Some("employee_count"));
    }

    #[test]
    fn falls_back_to_root_name_or_procedure_name_when_proc_id_unknown() {
        let santei_xml = r#"<算定基礎届>
  <適用事業所番号/>
  <事業所名称/>
  <氏名/>
</算定基礎届>"#
            .as_bytes();
        let mut schema = DynamicFormSchema::from_skeleton_xml(santei_xml).unwrap();
        // Unknown official proc_id falls back to root_name "算定基礎届"
        let matched = schema.apply_matching_procedure_profile(Some("9999999999999999"));
        assert_eq!(matched.as_deref(), Some("0010001000000001"));
        assert!(schema.fields.iter().all(|f| f.required));

        // Matching by procedure name hint works without proc_id
        let kyotei_xml = r#"<様式第9号>
  <事業の名称/>
  <事業場所在地/>
  <使用者職氏名/>
</様式第9号>"#
            .as_bytes();
        let mut k_schema = DynamicFormSchema::from_skeleton_xml(kyotei_xml).unwrap();
        let matched_36 = k_schema.apply_matching_procedure_profile(Some("36協定届"));
        assert_eq!(matched_36.as_deref(), Some("0010002000000001"));
        assert!(k_schema.fields.iter().all(|f| f.required));
    }
}
