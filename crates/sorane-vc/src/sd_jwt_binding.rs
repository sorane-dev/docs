// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Japanese-word wrapper over [`ibis_vc::sd_jwt_binding`] for legacy callers.

use ibis_doc_model::command::Command;
use ibis_doc_model::model::{Presentation, SlideId};

pub use ibis_vc::sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SdJwtTemplateKind, SheetClaimBindings,
    TEMPLATE_ISSUER, TemplateWords, abs_cell_ref, bind_range_as_sd_claim_commands,
    clear_sd_jwt_bindings_commands, extract_sheet_claims, slide_sheet_formula_prefix,
};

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

/// Generates undoable worksheet commands using Japanese template words.
pub fn build_sd_jwt_template_commands(
    presentation: &Presentation,
    slide_id: SlideId,
    kind: SdJwtTemplateKind,
) -> Vec<Command> {
    ibis_vc::build_sd_jwt_template_commands(presentation, slide_id, kind, &JapaneseTemplateWords)
}
