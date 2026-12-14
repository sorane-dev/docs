use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::error::FilingError;
use crate::preflight::{IssueSeverity, PreflightIssue};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JpoFigure {
    pub number: u16,
    pub file_name: String,
    #[serde(default)]
    pub caption: Option<String>,
}

/// Structured JPO patent application draft (特許願・明細書・特許請求の範囲・要約書).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JpoPatentDraft {
    pub title: String,
    pub applicant_name: String,
    #[serde(default)]
    pub inventor_name: Option<String>,
    #[serde(default)]
    pub application_date: Option<String>,
    #[serde(default)]
    pub technical_field: String,
    #[serde(default)]
    pub background_art: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub detailed_description: Vec<String>,
    #[serde(default)]
    pub claims: Vec<String>,
    #[serde(default)]
    pub abstract_text: String,
    #[serde(default)]
    pub figures: Vec<JpoFigure>,
}

impl JpoPatentDraft {
    /// Parse a Markdown patent specification into a [`JpoPatentDraft`].
    /// Recognizes headings like `# 技術分野`, `# 背景技術`, `# 発明の概要`, `# 実施形態`,
    /// `# 請求項` / `# 特許請求の範囲`, `# 要約`.
    pub fn from_markdown(
        title: impl Into<String>,
        applicant_name: impl Into<String>,
        markdown: &str,
    ) -> Self {
        let mut draft = Self {
            title: title.into(),
            applicant_name: applicant_name.into(),
            inventor_name: None,
            application_date: None,
            technical_field: String::new(),
            background_art: String::new(),
            summary: String::new(),
            detailed_description: Vec::new(),
            claims: Vec::new(),
            abstract_text: String::new(),
            figures: Vec::new(),
        };

        #[derive(Clone, Copy)]
        enum Section {
            TechField,
            Background,
            Summary,
            Description,
            Claims,
            Abstract,
        }

        let mut section = Section::Description;
        let mut buf = Vec::new();
        let flush = |sec: Section, lines: &mut Vec<String>, d: &mut Self| {
            let text = lines.join("\n").trim().to_string();
            lines.clear();
            if text.is_empty() {
                return;
            }
            match sec {
                Section::TechField => d.technical_field = text,
                Section::Background => d.background_art = text,
                Section::Summary => d.summary = text,
                Section::Description => {
                    for para in text.split("\n\n") {
                        let p = para.trim();
                        if !p.is_empty() {
                            d.detailed_description.push(p.to_string());
                        }
                    }
                }
                Section::Claims => {
                    for line in text.lines() {
                        let l = line.trim().trim_start_matches(['-', '*', ' ']);
                        if !l.is_empty() {
                            d.claims.push(l.to_string());
                        }
                    }
                }
                Section::Abstract => d.abstract_text = text,
            }
        };

        for line in markdown.lines() {
            let trimmed = line.trim();
            if let Some(heading) = trimmed.strip_prefix('#') {
                let h = heading.trim_start_matches('#').trim();
                let next = if h.contains("技術分野") {
                    Some(Section::TechField)
                } else if h.contains("背景技術") {
                    Some(Section::Background)
                } else if h.contains("概要") || h.contains("課題") {
                    Some(Section::Summary)
                } else if h.contains("実施形態") || h.contains("明細書") {
                    Some(Section::Description)
                } else if h.contains("請求") {
                    Some(Section::Claims)
                } else if h.contains("要約") {
                    Some(Section::Abstract)
                } else {
                    None
                };
                if let Some(ns) = next {
                    flush(section, &mut buf, &mut draft);
                    section = ns;
                    continue;
                }
            }
            buf.push(line.to_string());
        }
        flush(section, &mut buf, &mut draft);
        draft
    }

    /// Validate JPO filing rules (title length, claims presence, figure extensions).
    pub fn validate(&self) -> Vec<PreflightIssue> {
        let mut issues = Vec::new();
        if self.title.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "JPO_TITLE_EMPTY".into(),
                message: "発明の名称が空です".into(),
            });
        } else if self.title.chars().count() > 100 {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Warning,
                code: "JPO_TITLE_TOO_LONG".into(),
                message: "発明の名称は100文字以内が推奨されます".into(),
            });
        }
        if self.applicant_name.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "JPO_APPLICANT_EMPTY".into(),
                message: "出願人氏名・名称が空です".into(),
            });
        }
        if self.claims.is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Error,
                code: "JPO_CLAIMS_EMPTY".into(),
                message: "特許請求の範囲（請求項）が1件もありません".into(),
            });
        }
        if self.abstract_text.trim().is_empty() {
            issues.push(PreflightIssue {
                severity: IssueSeverity::Warning,
                code: "JPO_ABSTRACT_EMPTY".into(),
                message: "要約書が空です".into(),
            });
        }
        for fig in &self.figures {
            let ext = fig
                .file_name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "tif" | "tiff" | "jpg" | "jpeg" | "bmp" | "gif") {
                issues.push(PreflightIssue {
                    severity: IssueSeverity::Warning,
                    code: "JPO_FIGURE_EXT_UNEXPECTED".into(),
                    message: format!(
                        "図{} '{}' は JPO 推奨画像形式 (TIFF/JPEG/BMP/GIF) ではありません",
                        fig.number, fig.file_name
                    ),
                });
            }
        }
        issues
    }

    /// Render WIPO ST.96 / JPO compatible XML (readable by `ibis_formats::jpo_xml`).
    pub fn build_st96_xml(&self) -> Result<Vec<u8>, FilingError> {
        let issues = self.validate();
        if let Some(err) = issues.iter().find(|i| i.severity == IssueSeverity::Error) {
            return Err(FilingError::InvalidInput(err.message.clone()));
        }

        let mut xml = String::with_capacity(4096);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<jp-official-gazette xmlns=\"http://www.jpo.go.jp/standards/XMLSchema/ST96/JPPatent\" kind=\"patent\">\n");
        xml.push_str("  <bibliographic-data>\n");
        let _ = writeln!(xml, "    <invention-title>{}</invention-title>", escape_xml(&self.title));
        let _ = writeln!(
            xml,
            "    <applicants><applicant><name>{}</name></applicant></applicants>",
            escape_xml(&self.applicant_name)
        );
        if let Some(inv) = &self.inventor_name {
            let _ = writeln!(
                xml,
                "    <inventors><inventor><name>{}</name></inventor></inventors>",
                escape_xml(inv)
            );
        }
        if let Some(dt) = &self.application_date {
            let _ = writeln!(xml, "    <filing-date>{}</filing-date>", escape_xml(dt));
        }
        xml.push_str("  </bibliographic-data>\n");

        xml.push_str("  <description>\n");
        let mut p_num = 1usize;
        if !self.technical_field.trim().is_empty() {
            let _ = writeln!(
                xml,
                "    <technical-field><p num=\"{p_num:04}\">{}</p></technical-field>",
                escape_xml(self.technical_field.trim())
            );
            p_num += 1;
        }
        if !self.background_art.trim().is_empty() {
            let _ = writeln!(
                xml,
                "    <background-art><p num=\"{p_num:04}\">{}</p></background-art>",
                escape_xml(self.background_art.trim())
            );
            p_num += 1;
        }
        if !self.summary.trim().is_empty() {
            let _ = writeln!(
                xml,
                "    <summary-of-invention><p num=\"{p_num:04}\">{}</p></summary-of-invention>",
                escape_xml(self.summary.trim())
            );
            p_num += 1;
        }
        if !self.detailed_description.is_empty() {
            xml.push_str("    <description-of-embodiments>\n");
            for para in &self.detailed_description {
                let _ = writeln!(
                    xml,
                    "      <p num=\"{p_num:04}\">{}</p>",
                    escape_xml(para.trim())
                );
                p_num += 1;
            }
            xml.push_str("    </description-of-embodiments>\n");
        }
        xml.push_str("  </description>\n");

        xml.push_str("  <claims>\n");
        for (idx, claim) in self.claims.iter().enumerate() {
            let _ = writeln!(
                xml,
                "    <claim num=\"{}\"><claim-text>{}</claim-text></claim>",
                idx + 1,
                escape_xml(claim.trim())
            );
        }
        xml.push_str("  </claims>\n");

        if !self.abstract_text.trim().is_empty() {
            let _ = writeln!(
                xml,
                "  <abstract><p>{}</p></abstract>",
                escape_xml(self.abstract_text.trim())
            );
        }
        if !self.figures.is_empty() {
            xml.push_str("  <drawings>\n");
            for fig in &self.figures {
                let _ = writeln!(
                    xml,
                    "    <figure num=\"{}\"><img file=\"{}\"/></figure>",
                    fig.number,
                    escape_xml(&fig.file_name)
                );
            }
            xml.push_str("  </drawings>\n");
        }
        xml.push_str("</jp-official-gazette>");
        Ok(xml.into_bytes())
    }

    /// Render HTML formatted for JPO Internet Application Software (インターネット出願ソフト).
    pub fn build_internet_shutsugan_html(&self) -> String {
        let mut out = String::with_capacity(4096);
        out.push_str("<!DOCTYPE html>\n<html lang=\"ja\">\n<head><meta charset=\"UTF-8\"><title>特許出願書類</title></head>\n<body>\n");
        out.push_str("<p>【書類名】明細書</p>\n");
        let _ = writeln!(out, "<p>【発明の名称】{}</p>", escape_xml(&self.title));
        let mut p_num = 1usize;
        if !self.technical_field.trim().is_empty() {
            out.push_str("<p>【技術分野】</p>\n");
            let _ = writeln!(out, "<p>【{p_num:04}】{}</p>", escape_xml(self.technical_field.trim()));
            p_num += 1;
        }
        if !self.background_art.trim().is_empty() {
            out.push_str("<p>【背景技術】</p>\n");
            let _ = writeln!(out, "<p>【{p_num:04}】{}</p>", escape_xml(self.background_art.trim()));
            p_num += 1;
        }
        if !self.summary.trim().is_empty() {
            out.push_str("<p>【発明の概要】</p>\n");
            let _ = writeln!(out, "<p>【{p_num:04}】{}</p>", escape_xml(self.summary.trim()));
            p_num += 1;
        }
        if !self.detailed_description.is_empty() {
            out.push_str("<p>【発明を実施するための形態】</p>\n");
            for para in &self.detailed_description {
                let _ = writeln!(out, "<p>【{p_num:04}】{}</p>", escape_xml(para.trim()));
                p_num += 1;
            }
        }
        out.push_str("<p>【書類名】特許請求の範囲</p>\n");
        for (idx, claim) in self.claims.iter().enumerate() {
            let _ = writeln!(out, "<p>【請求項{}】</p>\n<p>{}</p>", idx + 1, escape_xml(claim.trim()));
        }
        if !self.abstract_text.trim().is_empty() {
            out.push_str("<p>【書類名】要約書</p>\n");
            let _ = writeln!(out, "<p>【要約】</p>\n<p>【課題】{}</p>", escape_xml(self.abstract_text.trim()));
        }
        out.push_str("</body>\n</html>\n");
        out
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_markdown_and_builds_st96_xml_and_shutsugan_html() {
        let md = "# 技術分野\n本発明は電子文書署名に関する。\n# 実施形態\n第1の実施例を示す。\n\n第2の実施例を示す。\n# 特許請求の範囲\n- 文書を検証するステップと署名するステップとを含む方法。\n# 要約\n改ざん検知を容易にする。";
        let draft = JpoPatentDraft::from_markdown("電子署名生成装置", "空音株式会社", md);
        assert!(draft.validate().is_empty());

        let xml = draft.build_st96_xml().unwrap();
        let xml_str = std::str::from_utf8(&xml).unwrap();
        assert!(xml_str.contains("<invention-title>電子署名生成装置</invention-title>"));
        assert!(xml_str.contains("<p num=\"0001\">"));

        let html = draft.build_internet_shutsugan_html();
        assert!(html.contains("【書類名】明細書"));
        assert!(html.contains("【0001】"));
        assert!(html.contains("【請求項1】"));
    }

    #[test]
    fn rejects_empty_claims_and_escapes_xml_special_chars() {
        let bad = JpoPatentDraft::from_markdown("タイトル", "出願人", "# 要約\n概要のみ");
        assert!(bad.build_st96_xml().is_err());

        let md = "# 背景技術\nA & B < C > D\n# 発明の概要\n課題を解決する。\n# 請求項\n- A < B を満たす装置。";
        let draft = JpoPatentDraft::from_markdown("装置 & 方法", "空音<株>", md);
        let xml = String::from_utf8(draft.build_st96_xml().unwrap()).unwrap();
        assert!(xml.contains("装置 &amp; 方法"));
        assert!(xml.contains("A &amp; B &lt; C &gt; D"));
        assert!(xml.contains("空音&lt;株&gt;"));
    }
}
