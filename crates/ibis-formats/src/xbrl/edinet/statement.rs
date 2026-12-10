// SPDX-License-Identifier: AGPL-3.0-only
//! Two-period previews of a PublicDoc presentation role using local taxonomy files.

use std::collections::{BTreeMap, BTreeSet};

use ibis_ooxml::zip::Archive;
use roxmltree::Node;
use serde::{Deserialize, Serialize};

use super::taxonomy::{self, Concept, Labels, RoleLabels, STANDARD_LABEL, Schema};
use super::{
    INSTANCE_NS, LINK_NS, MANIFEST_NS, MAX_INSTANCE_BYTES, Members, XLINK_NS, XSI_NS, attr, budget,
    child_text, open_archive, parse, public_instances, public_members, read_entry, row, table,
    unit_measures,
};
use crate::structured_preview::{Preview, PreviewSummary};
use crate::{Error, Opened};

const PARENT_CHILD: &str = "http://www.xbrl.org/2003/arcrole/parent-child";
const CURRENT: &str = "CurrentYearDuration";
const PRIOR: &str = "Prior1YearDuration";
const MAX_STATEMENT_ROWS: usize = 2_000;
const MAX_DEPTH: usize = 64;

#[derive(Deserialize, Serialize)]
pub(super) struct Statement {
    pub instance: String,
    pub role: String,
    pub entity_scheme: String,
    pub entity: String,
    pub periods: [Period; 2],
    pub rows: Vec<StatementRow>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Period {
    pub context: String,
    pub start: String,
    pub end: String,
}

#[derive(Deserialize, Serialize)]
pub(super) struct StatementRow {
    pub label: String,
    pub values: [Option<String>; 2],
    pub unit: String,
    pub depth: usize,
    pub namespace: String,
    pub concept: String,
    pub label_source: String,
}

pub(super) fn read_statement(data: &[u8], taxonomy: &[u8], role: &str) -> Result<Statement, Error> {
    let archive = open_archive(data).ok_or_else(|| Error::new("Expected an EDINET ZIP"))?;
    let (members, manifest) =
        public_members(&archive)?.ok_or_else(|| Error::new("Missing EDINET PublicDoc manifest"))?;
    let manifest = parse(&manifest)?;
    let manifest = manifest.root_element();
    if !manifest.has_tag_name((MANIFEST_NS, "manifest")) {
        return Err(Error::new("Invalid EDINET PublicDoc manifest namespace"));
    }
    let mut instances = public_instances(manifest);
    let instance = instances
        .next()
        .ok_or_else(|| Error::new("Missing PublicDoc instance"))?;
    if instances.next().is_some() {
        return Err(Error::new(
            "Statement preview requires one PublicDoc instance",
        ));
    }

    let mut package = Package {
        archive: &archive,
        members: &members,
        expanded: 0,
    };
    let filename = attr(instance, "preferredFilename");
    let instance = package.read(filename)?;
    let instance = parse(&instance)?;
    let root = instance.root_element();
    if !root.has_tag_name((INSTANCE_NS, "xbrl")) {
        return Err(Error::new(
            "Statement preview requires a normalized XBRL instance",
        ));
    }
    let mut schemas = root
        .children()
        .filter(|n| n.has_tag_name((LINK_NS, "schemaRef")));
    let schema_file = schemas
        .next()
        .and_then(|n| n.attribute((XLINK_NS, "href")))
        .ok_or_else(|| Error::new("Missing PublicDoc schema reference"))?;
    if schemas.next().is_some() {
        return Err(Error::new(
            "Statement preview requires one PublicDoc entry-point schema",
        ));
    }
    let schema = package.read(schema_file)?;
    let schema = parse(&schema)?;
    let schema = schema.root_element();
    let mut taxonomy = FilingTaxonomy {
        local_file: schema_file,
        local: Schema::from_root(schema)?,
        official: Labels::new(taxonomy)?,
        labels: RoleLabels::new(),
    };
    let mut presentation = Presentation::default();
    for child in schema
        .descendants()
        .filter(|n| n.has_tag_name((LINK_NS, "linkbaseRef")))
    {
        let Some(href) = child
            .attribute((XLINK_NS, "href"))
            .filter(|href| local_name(href))
        else {
            continue;
        };
        match child.attribute((XLINK_NS, "role")) {
            Some("http://www.xbrl.org/2003/role/presentationLinkbaseRef") => {
                let bytes = package.read(href)?;
                presentation.add(parse(&bytes)?.root_element(), role, &mut taxonomy)?;
            }
            Some("http://www.xbrl.org/2003/role/labelLinkbaseRef") => {
                let bytes = package.read(href)?;
                let mut labels = std::mem::take(&mut taxonomy.labels);
                taxonomy::collect_labels(parse(&bytes)?.root_element(), &mut labels, |href| {
                    taxonomy.resolve(href)
                })?;
                taxonomy.labels = labels;
            }
            _ => {}
        }
    }

    let current = duration(root, CURRENT)?;
    let prior = duration(root, PRIOR)?;
    if current.entity != prior.entity || prior.end >= current.start {
        return Err(Error::new(
            "Statement periods must be distinct and refer to the same entity",
        ));
    }
    let rows = presentation.rows(&mut taxonomy, root)?;
    let period = |context: &str, duration: &Duration<'_>| Period {
        context: context.to_owned(),
        start: duration.start.to_string(),
        end: duration.end.to_string(),
    };
    Ok(Statement {
        instance: filename.to_owned(),
        role: role.to_owned(),
        entity_scheme: current.entity.0.to_owned(),
        entity: current.entity.1.to_owned(),
        periods: [period(CURRENT, &current), period(PRIOR, &prior)],
        rows,
    })
}

/// Preview one explicit presentation role for the unqualified current and prior year durations.
pub fn open_statement_workbook(data: &[u8], taxonomy: &[u8], role: &str) -> Result<Opened, Error> {
    let statement = read_statement(data, taxonomy, role)?;
    let [current, prior] = &statement.periods;
    let current_heading = format!("当期 {} – {}", current.start, current.end);
    let prior_heading = format!("前期 {} – {}", prior.start, prior.end);
    let rows = statement.rows.iter().map(|entry| row([
        entry.label.as_str(),
        entry.values[0].as_deref().unwrap_or_default(),
        entry.values[1].as_deref().unwrap_or_default(),
        &entry.unit,
        &entry.depth.to_string(),
        &entry.namespace,
        &entry.concept,
        &entry.label_source,
    ])).collect();
    crate::structured_preview::preview_to_workbook(&Preview {
        format: "EDINET",
        fields: Vec::new(),
        credential: None,
        summary: PreviewSummary::default(),
        blocks: vec![
            table(
                "財務諸表",
                ["科目", &current_heading, &prior_heading, "単位", "階層", "名前空間", "タグ", "ラベルの出典"],
                rows,
            ),
            table(
                "出典",
                ["項目", "値"],
                vec![
                    row(["インスタンス", &statement.instance]),
                    row(["表示ロール", &statement.role]),
                    row(["当期コンテキスト", &current.context]),
                    row(["前期コンテキスト", &prior.context]),
                    row(["値", "XBRL記録値（原文の表示単位への換算なし）"]),
                ],
            ),
        ],
    })
    .map_err(Error::new)?
    .ok_or_else(|| Error::new("Cannot open EDINET statement workbook"))
}

fn local_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

struct Package<'a> {
    archive: &'a Archive,
    members: &'a Members<'a>,
    expanded: usize,
}

impl Package<'_> {
    fn read(&mut self, name: &str) -> Result<Vec<u8>, Error> {
        let entry = local_name(name)
            .then(|| self.members.get(format!("XBRL/PublicDoc/{name}").as_str()))
            .flatten()
            .ok_or_else(|| Error::new(format!("Unavailable local PublicDoc member: {name}")))?;
        budget(&mut self.expanded, entry.size)?;
        read_entry(self.archive, entry, MAX_INSTANCE_BYTES)
    }
}

struct FilingTaxonomy<'a> {
    local_file: &'a str,
    local: Schema,
    official: Labels,
    labels: RoleLabels,
}

impl FilingTaxonomy<'_> {
    fn resolve(&mut self, href: &str) -> Result<Option<Concept>, Error> {
        if let Some((file, id)) = href.split_once('#')
            && file == self.local_file
        {
            return Ok(self.local.concept(id));
        }
        self.official.resolve(href)
    }

    fn label(
        &mut self,
        concept: &Concept,
        preferred: &str,
    ) -> Result<(String, &'static str), Error> {
        let labels = self.labels.get(concept);
        if let Some(label) = labels.and_then(|roles| roles.get(preferred)) {
            return Ok((label.clone(), "提出者"));
        }
        if let Some(label) = self.official.label_for_role(concept, preferred)? {
            return Ok((label.to_owned(), "公式"));
        }
        if let Some(label) = labels.and_then(|roles| roles.get(STANDARD_LABEL)) {
            return Ok((label.clone(), "提出者（標準ラベル）"));
        }
        Ok(self
            .official
            .label_for_role(concept, STANDARD_LABEL)?
            .map_or_else(
                || (concept.name.clone(), "タグ"),
                |label| (label.to_owned(), "公式（標準ラベル）"),
            ))
    }
}

struct Duration<'a> {
    entity: (&'a str, &'a str),
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
}

fn duration<'a>(root: Node<'a, '_>, id: &str) -> Result<Duration<'a>, Error> {
    let mut contexts = root
        .children()
        .filter(|n| n.has_tag_name((INSTANCE_NS, "context")) && attr(*n, "id") == id);
    let context = contexts
        .next()
        .ok_or_else(|| Error::new(format!("Missing statement context {id}")))?;
    if contexts.next().is_some()
        || context.descendants().any(|n| {
            n.has_tag_name((INSTANCE_NS, "scenario")) || n.has_tag_name((INSTANCE_NS, "segment"))
        })
    {
        return Err(Error::new(format!(
            "Ambiguous or qualified statement context {id}"
        )));
    }
    let entity = context
        .descendants()
        .find(|n| n.has_tag_name((INSTANCE_NS, "identifier")))
        .and_then(|n| Some((n.attribute("scheme")?, n.text()?)))
        .filter(|(scheme, id)| !scheme.is_empty() && !id.is_empty())
        .ok_or_else(|| Error::new("Missing statement entity identifier"))?;
    let date = |name| {
        chrono::NaiveDate::parse_from_str(child_text(context, name), "%Y-%m-%d")
            .map_err(|_| Error::new(format!("Invalid statement duration {id}")))
    };
    let (start, end) = (date("startDate")?, date("endDate")?);
    if start > end {
        return Err(Error::new(format!("Inverted statement duration {id}")));
    }
    Ok(Duration { entity, start, end })
}

#[derive(Default)]
struct Presentation {
    children: BTreeMap<Concept, Vec<Relationship>>,
    targets: BTreeSet<Concept>,
}

struct Relationship {
    concept: Concept,
    order: f64,
    preferred: String,
}

impl Presentation {
    fn add(
        &mut self,
        root: Node<'_, '_>,
        role: &str,
        taxonomy: &mut FilingTaxonomy<'_>,
    ) -> Result<(), Error> {
        for link in root.children().filter(|n| {
            n.has_tag_name((LINK_NS, "presentationLink"))
                && n.attribute((XLINK_NS, "role")) == Some(role)
        }) {
            let mut locators = BTreeMap::new();
            for locator in link.children().filter(|n| n.has_tag_name((LINK_NS, "loc"))) {
                if let (Some(label), Some(href)) = (
                    locator.attribute((XLINK_NS, "label")),
                    locator.attribute((XLINK_NS, "href")),
                ) {
                    let concept = taxonomy.resolve(href)?.ok_or_else(|| {
                        Error::new(format!("Unresolved statement concept: {href}"))
                    })?;
                    if locators.insert(label, concept).is_some() {
                        return Err(Error::new("Ambiguous statement locator"));
                    }
                }
            }
            for arc in link.children().filter(|n| {
                n.has_tag_name((LINK_NS, "presentationArc"))
                    && n.attribute((XLINK_NS, "arcrole")) == Some(PARENT_CHILD)
            }) {
                if !matches!(arc.attribute("use"), None | Some("optional"))
                    || !matches!(arc.attribute("priority"), None | Some("0"))
                {
                    return Err(Error::new(
                        "Statement presentation overrides require full relationship resolution",
                    ));
                }
                let concept = |name| {
                    arc.attribute((XLINK_NS, name))
                        .and_then(|label| locators.get(label))
                        .cloned()
                        .ok_or_else(|| Error::new("Missing statement presentation locator"))
                };
                let (parent, child) = (concept("from")?, concept("to")?);
                let order = arc
                    .attribute("order")
                    .unwrap_or("1")
                    .parse::<f64>()
                    .ok()
                    .filter(|order| order.is_finite() && *order >= 0.0)
                    .ok_or_else(|| Error::new("Invalid statement presentation order"))?;
                let siblings = self.children.entry(parent).or_default();
                if siblings
                    .iter()
                    .any(|arc| arc.concept == child || arc.order == order)
                {
                    return Err(Error::new("Ambiguous statement presentation order"));
                }
                self.targets.insert(child.clone());
                siblings.push(Relationship {
                    concept: child,
                    order,
                    preferred: arc
                        .attribute("preferredLabel")
                        .unwrap_or(STANDARD_LABEL)
                        .to_owned(),
                });
            }
        }
        Ok(())
    }

    fn rows(
        mut self,
        taxonomy: &mut FilingTaxonomy<'_>,
        instance: Node<'_, '_>,
    ) -> Result<Vec<StatementRow>, Error> {
        for children in self.children.values_mut() {
            children.sort_by(|a, b| a.order.total_cmp(&b.order));
        }
        let facts = Facts::new(instance)?;
        let mut render = Render {
            presentation: &self,
            taxonomy,
            facts,
            visited: BTreeSet::new(),
            rows: Vec::new(),
            entries: 0,
        };
        for root in self.children.keys().filter(|c| !self.targets.contains(*c)) {
            render.branch(root, STANDARD_LABEL, 0)?;
        }
        if render.visited.len() != self.children.len() {
            return Err(Error::new("Cycle in statement presentation"));
        }
        if !render
            .rows
            .iter()
            .any(|row| row.values.iter().flatten().any(|value| !value.is_empty()))
        {
            return Err(Error::new(
                "No facts found for the selected statement role and periods",
            ));
        }
        Ok(render.rows)
    }
}

struct Fact {
    unit: String,
    value: Option<String>,
}

struct Facts {
    periods: BTreeMap<Concept, [Vec<Fact>; 2]>,
}

impl Facts {
    fn new(root: Node<'_, '_>) -> Result<Self, Error> {
        let mut units = BTreeMap::new();
        let mut periods = BTreeMap::<_, [Vec<Fact>; 2]>::new();
        for unit in root
            .children()
            .filter(|n| n.has_tag_name((INSTANCE_NS, "unit")))
        {
            if units
                .insert(attr(unit, "id"), unit_measures(unit))
                .is_some()
            {
                return Err(Error::new("Duplicate statement unit"));
            }
        }
        for node in root.children().filter(Node::is_element) {
            let period = match attr(node, "contextRef") {
                CURRENT => 0,
                PRIOR => 1,
                _ => continue,
            };
            let unit = attr(node, "unitRef");
            if unit.is_empty() {
                continue;
            }
            let name = node.tag_name();
            let concept = Concept {
                namespace: name.namespace().unwrap_or_default().to_owned(),
                name: name.name().to_owned(),
            };
            let nil = matches!(node.attribute((XSI_NS, "nil")), Some("true" | "1"));
            let value = (!nil).then(|| {
                node.children()
                    .filter(Node::is_text)
                    .filter_map(|n| n.text())
                    .collect()
            });
            let measure = units.get(unit).cloned().unwrap_or_default();
            periods.entry(concept).or_default()[period].push(Fact {
                unit: measure,
                value,
            });
        }
        Ok(Self { periods })
    }

    fn values(&self, concept: &Concept) -> Result<[Option<&Fact>; 2], Error> {
        self.periods
            .get(concept)
            .map_or(Ok([None, None]), |periods| {
                let select = |values: &[Fact]| {
                    let first = values.first();
                    if let Some(first) = first
                        && (first.unit.is_empty()
                            || values.iter().any(|value| {
                                value.unit != first.unit || value.value != first.value
                            }))
                    {
                        return Err(Error::new(format!(
                            "Conflicting facts or unknown unit for {}",
                            concept.name
                        )));
                    }
                    Ok(first.map(|_| ()))
                };
                select(&periods[0])?;
                select(&periods[1])?;
                let (current, prior) = (periods[0].first(), periods[1].first());
                if let (Some(current), Some(prior)) = (current, prior)
                    && current.unit != prior.unit
                {
                    return Err(Error::new(format!(
                        "Different units across periods for {}",
                        concept.name
                    )));
                }
                Ok([current, prior])
            })
    }
}

struct Render<'a, 'b> {
    presentation: &'a Presentation,
    taxonomy: &'a mut FilingTaxonomy<'b>,
    facts: Facts,
    visited: BTreeSet<Concept>,
    rows: Vec<StatementRow>,
    entries: usize,
}

impl Render<'_, '_> {
    fn branch(&mut self, concept: &Concept, preferred: &str, depth: usize) -> Result<(), Error> {
        self.entries += 1;
        if depth > MAX_DEPTH || self.entries > MAX_STATEMENT_ROWS {
            return Err(Error::new(
                "Statement presentation exceeds its traversal limit",
            ));
        }
        let position = self.rows.len();
        let [current, prior] = self.facts.values(concept)?;
        let has_facts = current.is_some() || prior.is_some();
        let values = [current, prior].map(|fact| fact.and_then(|fact| fact.value.clone()));
        let unit = current.or(prior).map_or(String::new(), |fact| fact.unit.clone());
        let (label, origin) = self.taxonomy.label(concept, preferred)?;
        self.rows.push(StatementRow {
            label,
            values,
            unit,
            depth,
            namespace: concept.namespace.clone(),
            concept: concept.name.clone(),
            label_source: origin.to_owned(),
        });
        if let Some(children) = self.presentation.children.get(concept) {
            self.visited.insert(concept.clone());
            for child in children {
                self.branch(&child.concept, &child.preferred, depth + 1)?;
            }
        }
        if !has_facts && self.rows.len() == position + 1 {
            self.rows.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xbrl::edinet::tests::package;

    #[test]
    fn statement_uses_presentation_order_and_preferred_filer_labels() {
        // The full workbook and slide round trips use more stack than a
        // default Linux test worker in an unoptimized build.
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_statement_round_trip)
            .unwrap()
            .join()
            .unwrap();
    }

    fn check_statement_round_trip() {
        let manifest = r#"<manifest xmlns="http://disclosure.edinet-fsa.go.jp/2013/manifest"><list>
            <instance type="PublicDoc" preferredFilename="sample.xbrl"/></list></manifest>"#;
        let instance = r#"<xbrl xmlns="http://www.xbrl.org/2003/instance" xmlns:f="urn:filer"
            xmlns:s="http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2023-12-01/jppfs_cor"
            xmlns:l="http://www.xbrl.org/2003/linkbase" xmlns:x="http://www.w3.org/1999/xlink">
            <l:schemaRef x:href="sample.xsd"/>
            <context id="CurrentYearDuration"><entity><identifier scheme="urn:code">1</identifier></entity>
                <period><startDate>2023-04-01</startDate><endDate>2024-03-31</endDate></period></context>
            <context id="Prior1YearDuration"><entity><identifier scheme="urn:code">1</identifier></entity>
                <period><startDate>2022-04-01</startDate><endDate>2023-03-31</endDate></period></context>
            <unit id="JPY"><measure xmlns:iso="http://www.xbrl.org/2003/iso4217">iso:JPY</measure></unit>
            <f:Extension contextRef="CurrentYearDuration" unitRef="JPY">9007199254740993</f:Extension>
            <s:Revenue contextRef="CurrentYearDuration" unitRef="JPY">12</s:Revenue>
            <s:Revenue contextRef="Prior1YearDuration" unitRef="JPY">10</s:Revenue>
            <s:Revenue contextRef="Prior1YearDuration" unitRef="JPY">10</s:Revenue>
        </xbrl>"#;
        let schema = r#"<schema xmlns="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:filer"
            xmlns:l="http://www.xbrl.org/2003/linkbase" xmlns:x="http://www.w3.org/1999/xlink">
            <annotation><appinfo>
                <l:linkbaseRef x:role="http://www.xbrl.org/2003/role/presentationLinkbaseRef" x:href="presentation.xml"/>
                <l:linkbaseRef x:role="http://www.xbrl.org/2003/role/labelLinkbaseRef" x:href="labels.xml"/>
            </appinfo></annotation>
            <element name="Results" id="results"/><element name="Extension" id="extension"/>
        </schema>"#;
        let official_schema = r#"<schema xmlns="http://www.w3.org/2001/XMLSchema"
            targetNamespace="http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2023-12-01/jppfs_cor">
            <element name="Revenue" id="sales"/>
        </schema>"#;
        let revenue = "http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2023-12-01/jppfs_cor_2023-12-01.xsd#sales";
        let links = |body: &str| {
            format!(
                r#"<linkbase xmlns="http://www.xbrl.org/2003/linkbase"
            xmlns:x="http://www.w3.org/1999/xlink">{body}</linkbase>"#
            )
        };
        let presentation = links(&format!(
            r#"<presentationLink x:role="urn:statement">
            <loc x:href="sample.xsd#results" x:label="root"/><loc x:href="{revenue}" x:label="revenue"/>
            <loc x:href="sample.xsd#extension" x:label="extension"/>
            <presentationArc x:arcrole="{PARENT_CHILD}" x:from="root" x:to="extension" order="2"/>
            <presentationArc x:arcrole="{PARENT_CHILD}" x:from="root" x:to="revenue" order="1" preferredLabel="urn:preferred"/>
        </presentationLink>"#
        ));
        let labels = links(&format!(
            r#"<labelLink>
            <loc x:href="{revenue}" x:label="revenue"/><loc x:href="sample.xsd#extension" x:label="extension"/>
            <label x:label="alt" x:role="urn:preferred" xml:lang="ja">営業収益</label>
            <label x:label="std" x:role="{STANDARD_LABEL}" xml:lang="ja">独自科目</label>
            <labelArc x:arcrole="http://www.xbrl.org/2003/arcrole/concept-label" x:from="revenue" x:to="alt"/>
            <labelArc x:arcrole="http://www.xbrl.org/2003/arcrole/concept-label" x:from="extension" x:to="std"/>
        </labelLink>"#
        ));
        let taxonomy = package(&[(
            "taxonomy/jppfs/2023-12-01/jppfs_cor_2023-12-01.xsd",
            official_schema,
        )]);
        let filing = |facts: &str| {
            package(&[
                (super::super::MANIFEST, manifest),
                ("XBRL/PublicDoc/sample.xbrl", facts),
                ("XBRL/PublicDoc/sample.xsd", schema),
                ("XBRL/PublicDoc/presentation.xml", &presentation),
                ("XBRL/PublicDoc/labels.xml", &labels),
            ])
        };
        let workbook =
            open_statement_workbook(&filing(instance), &taxonomy, "urn:statement").unwrap();
        let saved = workbook
            .source
            .save(&workbook.presentation, Default::default())
            .unwrap();
        let reopened = crate::open(saved).unwrap();
        let data = crate::structured_preview::sheet_to_json(&reopened.presentation, 0).unwrap();
        assert!(data.find("営業収益").unwrap() < data.find("独自科目").unwrap());
        for value in [
            "9007199254740993",
            "2023-04-01",
            "2022-04-01",
            "Revenue",
            "提出者",
        ] {
            assert!(data.contains(value), "missing {value}: {data}");
        }
        let report = crate::xbrl::edinet::statement_markdown(
            &filing(instance), &taxonomy, "urn:statement", "Revenue",
        ).unwrap();
        assert!(report.report_markdown.contains("9007199254740993"));
        assert!(report.report_html.contains("<table>"));
        assert!(report.slides_markdown.contains("営業収益"));
        use crate::xbrl::edinet::{is_statement_markdown, statement_chart_concepts};
        assert!(is_statement_markdown(&report.source_markdown, false));
        assert!(report.source_markdown.contains("facts_sha256: "));
        let legacy = report.source_markdown.lines()
            .filter(|line| !line.starts_with("facts_sha256: ") && !line.starts_with("x-ibis-format: "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(is_statement_markdown(&legacy, true));
        assert!(!is_statement_markdown(&legacy, false));
        let selector = "http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2023-12-01/jppfs_cor#Revenue";
        assert_eq!(
            statement_chart_concepts(report.facts_json.as_bytes(), 10).unwrap(),
            [(selector.to_owned(), "営業収益".to_owned())],
        );
        assert_eq!(report.chart_summary, "営業収益（{http://www.xbrl.org/2003/iso4217}JPY）\n当期 12\n前期 10");
        let opened = crate::markdown::open_markdown(report.source_markdown.as_bytes().to_vec()).unwrap();
        let edited_source = report.source_markdown.replace("Revenue", selector);
        let flow = opened.presentation.flow.as_deref().unwrap();
        let (edited, _) = crate::markdown::reparse_markdown_document_with_source_map(
            &edited_source, flow, &mut Vec::new(), Some(&opened.source), Some(&opened.presentation), None,
        ).unwrap();
        let saved = crate::markdown::export_markdown(&edited, &[]);
        assert!(is_statement_markdown(&saved, false));
        assert!(saved.contains(&format!("chart_concept: \"{selector}\"")));
        let reopened = crate::xbrl::edinet::render_statement_markdown(&saved, report.facts_json.as_bytes()).unwrap();
        assert_eq!(reopened.chart_summary, report.chart_summary);
        let regenerated = crate::xbrl::edinet::render_statement_markdown(
            &report.source_markdown, report.facts_json.as_bytes(),
        ).unwrap();
        assert_eq!(regenerated.slides_markdown, report.slides_markdown);
        assert_eq!(regenerated.report_html, report.report_html);
        assert_eq!(regenerated.facts_json, report.facts_json);
        let different_instance = instance.replace(">12</s:Revenue>", ">9876</s:Revenue>");
        let different = crate::xbrl::edinet::statement_markdown(
            &filing(&different_instance), &taxonomy, "urn:statement", "Revenue",
        ).unwrap();
        let different_facts = different.facts_json.as_bytes();
        assert!(different.report_markdown.contains("**9876**"));
        let mismatch = crate::xbrl::edinet::render_statement_markdown(&saved, different_facts)
            .err().expect("the other filing must not render under this source");
        assert!(mismatch.to_string().contains("does not match its Markdown source"));
        let legacy_report = crate::xbrl::edinet::render_statement_markdown(
            &legacy, report.facts_json.as_bytes(),
        ).unwrap();
        assert_eq!(legacy_report.chart_summary, report.chart_summary);
        let compact = serde_json::from_str::<serde_json::Value>(&report.facts_json)
            .unwrap().to_string();
        assert!(crate::xbrl::edinet::render_statement_markdown(&saved, compact.as_bytes()).is_ok());
        let deck = crate::markdown::open_markdown_presentation(report.slides_markdown.into_bytes()).unwrap();
        assert_eq!(deck.presentation.slides.len(), 4);
        assert!(deck.presentation.slides[2].shapes.iter().any(|shape| {
            matches!(&shape.kind, ibis_doc_model::ShapeKind::Chart(_))
        }));
        assert!(crate::xbrl::edinet::render_statement_markdown(
            &report.source_markdown.replace("Revenue", "Extension"), report.facts_json.as_bytes(),
        ).is_err(), "a one-period concept cannot be charted as a comparison");

        let conflict = instance.replacen(">10</s:Revenue>", ">11</s:Revenue>", 1);
        assert!(
            open_statement_workbook(&filing(&conflict), &taxonomy, "urn:statement")
                .err()
                .unwrap()
                .to_string()
                .contains("Conflicting facts")
        );
    }
}
