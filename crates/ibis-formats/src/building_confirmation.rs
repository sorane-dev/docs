// SPDX-License-Identifier: AGPL-3.0-only
//! Building confirmation (国土交通省 建築確認) data schema, ICBA XML bridge,
//! DOCX/XLSX form prefill, and IFC metadata extraction.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use chrono::NaiveDate;
use ibis_ooxml::zip::{Archive, Writer};
use roxmltree::Document;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::Error;
pub use crate::ifc::{IfcBuildingMetadata, IfcStoreyMetadata, extract_ifc_building_metadata};
use crate::save::xlsx::{PrefillValue, prefill_sheet};

const ICBA_NS: &str = "urn:icba:kenchiku:shinsei:v1";
const ICBA_2025_NS: &str = "urn:icba:kenchiku:shinsei:2025:v1";
const SS_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Supported ICBA building confirmation XML / XSD schema versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IcbaXsdVersion {
    /// Logical 1:1 synthetic XML schema (`urn:icba:kenchiku:shinsei:v1`).
    SyntheticV1,
    /// ICBA 建築確認申請インターフェース規定 2025年4月改正対応 XSD (`urn:icba:kenchiku:shinsei:2025:v1`).
    Icba2025V1,
}

impl IcbaXsdVersion {
    pub fn parse(raw: &str) -> Result<Self, Error> {
        match raw.trim() {
            "synthetic-v1" | "v1" | ICBA_NS => Ok(Self::SyntheticV1),
            "icba-2025-v1" | "2025-v1" | ICBA_2025_NS => Ok(Self::Icba2025V1),
            other => Err(Error::new(format!(
                "Unsupported ICBA XSD version '{other}' (supported: synthetic-v1, icba-2025-v1)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SyntheticV1 => "synthetic-v1",
            Self::Icba2025V1 => "icba-2025-v1",
        }
    }

    pub const fn namespace(self) -> &'static str {
        match self {
            Self::SyntheticV1 => ICBA_NS,
            Self::Icba2025V1 => ICBA_2025_NS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationInfo {
    pub kind: String,
    pub target_authority: String,
    pub submission_date: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicantInfo {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignerInfo {
    pub license_class: String,
    pub license_number: String,
    pub name: String,
    pub office_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteInfo {
    pub address: String,
    pub use_district: String,
    pub fire_zone: String,
    pub site_area_m2: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildingInfo {
    pub name: String,
    pub primary_use_code: String,
    pub primary_use_label: String,
    pub work_type: String,
    pub structure: String,
    pub stories_above: u32,
    pub stories_below: u32,
    pub building_area_m2: f64,
    pub total_floor_area_m2: f64,
    pub max_height_m: f64,
    pub start_date: String,
    pub completion_date: String,
    pub estimated_cost_thousand_yen: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnergyInfo {
    pub compliance_path: String,
    pub climate_zone: u8,
    pub ua_value: f64,
    #[serde(rename = "etaACValue")]
    pub eta_ac_value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildingConfirmationData {
    pub schema_version: u32,
    pub application: ApplicationInfo,
    pub applicant: ApplicantInfo,
    pub designer: DesignerInfo,
    pub site: SiteInfo,
    pub building: BuildingInfo,
    pub energy: EnergyInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildingFieldDiff {
    pub before: Option<Value>,
    pub after: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxFieldRule {
    pub cell: String,
    #[serde(rename = "type")]
    pub field_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxCellMapping {
    pub version: u32,
    pub template: String,
    pub sheet: String,
    pub fields: BTreeMap<String, XlsxFieldRule>,
}

fn require_nonempty(val: &str, path: &str) -> Result<(), Error> {
    if val.trim().is_empty() {
        return Err(Error::new(format!("{path}: must not be empty")));
    }
    Ok(())
}

fn parse_iso_date(val: &str, path: &str) -> Result<NaiveDate, Error> {
    NaiveDate::parse_from_str(val, "%Y-%m-%d")
        .map_err(|_| Error::new(format!("{path}: invalid ISO date '{val}'")))
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

impl BuildingConfirmationData {
    /// Validate common building confirmation data against schema and cross-field rules.
    pub fn validate(&self) -> Result<(), Error> {
        if self.schema_version != 1 {
            return Err(Error::new(format!(
                "$.schemaVersion: expected 1, got {}",
                self.schema_version
            )));
        }
        if !matches!(self.application.kind.as_str(), "new" | "amendment") {
            return Err(Error::new(format!(
                "$.application.kind: unsupported value '{}'",
                self.application.kind
            )));
        }
        require_nonempty(&self.application.target_authority, "$.application.targetAuthority")?;
        parse_iso_date(&self.application.submission_date, "$.application.submissionDate")?;

        require_nonempty(&self.applicant.name, "$.applicant.name")?;
        require_nonempty(&self.applicant.address, "$.applicant.address")?;

        if !matches!(self.designer.license_class.as_str(), "一級" | "二級" | "木造") {
            return Err(Error::new(format!(
                "$.designer.licenseClass: unsupported value '{}'",
                self.designer.license_class
            )));
        }
        require_nonempty(&self.designer.license_number, "$.designer.licenseNumber")?;
        require_nonempty(&self.designer.name, "$.designer.name")?;
        require_nonempty(&self.designer.office_name, "$.designer.officeName")?;

        require_nonempty(&self.site.address, "$.site.address")?;
        require_nonempty(&self.site.use_district, "$.site.useDistrict")?;
        if !matches!(
            self.site.fire_zone.as_str(),
            "指定なし" | "準防火地域" | "防火地域"
        ) {
            return Err(Error::new(format!(
                "$.site.fireZone: unsupported value '{}'",
                self.site.fire_zone
            )));
        }
        if !(self.site.site_area_m2 > 0.0) {
            return Err(Error::new("$.site.siteAreaM2: must be > 0"));
        }

        let b = &self.building;
        require_nonempty(&b.name, "$.building.name")?;
        if b.primary_use_code.len() != 5 || !b.primary_use_code.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::new(format!(
                "$.building.primaryUseCode: expected 5 digits, got '{}'",
                b.primary_use_code
            )));
        }
        require_nonempty(&b.primary_use_label, "$.building.primaryUseLabel")?;
        if !matches!(b.work_type.as_str(), "新築" | "増築" | "改築" | "移転") {
            return Err(Error::new(format!(
                "$.building.workType: unsupported value '{}'",
                b.work_type
            )));
        }
        if !matches!(
            b.structure.as_str(),
            "木造" | "鉄骨造" | "鉄筋コンクリート造" | "鉄骨鉄筋コンクリート造"
        ) {
            return Err(Error::new(format!(
                "$.building.structure: unsupported value '{}'",
                b.structure
            )));
        }
        if b.stories_above < 1 {
            return Err(Error::new("$.building.storiesAbove: must be >= 1"));
        }
        if !(b.building_area_m2 > 0.0 && b.total_floor_area_m2 > 0.0 && b.max_height_m > 0.0) {
            return Err(Error::new("$.building areas and height must be > 0"));
        }
        let start = parse_iso_date(&b.start_date, "$.building.startDate")?;
        let comp = parse_iso_date(&b.completion_date, "$.building.completionDate")?;
        if comp < start {
            return Err(Error::new(
                "$.building.completionDate: must be on or after startDate",
            ));
        }
        if b.stories_above == 1 && b.total_floor_area_m2 < b.building_area_m2 * 0.5 {
            return Err(Error::new(
                "$.building.totalFloorAreaM2: unexpectedly small relative to buildingAreaM2",
            ));
        }

        let e = &self.energy;
        if !matches!(
            e.compliance_path.as_str(),
            "仕様基準" | "標準計算" | "省エネ適判"
        ) {
            return Err(Error::new(format!(
                "$.energy.compliancePath: unsupported value '{}'",
                e.compliance_path
            )));
        }
        if !(1..=8).contains(&e.climate_zone) {
            return Err(Error::new("$.energy.climateZone: must be in 1..=8"));
        }
        if !(e.ua_value > 0.0 && e.eta_ac_value > 0.0) {
            return Err(Error::new("$.energy uaValue and etaACValue must be > 0"));
        }
        Ok(())
    }

    /// Generate a `docx_form`-compatible record JSON object.
    pub fn to_docx_form_record(&self, form_id: &str, version: u32) -> Result<Value, Error> {
        self.validate()?;
        let kind_label = if self.application.kind == "new" {
            "確認申請"
        } else {
            "計画変更確認申請"
        };
        Ok(json!({
            "form": { "id": form_id, "version": version },
            "data": {
                "application.kind": kind_label,
                "application.targetAuthority": self.application.target_authority,
                "application.submissionDate": self.application.submission_date,
                "applicant.name": self.applicant.name,
                "applicant.address": self.applicant.address,
                "designer.license": format!(
                    "{}建築士 登録第 {} 号",
                    self.designer.license_class, self.designer.license_number
                ),
                "designer.name": self.designer.name,
                "designer.officeName": self.designer.office_name,
                "site.address": self.site.address,
                "site.useDistrict": self.site.use_district,
                "site.fireZone": self.site.fire_zone,
                "site.siteAreaM2": format!("{:.2}", self.site.site_area_m2),
                "building.name": self.building.name,
                "building.primaryUse": format!(
                    "{} ({})",
                    self.building.primary_use_label, self.building.primary_use_code
                ),
                "building.workType": self.building.work_type,
                "building.structure": self.building.structure,
                "building.stories": format!(
                    "地上 {} 階 / 地下 {} 階",
                    self.building.stories_above, self.building.stories_below
                ),
                "building.buildingAreaM2": format!("{:.2}", self.building.building_area_m2),
                "building.totalFloorAreaM2": format!("{:.2}", self.building.total_floor_area_m2),
                "building.maxHeightM": format!("{:.2}", self.building.max_height_m),
                "energy.compliancePath": format!(
                    "{} (UA={:.2}, ηAC={:.1})",
                    self.energy.compliance_path, self.energy.ua_value, self.energy.eta_ac_value
                ),
            }
        }))
    }

    /// Parse ICBA confirmation XML (auto-detecting XSD version) into `BuildingConfirmationData`.
    pub fn from_icba_xml(xml: &str) -> Result<Self, Error> {
        Self::from_icba_xml_with_version(xml, None)
    }

    /// Parse ICBA confirmation XML with an optional explicit [`IcbaXsdVersion`].
    pub fn from_icba_xml_with_version(
        xml: &str,
        version: Option<IcbaXsdVersion>,
    ) -> Result<Self, Error> {
        let doc = Document::parse(xml).map_err(|e| Error::new(e.to_string()))?;
        let root = doc.root_element();
        let detected = detect_icba_xsd_version(root)?;
        let target = match version {
            Some(v) if v != detected => {
                return Err(Error::new(format!(
                    "ICBA XSD version mismatch: expected {}, found {}",
                    v.as_str(),
                    detected.as_str()
                )));
            }
            Some(v) => v,
            None => detected,
        };
        if target == IcbaXsdVersion::Icba2025V1 {
            return parse_icba_2025_v1(root);
        }
        let section = |name: &str| {
            root.children()
                .find(|n| n.is_element() && n.tag_name().name() == name)
                .ok_or_else(|| Error::new(format!("Missing ICBA XML section: {name}")))
        };
        let text = |parent: roxmltree::Node<'_, '_>, tag: &str| -> Result<String, Error> {
            let el = parent
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == tag)
                .ok_or_else(|| Error::new(format!("Missing XML element: {tag}")))?;
            let val = el.text().unwrap_or("").trim();
            if val.is_empty() {
                return Err(Error::new(format!("Empty XML element: {tag}")));
            }
            Ok(val.to_owned())
        };
        let parse_f64 = |parent, tag| -> Result<f64, Error> {
            let s = text(parent, tag)?;
            s.parse::<f64>()
                .map_err(|_| Error::new(format!("Invalid float in {tag}: {s}")))
        };
        let parse_u32 = |parent, tag| -> Result<u32, Error> {
            let s = text(parent, tag)?;
            s.parse::<u32>()
                .map_err(|_| Error::new(format!("Invalid u32 in {tag}: {s}")))
        };
        let parse_u64 = |parent, tag| -> Result<u64, Error> {
            let s = text(parent, tag)?;
            s.parse::<u64>()
                .map_err(|_| Error::new(format!("Invalid u64 in {tag}: {s}")))
        };

        let app = section("Application")?;
        let applicant = section("Applicant")?;
        let designer = section("Designer")?;
        let site = section("Site")?;
        let bldg = section("Building")?;
        let energy = section("Energy")?;

        let data = Self {
            schema_version: 1,
            application: ApplicationInfo {
                kind: text(app, "Kind")?,
                target_authority: text(app, "TargetAuthority")?,
                submission_date: text(app, "SubmissionDate")?,
            },
            applicant: ApplicantInfo {
                name: text(applicant, "Name")?,
                address: text(applicant, "Address")?,
            },
            designer: DesignerInfo {
                license_class: text(designer, "LicenseClass")?,
                license_number: text(designer, "LicenseNumber")?,
                name: text(designer, "Name")?,
                office_name: text(designer, "OfficeName")?,
            },
            site: SiteInfo {
                address: text(site, "Address")?,
                use_district: text(site, "UseDistrict")?,
                fire_zone: text(site, "FireZone")?,
                site_area_m2: parse_f64(site, "SiteAreaM2")?,
            },
            building: BuildingInfo {
                name: text(bldg, "Name")?,
                primary_use_code: text(bldg, "PrimaryUseCode")?,
                primary_use_label: text(bldg, "PrimaryUseLabel")?,
                work_type: text(bldg, "WorkType")?,
                structure: text(bldg, "Structure")?,
                stories_above: parse_u32(bldg, "StoriesAbove")?,
                stories_below: parse_u32(bldg, "StoriesBelow")?,
                building_area_m2: parse_f64(bldg, "BuildingAreaM2")?,
                total_floor_area_m2: parse_f64(bldg, "TotalFloorAreaM2")?,
                max_height_m: parse_f64(bldg, "MaxHeightM")?,
                start_date: text(bldg, "StartDate")?,
                completion_date: text(bldg, "CompletionDate")?,
                estimated_cost_thousand_yen: parse_u64(bldg, "EstimatedCostThousandYen")?,
            },
            energy: EnergyInfo {
                compliance_path: text(energy, "CompliancePath")?,
                climate_zone: u8::try_from(parse_u32(energy, "ClimateZone")?)
                    .map_err(|_| Error::new("Invalid ClimateZone"))?,
                ua_value: parse_f64(energy, "UaValue")?,
                eta_ac_value: parse_f64(energy, "EtaACValue")?,
            },
        };
        data.validate()?;
        Ok(data)
    }

    /// Serialize `BuildingConfirmationData` to ICBA confirmation XML.
    pub fn to_icba_xml(&self) -> Result<String, Error> {
        self.validate()?;
        let mut xml = String::new();
        xml.push_str("<?xml version='1.0' encoding='utf-8'?>\n");
        xml.push_str(&format!(
            "<ConfirmationApplication xmlns=\"{ICBA_NS}\" schemaVersion=\"1\">\n"
        ));
        let mut push_sec = |name: &str, items: &[(&str, String)]| {
            xml.push_str(&format!("  <{name}>\n"));
            for (tag, val) in items {
                xml.push_str(&format!("    <{tag}>{}</{tag}>\n", escape_xml(val)));
            }
            xml.push_str(&format!("  </{name}>\n"));
        };
        push_sec(
            "Application",
            &[
                ("Kind", self.application.kind.clone()),
                ("TargetAuthority", self.application.target_authority.clone()),
                ("SubmissionDate", self.application.submission_date.clone()),
            ],
        );
        push_sec(
            "Applicant",
            &[
                ("Name", self.applicant.name.clone()),
                ("Address", self.applicant.address.clone()),
            ],
        );
        push_sec(
            "Designer",
            &[
                ("LicenseClass", self.designer.license_class.clone()),
                ("LicenseNumber", self.designer.license_number.clone()),
                ("Name", self.designer.name.clone()),
                ("OfficeName", self.designer.office_name.clone()),
            ],
        );
        push_sec(
            "Site",
            &[
                ("Address", self.site.address.clone()),
                ("UseDistrict", self.site.use_district.clone()),
                ("FireZone", self.site.fire_zone.clone()),
                ("SiteAreaM2", format!("{:.2}", self.site.site_area_m2)),
            ],
        );
        push_sec(
            "Building",
            &[
                ("Name", self.building.name.clone()),
                ("PrimaryUseCode", self.building.primary_use_code.clone()),
                ("PrimaryUseLabel", self.building.primary_use_label.clone()),
                ("WorkType", self.building.work_type.clone()),
                ("Structure", self.building.structure.clone()),
                ("StoriesAbove", self.building.stories_above.to_string()),
                ("StoriesBelow", self.building.stories_below.to_string()),
                ("BuildingAreaM2", format!("{:.2}", self.building.building_area_m2)),
                ("TotalFloorAreaM2", format!("{:.2}", self.building.total_floor_area_m2)),
                ("MaxHeightM", format!("{:.2}", self.building.max_height_m)),
                ("StartDate", self.building.start_date.clone()),
                ("CompletionDate", self.building.completion_date.clone()),
                (
                    "EstimatedCostThousandYen",
                    self.building.estimated_cost_thousand_yen.to_string(),
                ),
            ],
        );
        push_sec(
            "Energy",
            &[
                ("CompliancePath", self.energy.compliance_path.clone()),
                ("ClimateZone", self.energy.climate_zone.to_string()),
                ("UaValue", format!("{:.2}", self.energy.ua_value)),
                ("EtaACValue", format!("{:.1}", self.energy.eta_ac_value)),
            ],
        );
        xml.push_str("</ConfirmationApplication>\n");
        Ok(xml)
    }

    /// Serialize `BuildingConfirmationData` to ICBA confirmation XML for the specified XSD version.
    pub fn to_icba_xml_with_version(&self, version: IcbaXsdVersion) -> Result<String, Error> {
        match version {
            IcbaXsdVersion::SyntheticV1 => self.to_icba_xml(),
            IcbaXsdVersion::Icba2025V1 => serialize_icba_2025_v1(self),
        }
    }
}

fn detect_icba_xsd_version(root: roxmltree::Node<'_, '_>) -> Result<IcbaXsdVersion, Error> {
    let ns = root.tag_name().namespace().unwrap_or("");
    let tag = root.tag_name().name();
    if ns == ICBA_2025_NS || (ns.is_empty() && tag == "KenchikuKakuninShinsei") {
        return Ok(IcbaXsdVersion::Icba2025V1);
    }
    if ns == ICBA_NS || (ns.is_empty() && tag == "ConfirmationApplication") {
        return Ok(IcbaXsdVersion::SyntheticV1);
    }
    Err(Error::new(format!(
        "Unsupported ICBA XML root/namespace: <{tag}> (xmlns='{ns}')"
    )))
}

fn xml_child<'a>(parent: roxmltree::Node<'a, 'a>, tag: &str) -> Result<roxmltree::Node<'a, 'a>, Error> {
    parent
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .ok_or_else(|| Error::new(format!("Missing ICBA 2025 XML element: {tag}")))
}

fn xml_text(parent: roxmltree::Node<'_, '_>, tag: &str) -> Result<String, Error> {
    let el = xml_child(parent, tag)?;
    let val = el.text().unwrap_or("").trim();
    if val.is_empty() {
        return Err(Error::new(format!("Empty ICBA 2025 XML element: {tag}")));
    }
    Ok(val.to_owned())
}

fn parse_icba_2025_v1(root: roxmltree::Node<'_, '_>) -> Result<BuildingConfirmationData, Error> {
    let parse_f64 = |parent, tag| -> Result<f64, Error> {
        let s = xml_text(parent, tag)?;
        s.parse::<f64>()
            .map_err(|_| Error::new(format!("Invalid float in {tag}: {s}")))
    };
    let parse_u32 = |parent, tag| -> Result<u32, Error> {
        let s = xml_text(parent, tag)?;
        s.parse::<u32>()
            .map_err(|_| Error::new(format!("Invalid u32 in {tag}: {s}")))
    };
    let parse_u64 = |parent, tag| -> Result<u64, Error> {
        let s = xml_text(parent, tag)?;
        s.parse::<u64>()
            .map_err(|_| Error::new(format!("Invalid u64 in {tag}: {s}")))
    };

    let shinsei = xml_child(root, "ShinseiJoho")?;
    let kenchikunushi = xml_child(root, "KenchikunushiJoho")?;
    let sekkeisha = xml_child(root, "SekkeishaJoho")?;
    let shikichi = xml_child(root, "ShikichiJoho")?;
    let kenchikubutsu = xml_child(root, "KenchikubutsuJoho")?;
    let shoene = xml_child(root, "ShoeneJoho")?;

    let kind = match xml_text(shinsei, "ShinseiShubetsuCode")?.as_str() {
        "01" => "new",
        "02" => "amendment",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 ShinseiShubetsuCode: '{other}'"
            )));
        }
    };
    let license_class = match xml_text(sekkeisha, "ShikakuCode")?.as_str() {
        "1" => "一級",
        "2" => "二級",
        "3" => "木造",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 ShikakuCode: '{other}'"
            )));
        }
    };
    let fire_zone = match xml_text(shikichi, "BokaChiikiCode")?.as_str() {
        "00" => "指定なし",
        "01" => "防火地域",
        "02" => "準防火地域",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 BokaChiikiCode: '{other}'"
            )));
        }
    };
    let work_type = match xml_text(kenchikubutsu, "KojiShubetsuCode")?.as_str() {
        "1" => "新築",
        "2" => "増築",
        "3" => "改築",
        "4" => "移転",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 KojiShubetsuCode: '{other}'"
            )));
        }
    };
    let structure = match xml_text(kenchikubutsu, "KozoCode")?.as_str() {
        "01" => "木造",
        "02" => "鉄骨造",
        "03" => "鉄筋コンクリート造",
        "04" => "鉄骨鉄筋コンクリート造",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 KozoCode: '{other}'"
            )));
        }
    };
    let compliance_path = match xml_text(shoene, "ShoeneHanteiMethodCode")?.as_str() {
        "1" => "仕様基準",
        "2" => "標準計算",
        "3" => "省エネ適判",
        other => {
            return Err(Error::new(format!(
                "Unsupported ICBA 2025 ShoeneHanteiMethodCode: '{other}'"
            )));
        }
    };

    let data = BuildingConfirmationData {
        schema_version: 1,
        application: ApplicationInfo {
            kind: kind.to_owned(),
            target_authority: xml_text(shinsei, "TeishutsuSaki")?,
            submission_date: xml_text(shinsei, "ShinseiDate")?,
        },
        applicant: ApplicantInfo {
            name: xml_text(kenchikunushi, "Shimei")?,
            address: xml_text(kenchikunushi, "Jusho")?,
        },
        designer: DesignerInfo {
            license_class: license_class.to_owned(),
            license_number: xml_text(sekkeisha, "TorokuNumber")?,
            name: xml_text(sekkeisha, "Shimei")?,
            office_name: xml_text(sekkeisha, "JimushoName")?,
        },
        site: SiteInfo {
            address: xml_text(shikichi, "Chiban")?,
            use_district: xml_text(shikichi, "YotoChiikiName")?,
            fire_zone: fire_zone.to_owned(),
            site_area_m2: parse_f64(shikichi, "ShikichiMenseki")?,
        },
        building: BuildingInfo {
            name: xml_text(kenchikubutsu, "Meisho")?,
            primary_use_code: xml_text(kenchikubutsu, "YotoCode")?,
            primary_use_label: xml_text(kenchikubutsu, "YotoName")?,
            work_type: work_type.to_owned(),
            structure: structure.to_owned(),
            stories_above: parse_u32(kenchikubutsu, "ChijoKaisu")?,
            stories_below: parse_u32(kenchikubutsu, "ChikaKaisu")?,
            building_area_m2: parse_f64(kenchikubutsu, "KenchikuMenseki")?,
            total_floor_area_m2: parse_f64(kenchikubutsu, "NobeyukaMenseki")?,
            max_height_m: parse_f64(kenchikubutsu, "SaikoTakasa")?,
            start_date: xml_text(kenchikubutsu, "ChakkoYoteiDate")?,
            completion_date: xml_text(kenchikubutsu, "KanryoYoteiDate")?,
            estimated_cost_thousand_yen: parse_u64(kenchikubutsu, "KojiYoteiKingakuSenYen")?,
        },
        energy: EnergyInfo {
            compliance_path: compliance_path.to_owned(),
            climate_zone: u8::try_from(parse_u32(shoene, "ChiikiKubun")?)
                .map_err(|_| Error::new("Invalid ICBA 2025 ChiikiKubun"))?,
            ua_value: parse_f64(shoene, "UaChi")?,
            eta_ac_value: parse_f64(shoene, "EtaACChi")?,
        },
    };
    data.validate()?;
    Ok(data)
}

fn serialize_icba_2025_v1(data: &BuildingConfirmationData) -> Result<String, Error> {
    data.validate()?;
    let kind_code = match data.application.kind.as_str() {
        "new" => "01",
        "amendment" => "02",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 application.kind: '{other}'"))),
    };
    let license_code = match data.designer.license_class.as_str() {
        "一級" => "1",
        "二級" => "2",
        "木造" => "3",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 designer.licenseClass: '{other}'"))),
    };
    let fire_code = match data.site.fire_zone.as_str() {
        "指定なし" => "00",
        "防火地域" => "01",
        "準防火地域" => "02",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 site.fireZone: '{other}'"))),
    };
    let work_code = match data.building.work_type.as_str() {
        "新築" => "1",
        "増築" => "2",
        "改築" => "3",
        "移転" => "4",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 building.workType: '{other}'"))),
    };
    let struct_code = match data.building.structure.as_str() {
        "木造" => "01",
        "鉄骨造" => "02",
        "鉄筋コンクリート造" => "03",
        "鉄骨鉄筋コンクリート造" => "04",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 building.structure: '{other}'"))),
    };
    let energy_code = match data.energy.compliance_path.as_str() {
        "仕様基準" => "1",
        "標準計算" => "2",
        "省エネ適判" => "3",
        other => return Err(Error::new(format!("Unmapped ICBA 2025 energy.compliancePath: '{other}'"))),
    };

    let mut xml = String::new();
    xml.push_str("<?xml version='1.0' encoding='utf-8'?>\n");
    xml.push_str(&format!(
        "<KenchikuKakuninShinsei xmlns=\"{ICBA_2025_NS}\" xsdVersion=\"icba-2025-v1\">\n"
    ));
    let mut push_sec = |name: &str, items: &[(&str, String)]| {
        xml.push_str(&format!("  <{name}>\n"));
        for (tag, val) in items {
            xml.push_str(&format!("    <{tag}>{}</{tag}>\n", escape_xml(val)));
        }
        xml.push_str(&format!("  </{name}>\n"));
    };
    push_sec(
        "ShinseiJoho",
        &[
            ("ShinseiShubetsuCode", kind_code.to_owned()),
            ("TeishutsuSaki", data.application.target_authority.clone()),
            ("ShinseiDate", data.application.submission_date.clone()),
        ],
    );
    push_sec(
        "KenchikunushiJoho",
        &[
            ("Shimei", data.applicant.name.clone()),
            ("Jusho", data.applicant.address.clone()),
        ],
    );
    push_sec(
        "SekkeishaJoho",
        &[
            ("ShikakuCode", license_code.to_owned()),
            ("TorokuNumber", data.designer.license_number.clone()),
            ("Shimei", data.designer.name.clone()),
            ("JimushoName", data.designer.office_name.clone()),
        ],
    );
    push_sec(
        "ShikichiJoho",
        &[
            ("Chiban", data.site.address.clone()),
            ("YotoChiikiName", data.site.use_district.clone()),
            ("BokaChiikiCode", fire_code.to_owned()),
            ("ShikichiMenseki", format!("{:.2}", data.site.site_area_m2)),
        ],
    );
    push_sec(
        "KenchikubutsuJoho",
        &[
            ("Meisho", data.building.name.clone()),
            ("YotoCode", data.building.primary_use_code.clone()),
            ("YotoName", data.building.primary_use_label.clone()),
            ("KojiShubetsuCode", work_code.to_owned()),
            ("KozoCode", struct_code.to_owned()),
            ("ChijoKaisu", data.building.stories_above.to_string()),
            ("ChikaKaisu", data.building.stories_below.to_string()),
            ("KenchikuMenseki", format!("{:.2}", data.building.building_area_m2)),
            ("NobeyukaMenseki", format!("{:.2}", data.building.total_floor_area_m2)),
            ("SaikoTakasa", format!("{:.2}", data.building.max_height_m)),
            ("ChakkoYoteiDate", data.building.start_date.clone()),
            ("KanryoYoteiDate", data.building.completion_date.clone()),
            (
                "KojiYoteiKingakuSenYen",
                data.building.estimated_cost_thousand_yen.to_string(),
            ),
        ],
    );
    push_sec(
        "ShoeneJoho",
        &[
            ("ShoeneHanteiMethodCode", energy_code.to_owned()),
            ("ChiikiKubun", data.energy.climate_zone.to_string()),
            ("UaChi", format!("{:.2}", data.energy.ua_value)),
            ("EtaACChi", format!("{:.1}", data.energy.eta_ac_value)),
        ],
    );
    xml.push_str("</KenchikuKakuninShinsei>\n");
    Ok(xml)
}

/// Returns `true` when `data` looks like an ICBA building confirmation XML document.
pub fn is_icba_xml(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    text.contains(ICBA_NS)
        || text.contains(ICBA_2025_NS)
        || text.contains("<ConfirmationApplication")
        || text.contains("<KenchikuKakuninShinsei")
}

/// Convert an ICBA building confirmation XML document into a structured Markdown summary
/// suitable for opening directly in the editor/viewer.
pub fn input_to_markdown(data: &[u8]) -> Result<Option<String>, Error> {
    if !is_icba_xml(data) {
        return Ok(None);
    }
    let xml = std::str::from_utf8(data).map_err(|e| Error::new(e.to_string()))?;
    let parsed = BuildingConfirmationData::from_icba_xml(xml)?;
    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("title: \"建築確認申請サマリー ({})\"\n", parsed.building.name.replace('"', "\\\"")));
    md.push_str("---\n\n");
    md.push_str(&format!("# 建築確認申請サマリー: {}\n\n", parsed.building.name));
    md.push_str(&format!("> ICBA XML (`{ICBA_NS}`, schema v{}) として読み込み・検証済みです。\n\n", parsed.schema_version));
    md.push_str("## 申請・設計者情報\n\n");
    md.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    md.push_str(&format!("| 申請種別 | {} |\n", parsed.application.kind));
    md.push_str(&format!("| 提出先 | {} |\n", parsed.application.target_authority));
    md.push_str(&format!("| 申請日 | {} |\n", parsed.application.submission_date));
    md.push_str(&format!("| 建築主 | {} ({}) |\n", parsed.applicant.name, parsed.applicant.address));
    md.push_str(&format!(
        "| 設計者 | {} ({} {}) / {} |\n\n",
        parsed.designer.name, parsed.designer.license_class, parsed.designer.license_number, parsed.designer.office_name
    ));
    md.push_str("## 敷地・建築物・省エネ概要\n\n");
    md.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    md.push_str(&format!("| 敷地地名地番 | {} |\n", parsed.site.address));
    md.push_str(&format!("| 用途地域 / 防火地域 | {} / {} |\n", parsed.site.use_district, parsed.site.fire_zone));
    md.push_str(&format!("| 敷地面積 | {:.2} m² |\n", parsed.site.site_area_m2));
    md.push_str(&format!("| 主要用途 | {} ({}) |\n", parsed.building.primary_use_label, parsed.building.primary_use_code));
    md.push_str(&format!("| 工事種別 / 構造 | {} / {} |\n", parsed.building.work_type, parsed.building.structure));
    md.push_str(&format!("| 階数 | 地上 {} 階 / 地下 {} 階 |\n", parsed.building.stories_above, parsed.building.stories_below));
    md.push_str(&format!(
        "| 建築面積 / 延べ面積 | {:.2} m² / {:.2} m² |\n",
        parsed.building.building_area_m2, parsed.building.total_floor_area_m2
    ));
    md.push_str(&format!("| 最高の高さ | {:.2} m |\n", parsed.building.max_height_m));
    md.push_str(&format!("| 工期 | {} 〜 {} |\n", parsed.building.start_date, parsed.building.completion_date));
    md.push_str(&format!("| 工事予定金額 | {} 千円 |\n", parsed.building.estimated_cost_thousand_yen));
    md.push_str(&format!(
        "| 省エネ基準 | {} (地域区分 {}, UA={:.2}, ηAC={:.1}) |\n\n",
        parsed.energy.compliance_path, parsed.energy.climate_zone, parsed.energy.ua_value, parsed.energy.eta_ac_value
    ));
    md.push_str("## ワークフロー連携\n\n");
    md.push_str("- `building_confirm` CLI または MCP ツール (`app_validate_building_confirmation`, `app_convert_icba_building_xml`, `app_prefill_building_xlsx`) で XLSX 申請書への転記・差分比較を行えます。\n");
    Ok(Some(md))
}

fn flatten_json(val: &Value, prefix: &str, out: &mut BTreeMap<String, Value>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json(v, &next, out);
            }
        }
        other => {
            out.insert(prefix.to_owned(), other.clone());
        }
    }
}

/// Compare two validated `BuildingConfirmationData` records and return changed dotted paths.
pub fn diff_buildings(
    before: &BuildingConfirmationData,
    after: &BuildingConfirmationData,
) -> Result<BTreeMap<String, BuildingFieldDiff>, Error> {
    let a_val = serde_json::to_value(before).map_err(|e| Error::new(e.to_string()))?;
    let b_val = serde_json::to_value(after).map_err(|e| Error::new(e.to_string()))?;
    let mut a_flat = BTreeMap::new();
    let mut b_flat = BTreeMap::new();
    flatten_json(&a_val, "", &mut a_flat);
    flatten_json(&b_val, "", &mut b_flat);

    let mut diff = BTreeMap::new();
    for key in a_flat.keys().chain(b_flat.keys()) {
        if diff.contains_key(key) {
            continue;
        }
        let av = a_flat.get(key);
        let bv = b_flat.get(key);
        if av != bv {
            diff.insert(
                key.clone(),
                BuildingFieldDiff {
                    before: av.cloned(),
                    after: bv.cloned(),
                },
            );
        }
    }
    Ok(diff)
}

fn lookup_dotted_value<'a>(root: &'a Value, dotted: &str) -> Result<&'a Value, Error> {
    let mut cur = root;
    for part in dotted.split('.') {
        cur = cur
            .get(part)
            .ok_or_else(|| Error::new(format!("Missing field in building data: {dotted}")))?;
    }
    Ok(cur)
}

fn find_sheet_path(archive: &Archive, sheet_name: &str) -> Result<String, Error> {
    let wb_entry = archive
        .entries()
        .iter()
        .find(|e| e.name == "xl/workbook.xml")
        .ok_or_else(|| Error::new("Missing xl/workbook.xml"))?;
    let wb_xml = String::from_utf8(archive.read(wb_entry).map_err(|e| Error::new(e.to_string()))?)
        .map_err(|e| Error::new(e.to_string()))?;
    let wb_doc = Document::parse(&wb_xml).map_err(|e| Error::new(e.to_string()))?;

    let rels_entry = archive
        .entries()
        .iter()
        .find(|e| e.name == "xl/_rels/workbook.xml.rels")
        .ok_or_else(|| Error::new("Missing xl/_rels/workbook.xml.rels"))?;
    let rels_xml =
        String::from_utf8(archive.read(rels_entry).map_err(|e| Error::new(e.to_string()))?)
            .map_err(|e| Error::new(e.to_string()))?;
    let rels_doc = Document::parse(&rels_xml).map_err(|e| Error::new(e.to_string()))?;

    let mut rel_map = HashMap::new();
    for rel in rels_doc.descendants().filter(|n| n.has_tag_name("Relationship") || n.tag_name().name() == "Relationship") {
        if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) {
            rel_map.insert(id.to_owned(), target.to_owned());
        }
    }

    for sheet in wb_doc.descendants().filter(|n| n.has_tag_name((SS_NS, "sheet"))) {
        if sheet.attribute("name") == Some(sheet_name) {
            let rid = sheet
                .attribute((REL_NS, "id"))
                .ok_or_else(|| Error::new("Missing r:id on sheet"))?;
            let target = rel_map
                .get(rid)
                .ok_or_else(|| Error::new(format!("Missing rel for {rid}")))?;
            let trimmed = target.trim_start_matches('/');
            return Ok(if trimmed.starts_with("xl/") {
                trimmed.to_owned()
            } else {
                format!("xl/{trimmed}")
            });
        }
    }
    Err(Error::new(format!("Sheet not found: {sheet_name}")))
}

/// Prefill an XLSX template's mapped cells while preserving merges, validations, and page setup.
pub fn prefill_xlsx_bytes(
    xlsx_bytes: &[u8],
    data: &BuildingConfirmationData,
    mapping: &XlsxCellMapping,
) -> Result<Vec<u8>, Error> {
    data.validate()?;
    let json_data = serde_json::to_value(data).map_err(|e| Error::new(e.to_string()))?;
    let archive = Archive::new(Arc::from(xlsx_bytes)).map_err(|e| Error::new(e.to_string()))?;
    let sheet_path = find_sheet_path(&archive, &mapping.sheet)?;

    let ws_entry = archive
        .entries()
        .iter()
        .find(|e| e.name == sheet_path)
        .ok_or_else(|| Error::new(format!("Missing worksheet {sheet_path}")))?;
    let ws_xml = archive.read(ws_entry).map_err(|e| Error::new(e.to_string()))?;
    let mut cells = BTreeMap::new();
    for (field, rule) in &mapping.fields {
        let (column, row) = crate::xlsx::cell_ref(&rule.cell)
            .filter(|&(column, row)| ibis_doc_model::cell_name(column, row) == rule.cell)
            .ok_or_else(|| Error::new(format!("Invalid cell reference: {}", rule.cell)))?;
        let value = match lookup_dotted_value(&json_data, field)? {
            Value::String(text) => PrefillValue::Text(text.clone()),
            Value::Number(number) => PrefillValue::Number(number.to_string()),
            value => PrefillValue::Text(value.to_string()),
        };
        if cells.insert((row, column), value).is_some() {
            return Err(Error::new(format!("Duplicate mapping for cell {}", rule.cell)));
        }
    }
    let ws_xml = prefill_sheet(&ws_xml, &cells)?;
    let xml = std::str::from_utf8(&ws_xml).map_err(|err| Error::new(err.to_string()))?;
    Document::parse(xml).map_err(|err| Error::new(err.to_string()))?;

    let mut writer = Writer::new();
    writer.set_comment(archive.comment());
    for entry in archive.entries() {
        if entry.name == sheet_path {
            writer
                .add(&entry.name, entry.meta, &ws_xml)
                .map_err(|e| Error::new(e.to_string()))?;
        } else {
            writer
                .copy(&archive, entry)
                .map_err(|e| Error::new(e.to_string()))?;
        }
    }
    writer.finish().map_err(|e| Error::new(e.to_string()))
}

/// Read cell values from an XLSX worksheet into an A1-keyed JSON map.
pub fn read_xlsx_cells_bytes(
    xlsx_bytes: &[u8],
    sheet_name: &str,
) -> Result<BTreeMap<String, Value>, Error> {
    let archive = Archive::new(Arc::from(xlsx_bytes)).map_err(|e| Error::new(e.to_string()))?;
    let sheet_path = find_sheet_path(&archive, sheet_name)?;
    let ws_entry = archive
        .entries()
        .iter()
        .find(|e| e.name == sheet_path)
        .ok_or_else(|| Error::new(format!("Missing worksheet {sheet_path}")))?;
    let ws_xml = String::from_utf8(archive.read(ws_entry).map_err(|e| Error::new(e.to_string()))?)
        .map_err(|e| Error::new(e.to_string()))?;
    let doc = Document::parse(&ws_xml).map_err(|e| Error::new(e.to_string()))?;

    let mut cells = BTreeMap::new();
    for c in doc.descendants().filter(|n| n.has_tag_name((SS_NS, "c"))) {
        let Some(r) = c.attribute("r") else { continue };
        let ctype = c.attribute("t");
        if ctype == Some("inlineStr") {
            let text: String = c
                .descendants()
                .filter(|n| n.has_tag_name((SS_NS, "t")))
                .filter_map(|n| n.text())
                .collect();
            cells.insert(r.to_owned(), Value::String(crate::xlsx::decode_xstring(&text)));
        } else if let Some(v_node) = c.children().find(|n| n.has_tag_name((SS_NS, "v"))) {
            let raw = v_node.text().unwrap_or("");
            if let Ok(i) = raw.parse::<i64>() {
                cells.insert(r.to_owned(), Value::Number(i.into()));
            } else if let Ok(f) = raw.parse::<f64>()
                && let Some(num) = serde_json::Number::from_f64(f)
            {
                cells.insert(r.to_owned(), Value::Number(num));
            }
        }
    }
    Ok(cells)
}

/// Helper to build a JSON summary of extracted XLSX mapped fields.
pub fn extract_mapped_xlsx_fields(
    cells: &BTreeMap<String, Value>,
    mapping: &XlsxCellMapping,
) -> Result<Map<String, Value>, Error> {
    let mut out = Map::new();
    for (dotted, rule) in &mapping.fields {
        let val = cells
            .get(&rule.cell)
            .ok_or_else(|| Error::new(format!("{}: missing cell for {dotted}", rule.cell)))?;
        out.insert(dotted.clone(), val.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form_template::fill as fill_docx_form;

    const SAMPLE_JSON: &str =
        include_str!("../../../test/fixtures/building-confirmation/sample-building.json");
    const SAMPLE_XML: &str =
        include_str!("../../../test/fixtures/building-confirmation/sample-icba-application.xml");
    const SAMPLE_IFC: &[u8] =
        include_bytes!("../../../test/fixtures/building-confirmation/sample-building.ifc");
    const SAMPLE_FORM_JSON: &str =
        include_str!("../../../test/fixtures/building-confirmation/confirm-application-form.json");
    const SAMPLE_DOCX: &[u8] =
        include_bytes!("../../../test/fixtures/building-confirmation/confirm-application-template.docx");
    const WORK_MAPPING_JSON: &str =
        include_str!("../../../scripts/building-confirmation/work_notification_mapping.json");
    const WORK_XLSX: &[u8] =
        include_bytes!("../../../test/fixtures/building-confirmation/work-notification-template.xlsx");

    #[test]
    fn validates_and_roundtrips_icba_xml() {
        let from_json: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        from_json.validate().unwrap();

        let from_xml = BuildingConfirmationData::from_icba_xml(SAMPLE_XML).unwrap();
        assert_eq!(from_json, from_xml);

        let reserialized = from_json.to_icba_xml().unwrap();
        let reparsed = BuildingConfirmationData::from_icba_xml(&reserialized).unwrap();
        assert_eq!(from_json, reparsed);
    }

    #[test]
    fn diffs_building_amendments() {
        let before: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        let mut after = before.clone();
        after.building.total_floor_area_m2 = 122.5;
        after.building.estimated_cost_thousand_yen = 29800;

        let diff = diff_buildings(&before, &after).unwrap();
        assert_eq!(diff.len(), 2);
        assert!(diff.contains_key("building.totalFloorAreaM2"));
        assert!(diff.contains_key("building.estimatedCostThousandYen"));
    }

    #[test]
    fn fills_docx_form_and_xlsx_template() {
        let data: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        let record = data
            .to_docx_form_record("building-confirmation-application", 1)
            .unwrap();
        let form: Value = serde_json::from_str(SAMPLE_FORM_JSON).unwrap();
        let filled_docx = fill_docx_form(SAMPLE_DOCX, &form, &record).unwrap();
        assert!(!filled_docx.is_empty());

        let mapping: XlsxCellMapping = serde_json::from_str(WORK_MAPPING_JSON).unwrap();
        let filled_xlsx = prefill_xlsx_bytes(WORK_XLSX, &data, &mapping).unwrap();
        let cells = read_xlsx_cells_bytes(&filled_xlsx, &mapping.sheet).unwrap();
        let extracted = extract_mapped_xlsx_fields(&cells, &mapping).unwrap();
        assert_eq!(extracted["applicant.name"], json!("架空 太郎"));
        assert_eq!(extracted["building.primaryUseCode"], json!("08010"));
        assert_eq!(extracted["building.estimatedCostThousandYen"], json!(28500));
    }

    fn worksheet(bytes: &[u8]) -> String {
        let archive = Archive::new(Arc::from(bytes)).unwrap();
        let entry = archive
            .entries()
            .iter()
            .find(|entry| entry.name == "xl/worksheets/sheet1.xml")
            .unwrap();
        String::from_utf8(archive.read(entry).unwrap()).unwrap()
    }

    fn template_with_worksheet(xml: &str) -> Vec<u8> {
        let archive = Archive::new(Arc::from(WORK_XLSX)).unwrap();
        let mut writer = Writer::new();
        for entry in archive.entries() {
            if entry.name == "xl/worksheets/sheet1.xml" {
                writer.add(&entry.name, entry.meta, xml.as_bytes()).unwrap();
            } else {
                writer.copy(&archive, entry).unwrap();
            }
        }
        writer.finish().unwrap()
    }

    #[test]
    fn prefill_reuses_styled_cells_and_inserts_in_worksheet_order() {
        let xml = worksheet(WORK_XLSX)
            .replace(
                r#"</c></row><row r="5">"#,
                r#"</c><c r="D4" s="0" t="inlineStr"><is><t>previous</t></is></c></row><row r="5">"#,
            )
            .replace("</c></row><row r=\"7\">", "</c><c r=\"D5\" s=\"0\"/></row><row r=\"7\">")
            .replace("</sheetData>", "<row r=\"25\"/></sheetData>");
        let template = template_with_worksheet(&xml);
        let mut data: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        data.applicant.name = " =A1 & _x0041_ ".into();
        let mut mapping: XlsxCellMapping = serde_json::from_str(WORK_MAPPING_JSON).unwrap();
        for (field, cell) in [("building.name", "B6"), ("site.useDistrict", "D25")] {
            mapping.fields.insert(
                field.into(),
                XlsxFieldRule { cell: cell.into(), field_type: "text".into() },
            );
        }
        let output = prefill_xlsx_bytes(&template, &data, &mapping).unwrap();
        let filled_xml = worksheet(&output);
        let filled = Document::parse(&filled_xml).unwrap();
        let sheet_data = filled
            .root_element()
            .children()
            .find(|node| node.has_tag_name((SS_NS, "sheetData")))
            .unwrap();
        let rows: Vec<_> = sheet_data.children().filter(|n| n.is_element()).collect();
        assert_eq!(
            rows.iter().map(|row| row.attribute("r").unwrap()).collect::<Vec<_>>(),
            ["1", "4", "5", "6", "7", "9", "11", "13", "15", "17", "19", "25"]);
        let cells = |row: &str| {
            rows.iter().find(|node| node.attribute("r") == Some(row)).unwrap()
                .children().filter(|node| node.has_tag_name((SS_NS, "c")))
        };
        assert_eq!(cells("4").map(|c| c.attribute("r").unwrap()).collect::<Vec<_>>(), ["B4", "D4"]);
        assert_eq!(cells("5").map(|c| c.attribute("r").unwrap()).collect::<Vec<_>>(), ["B5", "D5"]);
        assert_eq!(cells("9").map(|c| c.attribute("r").unwrap()).collect::<Vec<_>>(), ["B9", "D9", "F9", "G9"]);
        assert_eq!(cells("25").next().unwrap().attribute("r"), Some("D25"));
        for row in ["4", "5"] {
            assert_eq!(cells(row).nth(1).unwrap().attribute("s"), Some("0"));
        }
        let name = cells("4")
            .nth(1)
            .unwrap()
            .descendants()
            .find(|node| node.has_tag_name((SS_NS, "t")))
            .unwrap();
        assert_eq!(name.attribute(("http://www.w3.org/XML/1998/namespace", "space")), Some("preserve"));
        assert_eq!(read_xlsx_cells_bytes(&output, &mapping.sheet).unwrap()["D4"], json!(data.applicant.name));
        assert_eq!(xml.split_once("</sheetData>").unwrap().1, filled_xml.split_once("</sheetData>").unwrap().1);
    }

    #[test]
    fn prefill_fills_an_empty_prefixed_sheet_and_rejects_invalid_targets() {
        let template = template_with_worksheet(&format!(
            r#"<x:worksheet xmlns:x="{SS_NS}"><x:dimension ref="A1"/><x:sheetData/></x:worksheet>"#
        ));
        let data: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        let mut mapping: XlsxCellMapping = serde_json::from_str(WORK_MAPPING_JSON).unwrap();
        mapping.fields.retain(|field, _| field == "applicant.name");
        let output = prefill_xlsx_bytes(&template, &data, &mapping).unwrap();
        let xml = worksheet(&output);
        let doc = Document::parse(&xml).unwrap();
        let node = |local| doc.descendants().find(|node| node.has_tag_name((SS_NS, local))).unwrap();
        assert_eq!(node("dimension").attribute("ref"), Some("D4"));
        assert_eq!(node("c").attribute("r"), Some("D4"));
        assert_eq!(node("c").attribute("t"), Some("inlineStr"));
        assert_eq!(node("t").text(), Some(data.applicant.name.as_str()));

        let formula_sheet = template_with_worksheet(&format!(
            r#"<worksheet xmlns="{SS_NS}"><sheetData><row r="4"><c r="D4"><f>1+1</f><v>2</v></c></row></sheetData></worksheet>"#
        ));
        assert!(prefill_xlsx_bytes(&formula_sheet, &data, &mapping).unwrap_err().to_string().contains("formula cell D4"));
        for formula_type in ["array", "dataTable"] {
            let formula_sheet = template_with_worksheet(&format!(
                r#"<worksheet xmlns="{SS_NS}"><sheetData><row r="3"><c r="D3"><f t="{formula_type}" ref="D3:D4">1+1</f><v>2</v></c></row><row r="4"><c r="D4"><v>2</v></c></row></sheetData></worksheet>"#
            ));
            let error = prefill_xlsx_bytes(&formula_sheet, &data, &mapping).unwrap_err();
            assert!(error.to_string().contains("formula cell D4"));
        }
        for invalid_cell in ["XFE4", "D04"] {
            mapping.fields.get_mut("applicant.name").unwrap().cell = invalid_cell.into();
            let error = prefill_xlsx_bytes(&template, &data, &mapping).unwrap_err();
            assert!(error.to_string().contains("Invalid cell reference"));
        }
    }

    #[test]
    fn extracts_ifc_metadata_via_crate_ifc() {
        let meta = extract_ifc_building_metadata(SAMPLE_IFC).unwrap();
        assert_eq!(meta.ifc_schema, "IFC4");
        assert_eq!(meta.building_name.as_deref(), Some("架空邸新築工事"));
        assert_eq!(meta.stories_above, 2);
        assert_eq!(meta.stories_below, 0);
        assert_eq!(meta.storeys[0].gross_floor_area_m2, Some(60.0));
        assert_eq!(meta.storeys[1].gross_floor_area_m2, Some(58.25));
        assert_eq!(meta.total_floor_area_m2, Some(118.25));
    }

    #[test]
    fn ifc_scopes_building_and_storeys_and_converts_units() {
        let source = std::str::from_utf8(SAMPLE_IFC).unwrap()
            .replace("#1=IFCPROJECT('0001',$,'架空邸新築計画',$,$,$,$,$,$);",
                     "#1=IFCPROJECT('0001',$,'架空邸新築計画',$,$,$,$,$,#101);")
            .replace("'GrossFloorArea',$,$,60.00", "'GrossFloorArea',$,$,60000000.")
            .replace("'GrossFloorArea',$,$,58.25", "'GrossFloorArea',$,#104,100.")
            .replace("$,$,$,2.9);", "$,$,$,2900.);")
            .replace("ENDSEC;\nEND-ISO", concat!(r#"
#35=IFCRELAGGREGATES('project',$,$,$,#1,(#2));
#36=IFCRELAGGREGATES('site',$,$,$,#2,(#3,#90));
#37=IFCRELAGGREGATES('building',$,$,$,#3,(#4,#5));
#40=IFCPROPERTYSINGLEVALUE('Structure',$,IFCLABEL('別の構造'),$);
#41=IFCPROPERTYSET('wall',$,'Pset_WallCommon',$,(#40));
#42=IFCWALL('wall',$,'wall',$,$,$,$,$,$);
#43=IFCRELDEFINESBYPROPERTIES('wallpset',$,$,$,(#42),#41);
#44=IFCRELDEFINESBYPROPERTIES('storeypset',$,$,$,(#4),#41);
#45=IFCQUANTITYAREA('GrossFloorArea',$,#105,80.);
#46=IFCELEMENTQUANTITY('buildingarea',$,'Qto_BuildingBaseQuantities',$,$,(#45));
#47=IFCRELDEFINESBYPROPERTIES('buildingqto',$,$,$,(#3),#46);
#90=IFCBUILDING('other',$,'別棟',$,$,$,$,$,$,$,$,$);
#91=IFCBUILDINGSTOREY('other floor',$,'別棟1階',$,$,$,$,$,$,-5000.);
#92=IFCRELAGGREGATES('otherrel',$,$,$,#90,(#91));
#101=IFCUNITASSIGNMENT((#102,#103));
#102=IFCSIUNIT(*,.AREAUNIT.,.MILLI.,.SQUARE_METRE.);
#103=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#104=IFCCONVERSIONBASEDUNIT(#106,.AREAUNIT.,'square foot',#107);
#105=IFCSIUNIT(*,.AREAUNIT.,$,.SQUARE_METRE.);
#106=IFCDIMENSIONALEXPONENTS(2,0,0,0,0,0,0);
#107=IFCMEASUREWITHUNIT(IFCAREAMEASURE(0.09290304),#105);
"#, "ENDSEC;\nEND-ISO"));
        let meta = extract_ifc_building_metadata(source.as_bytes()).unwrap();
        assert_eq!(meta.building_properties["Structure"], json!("木造"));
        assert_eq!(meta.storeys[0].properties["Structure"], json!("別の構造"));
        assert_eq!(meta.storeys.len(), 2);
        assert_eq!(meta.storeys[1].elevation_m, Some(2.9));
        assert_eq!(meta.storeys[0].gross_floor_area_m2, Some(60.0));
        assert!((meta.storeys[1].gross_floor_area_m2.unwrap() - 9.290304).abs() < 1e-10);
        assert!((meta.total_floor_area_m2.unwrap() - 69.290304).abs() < 1e-10);
        assert_eq!(meta.building_gross_floor_area_m2, Some(80.0));
        assert_eq!(meta.stories_below, 0);

        let unknown = source.replace(".AREAUNIT.,'square foot',#107", ".AREAUNIT.,'square foot',#999")
            .replace("$,$,$,2900.);", "$,$,$,$);");
        let meta = extract_ifc_building_metadata(unknown.as_bytes()).unwrap();
        assert_eq!(meta.storeys[0].gross_floor_area_m2, Some(60.0));
        assert_eq!(meta.storeys[1].gross_floor_area_m2, None);
        assert_eq!(meta.total_floor_area_m2, None);
        assert_eq!(meta.stories_unknown, 1);
    }

    #[test]
    fn icba_xml_input_to_markdown_summarizes_icba_and_ignores_other_xml() {
        assert!(!is_icba_xml(b"<root><item>hello</item></root>"));
        assert!(input_to_markdown(b"<root><item>hello</item></root>").unwrap().is_none());

        assert!(is_icba_xml(SAMPLE_XML.as_bytes()));
        let md = input_to_markdown(SAMPLE_XML.as_bytes()).unwrap().expect("icba markdown");
        assert!(md.contains("建築確認申請サマリー:"));
        assert!(md.contains("申請・設計者情報"));
        assert!(md.contains("敷地・建築物・省エネ概要"));
    }

    #[test]
    fn icba_2025_v1_roundtrips_diffs_and_rejects_unsupported_versions_or_codes() {
        let from_json: BuildingConfirmationData = serde_json::from_str(SAMPLE_JSON).unwrap();
        let xml_2025 = from_json
            .to_icba_xml_with_version(IcbaXsdVersion::Icba2025V1)
            .unwrap();
        assert!(xml_2025.contains("<KenchikuKakuninShinsei"));
        assert!(xml_2025.contains(ICBA_2025_NS));
        assert!(is_icba_xml(xml_2025.as_bytes()));

        let parsed = BuildingConfirmationData::from_icba_xml(&xml_2025).unwrap();
        assert_eq!(from_json, parsed);

        let parsed_explicit = BuildingConfirmationData::from_icba_xml_with_version(
            &xml_2025,
            Some(IcbaXsdVersion::Icba2025V1),
        )
        .unwrap();
        assert_eq!(from_json, parsed_explicit);

        let md = input_to_markdown(xml_2025.as_bytes())
            .unwrap()
            .expect("icba 2025 markdown");
        assert!(md.contains("建築確認申請サマリー:"));

        let mut amended = from_json.clone();
        amended.application.kind = "amendment".to_owned();
        amended.building.total_floor_area_m2 += 5.0;
        let amended_xml = amended
            .to_icba_xml_with_version(IcbaXsdVersion::Icba2025V1)
            .unwrap();
        let amended_parsed = BuildingConfirmationData::from_icba_xml(&amended_xml).unwrap();
        let diff = diff_buildings(&parsed, &amended_parsed).unwrap();
        assert!(diff.contains_key("application.kind"));
        assert!(diff.contains_key("building.totalFloorAreaM2"));

        let mismatch_err = BuildingConfirmationData::from_icba_xml_with_version(
            &xml_2025,
            Some(IcbaXsdVersion::SyntheticV1),
        )
        .unwrap_err();
        assert!(mismatch_err.to_string().contains("mismatch"));

        let bad_ver = IcbaXsdVersion::parse("icba-1999-v0").unwrap_err();
        assert!(bad_ver.to_string().contains("Unsupported ICBA XSD version"));

        let bad_code_xml = xml_2025.replace("<KozoCode>01</KozoCode>", "<KozoCode>99</KozoCode>");
        let bad_code_err = BuildingConfirmationData::from_icba_xml(&bad_code_xml).unwrap_err();
        assert!(bad_code_err.to_string().contains("KozoCode"));
    }
}
