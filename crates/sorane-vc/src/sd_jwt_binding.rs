// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Thin worksheet claim-binding adapter over `ibis_vc::sd_jwt_binding`, preserving soraneDocs'
//! 8-variant [`SdJwtTemplateKind`] and Japanese preset scaffolding.

pub use ibis_vc::sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SheetClaimBindings, TEMPLATE_ISSUER,
    TemplateWords, abs_cell_ref, bind_range_as_sd_claim_commands,
    clear_sd_jwt_bindings_commands, extract_sheet_claims, slide_sheet_formula_prefix,
};

use ibis_doc_model::command::Command;
use ibis_doc_model::model::{Presentation, SlideId};
use ibis_doc_model::sheet::CellValue;
use ibis_doc_model::sheet_command::{CellInput, SheetCommand};

/// Built-in credential profile templates for one-click worksheet scaffolding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdJwtTemplateKind {
    /// EUDI PID-style Person Identification Data (flat claims + `address.*` 1-level group + `nationalities` 1D array).
    Pid,
    /// ISO/IEC 18013-5 mDL Driving Licence (flat elements + `driving_privileges` 2D object table).
    Iso18013Mdl,
    /// Japanese Corporate Employee ID Card (社員証 VC).
    EmployeeId,
    /// Japanese University Student Enrollment Certificate (在学証明書 VC).
    EnrollmentCert,
    /// Japanese Course Completion / Qualification Certificate (修了証明書 VC).
    CompletionCert,
    /// マイナンバーカード VC (JPKI / 券面4情報 + Passkey 所持証明).
    MyNumberCard,
    /// 運転免許証 VC (道路交通法準拠 + 電子署名).
    DriversLicense,
    /// パスポート VC (ICAO Doc 9303 DG1/DG2/SOD).
    Passport,
}

struct JapaneseTemplateWords;

impl TemplateWords for JapaneseTemplateWords {
    fn word(&self, key: &str) -> String {
        match key {
            "header-claim" => "属性 (PID Claim)".to_string(),
            "header-element" => "項目 (ISO 18013-5 Element)".to_string(),
            "header-value" => "値 (Value)".to_string(),
            "header-disclose" => "開示 (Disclose)".to_string(),
            "sample-family-name" => "山田".to_string(),
            "sample-given-name" => "太郎".to_string(),
            "sample-region" => "東京都".to_string(),
            "sample-locality" => "千代田区".to_string(),
            "sample-authority" => "東京都公安委員会".to_string(),
            other => other.to_string(),
        }
    }

    fn label(&self, key: &str, path: &str) -> String {
        if key == "always" {
            return format!("常時 ({path})");
        }
        let ja = match key {
            "vct" => "クレデンシャル種別",
            "iss" => "発行者",
            "family-name" => "姓",
            "given-name" => "名",
            "birth-date" => "生年月日",
            "country" => "国コード",
            "region" => "都道府県",
            "locality" => "市区町村",
            "postal-code" => "郵便番号",
            "age-over-20" => "20歳以上",
            "nationalities" => "国籍リスト",
            "issuing-country" => "発行国",
            "issuing-authority" => "公安委員会",
            "document-number" => "免許証番号",
            "issue-date" => "交付日",
            "expiry-date" => "有効期限",
            "age-over-18" => "18歳以上",
            "driving-privileges" => "免許種別テーブル",
            _ => return path.to_string(),
        };
        format!("{ja} ({path})")
    }
}

/// Generates undoable worksheet commands to populate `slide_id` with a complete SD-JWT credential form template
/// (labels in Column A, typed values in Column B, in-cell `disclose.*` checkboxes in Column C, and `DefinedName`s).
pub fn build_sd_jwt_template_commands(
    presentation: &Presentation,
    slide_id: SlideId,
    kind: SdJwtTemplateKind,
) -> Vec<Command> {
    use ibis_doc_model::sheet::CellStyle;
    use ibis_doc_model::sheet_command::PutCell;

    match kind {
        SdJwtTemplateKind::Pid => {
            return ibis_vc::build_sd_jwt_template_commands(
                presentation,
                slide_id,
                ibis_vc::SdJwtTemplateKind::Pid,
                &JapaneseTemplateWords,
            );
        }
        SdJwtTemplateKind::Iso18013Mdl => {
            return ibis_vc::build_sd_jwt_template_commands(
                presentation,
                slide_id,
                ibis_vc::SdJwtTemplateKind::Iso18013Mdl,
                &JapaneseTemplateWords,
            );
        }
        _ => {}
    }

    let date1904 = presentation.workbook.as_ref().is_some_and(|w| w.date1904);
    let sheet_prefix = slide_sheet_formula_prefix(presentation, slide_id);

    let mut header_style = CellStyle::default();
    header_style.bold = true;

    let mut date_style = CellStyle::default();
    date_style.number_format = "yyyy-mm-dd".to_string();

    let mut text_style = CellStyle::default();
    text_style.number_format = "@".to_string();

    let mut checkbox_style = CellStyle::default();
    checkbox_style.checkbox = true;

    let mut cells: Vec<PutCell> = Vec::new();
    // Remove previous `claim.*`, `sd.*`, `disclose.*` names and form controls on this sheet so switching templates is clean
    let mut name_cmds = clear_sd_jwt_bindings_commands(presentation, slide_id);

    fn put_text(cells: &mut Vec<ibis_doc_model::sheet_command::PutCell>, r: u32, c: u32, s: &str, style: Option<ibis_doc_model::sheet::CellStyle>) {
        cells.push(ibis_doc_model::sheet_command::PutCell {
            row: r,
            column: c,
            input: CellInput::Value(CellValue::Text(s.to_string())),
            style,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn add_sd_row(
        cells: &mut Vec<ibis_doc_model::sheet_command::PutCell>,
        name_cmds: &mut Vec<Command>,
        sheet_prefix: &str,
        checkbox_style: &ibis_doc_model::sheet::CellStyle,
        r: u32,
        label: &str,
        path: &str,
        val_input: CellInput,
        val_style: Option<ibis_doc_model::sheet::CellStyle>,
        disclose_default: bool,
    ) {
        cells.push(ibis_doc_model::sheet_command::PutCell {
            row: r,
            column: 0,
            input: CellInput::Value(CellValue::Text(label.to_string())),
            style: None,
        });
        cells.push(ibis_doc_model::sheet_command::PutCell {
            row: r,
            column: 1,
            input: val_input,
            style: val_style,
        });
        cells.push(ibis_doc_model::sheet_command::PutCell {
            row: r,
            column: 2,
            input: CellInput::Value(CellValue::Bool(disclose_default)),
            style: Some(checkbox_style.clone()),
        });
        name_cmds.push(Command::Sheet(SheetCommand::SetName {
            name: format!("sd.{path}"),
            sheet: None,
            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, r))),
        }));
        name_cmds.push(Command::Sheet(SheetCommand::SetName {
            name: format!("disclose.{path}"),
            sheet: None,
            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(2, r))),
        }));
    }

    match kind {
        SdJwtTemplateKind::Pid | SdJwtTemplateKind::Iso18013Mdl => unreachable!(),
        SdJwtTemplateKind::EmployeeId => {
            put_text(&mut cells, 0, 0, "属性 (社員証 Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, "urn:jp:business:employee_id:1", None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://hr.example.co.jp", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let hire = ibis_calc::eval::convert::serial_from_date(2020, 4, 1, date1904) as f64;
            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 9] = [
                ("社員番号 (employee_id)", "employee_id", CellInput::Value(CellValue::Text("EMP-001234".into())), Some(text_style.clone()), false),
                ("姓 (family_name)", "family_name", CellInput::Value(CellValue::Text("山田".into())), None, true),
                ("名 (given_name)", "given_name", CellInput::Value(CellValue::Text("太郎".into())), None, true),
                ("会社名 (company_name)", "company_name", CellInput::Value(CellValue::Text("株式会社サンプル".into())), None, true),
                ("所属部署 (department)", "department", CellInput::Value(CellValue::Text("デジタル推進部".into())), None, true),
                ("役職 (title)", "title", CellInput::Value(CellValue::Text("シニアエンジニア".into())), None, false),
                ("メールアドレス (email)", "email", CellInput::Value(CellValue::Text("taro.yamada@example.co.jp".into())), None, false),
                ("入社日 (hire_date)", "hire_date", CellInput::Value(CellValue::Number(hire)), Some(date_style.clone()), false),
                ("在籍中 (is_active)", "is_active", CellInput::Value(CellValue::Bool(true)), Some(checkbox_style.clone()), true),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
        SdJwtTemplateKind::EnrollmentCert => {
            put_text(&mut cells, 0, 0, "属性 (在学証明書 Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, "urn:jp:edu:enrollment_cert:1", None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://univ.example.ac.jp", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let bday = ibis_calc::eval::convert::serial_from_date(2004, 8, 20, date1904) as f64;
            let enrolled = ibis_calc::eval::convert::serial_from_date(2023, 4, 1, date1904) as f64;
            let expiry = ibis_calc::eval::convert::serial_from_date(2027, 3, 31, date1904) as f64;
            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 9] = [
                ("学籍番号 (student_id)", "student_id", CellInput::Value(CellValue::Text("2023-1042".into())), Some(text_style.clone()), false),
                ("姓 (family_name)", "family_name", CellInput::Value(CellValue::Text("佐藤".into())), None, true),
                ("名 (given_name)", "given_name", CellInput::Value(CellValue::Text("花子".into())), None, true),
                ("生年月日 (birth_date)", "birth_date", CellInput::Value(CellValue::Number(bday)), Some(date_style.clone()), false),
                ("大学名 (university_name)", "university_name", CellInput::Value(CellValue::Text("サンプル大学".into())), None, true),
                ("学部・学科 (faculty)", "faculty", CellInput::Value(CellValue::Text("情報工学部".into())), None, true),
                ("学年 (grade)", "grade", CellInput::Value(CellValue::Number(3.0)), None, false),
                ("入学年月日 (enrollment_date)", "enrollment_date", CellInput::Value(CellValue::Number(enrolled)), Some(date_style.clone()), false),
                ("有効期限 (expiry_date)", "expiry_date", CellInput::Value(CellValue::Number(expiry)), Some(date_style.clone()), true),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
        SdJwtTemplateKind::CompletionCert => {
            put_text(&mut cells, 0, 0, "属性 (修了証明書 Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, "urn:jp:edu:completion_cert:1", None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://academy.example.or.jp", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let completed = ibis_calc::eval::convert::serial_from_date(2025, 9, 30, date1904) as f64;
            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 7] = [
                ("証明書番号 (certificate_id)", "certificate_id", CellInput::Value(CellValue::Text("CERT-2025-0881".into())), Some(text_style.clone()), true),
                ("受講者氏名 (recipient_name)", "recipient_name", CellInput::Value(CellValue::Text("鈴木 一郎".into())), None, true),
                ("プログラム名 (program_name)", "program_name", CellInput::Value(CellValue::Text("AIガバナンス実践講座".into())), None, true),
                ("発行機関名 (issuer_name)", "issuer_name", CellInput::Value(CellValue::Text("一般社団法人デジタル研修協会".into())), None, true),
                ("修了日 (completion_date)", "completion_date", CellInput::Value(CellValue::Number(completed)), Some(date_style.clone()), true),
                ("成績評価 (grade_or_score)", "grade_or_score", CellInput::Value(CellValue::Text("A+".into())), None, false),
                ("修得単位数 (credits)", "credits", CellInput::Value(CellValue::Number(4.0)), None, false),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
        SdJwtTemplateKind::MyNumberCard => {
            put_text(&mut cells, 0, 0, "属性 (マイナンバーカード Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, crate::civ_dc::MYNUMBER_VC_DEFAULT_VCT, None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://docs.sorane.dev", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 11] = [
                ("氏名 (name)", "name", CellInput::Value(CellValue::Text(String::new())), None, true),
                ("住所 (address)", "address", CellInput::Value(CellValue::Text(String::new())), None, false),
                ("生年月日 (birth_date)", "birth_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("性別 (gender)", "gender", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("マイナンバー (my_number)", "my_number", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("顔写真 (face_photo)", "face_photo", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("券面公開鍵 (surface_public_key)", "surface_public_key", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("券面署名 (surface_signature)", "surface_signature", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("利用者証明用証明書 (jpki_auth_cert)", "jpki_auth_cert", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("署名用電子証明書 (jpki_sign_cert)", "jpki_sign_cert", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("Passkey所持証明 (holder_binding_proof)", "holder_binding_proof", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
        SdJwtTemplateKind::DriversLicense => {
            put_text(&mut cells, 0, 0, "属性 (運転免許証 Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, crate::civ_dc::DRIVERS_LICENSE_VC_DEFAULT_VCT, None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://docs.sorane.dev", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 10] = [
                ("氏名 (name)", "name", CellInput::Value(CellValue::Text(String::new())), None, true),
                ("生年月日 (birth_date)", "birth_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("住所 (address)", "address", CellInput::Value(CellValue::Text(String::new())), None, false),
                ("交付日 (issue_date)", "issue_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("有効期限 (expiry_date)", "expiry_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("色区分 (color_class)", "color_class", CellInput::Value(CellValue::Text(String::new())), None, true),
                ("免許証番号 (license_number)", "license_number", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("本籍 (registered_domicile)", "registered_domicile", CellInput::Value(CellValue::Text(String::new())), None, false),
                ("顔写真 (face_photo)", "face_photo", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("電子署名 (electronic_signature)", "electronic_signature", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
        SdJwtTemplateKind::Passport => {
            put_text(&mut cells, 0, 0, "属性 (パスポート Claim)", Some(header_style.clone()));
            put_text(&mut cells, 0, 1, "値 (Value)", Some(header_style.clone()));
            put_text(&mut cells, 0, 2, "開示 (Disclose)", Some(header_style.clone()));

            put_text(&mut cells, 1, 0, "クレデンシャル種別 (vct)", None);
            put_text(&mut cells, 1, 1, crate::civ_dc::PASSPORT_VC_DEFAULT_VCT, None);
            put_text(&mut cells, 1, 2, "常時 (claim.vct)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.vct".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 1))),
            }));

            put_text(&mut cells, 2, 0, "発行者 (iss)", None);
            put_text(&mut cells, 2, 1, "https://docs.sorane.dev", None);
            put_text(&mut cells, 2, 2, "常時 (claim.iss)", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, 2))),
            }));

            let rows: [(&str, &str, CellInput, Option<ibis_doc_model::sheet::CellStyle>, bool); 10] = [
                ("発行国 (issuing_state)", "issuing_state", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("姓 (surname)", "surname", CellInput::Value(CellValue::Text(String::new())), None, true),
                ("名 (given_names)", "given_names", CellInput::Value(CellValue::Text(String::new())), None, true),
                ("旅券番号 (document_number)", "document_number", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("国籍 (nationality)", "nationality", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("生年月日 (birth_date)", "birth_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("性別 (gender)", "gender", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("有効期限 (expiry_date)", "expiry_date", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), true),
                ("顔写真 (face_photo)", "face_photo", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
                ("EF.SOD (ef_sod)", "ef_sod", CellInput::Value(CellValue::Text(String::new())), Some(text_style.clone()), false),
            ];
            for (idx, (label, path, val_input, val_style, disclose)) in rows.into_iter().enumerate() {
                add_sd_row(&mut cells, &mut name_cmds, &sheet_prefix, &checkbox_style, 3 + idx as u32, label, path, val_input, val_style, disclose);
            }
        }
    }

    let mut commands = Vec::with_capacity(1 + name_cmds.len());
    commands.push(Command::Sheet(SheetCommand::PasteCells {
        sheet: slide_id,
        cells,
    }));
    commands.extend(name_cmds);
    commands
}
