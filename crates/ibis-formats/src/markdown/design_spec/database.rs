// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashSet;

use dbml_rs::ast::{RefIdent, Relation};
use sqlparser::{
    ast::Statement,
    dialect::{Dialect, PostgreSqlDialect, SQLiteDialect},
    parser::Parser,
};

use super::{PreviewBlock, table};

pub(super) fn dbml(
    source: &str,
    selected: Option<&str>,
) -> Result<(String, Vec<PreviewBlock>), String> {
    let schema = dbml_rs::parse_dbml(source).map_err(|err| format!("Invalid DBML: {err}"))?;
    let matches = |full: &str, short: &str| selected.is_none_or(|s| s == full || s == short);
    let mut blocks = Vec::new();
    let mut references = Vec::new();
    let mut aliases = HashSet::new();
    for definition in schema.tables() {
        let name = &definition.ident.name.to_string;
        let full = qualified(definition.ident.schema.as_ref(), name);
        if !matches(&full, name) {
            continue;
        }
        if let Some(alias) = &definition.ident.alias {
            aliases.insert(alias.to_string.as_str());
        }
        let rows = definition
            .cols
            .iter()
            .map(|column| {
                let settings = column.settings.as_ref();
                for reference in settings.into_iter().flat_map(|s| &s.refs) {
                    references.push(vec![
                        format!("{full}.{}", column.name.to_string),
                        cardinality(&reference.rel).into(),
                        reference_name(&reference.rhs),
                    ]);
                }
                let attributes = settings
                    .into_iter()
                    .flat_map(|s| &s.attributes)
                    .filter(|attribute| attribute.key.to_string != "ref")
                    .filter_map(|attribute| source.get(attribute.span_range.clone()))
                    .collect::<Vec<_>>()
                    .join(" · ");
                vec![
                    column.name.to_string.clone(),
                    column.r#type.raw.clone(),
                    attributes,
                ]
            })
            .collect();
        blocks.push(table(full.clone(), &["Column", "Type", "Attributes"], rows));
        if let Some(indexes) = &definition.indexes {
            let rows = indexes
                .defs
                .iter()
                .filter_map(|index| source.get(index.span_range.clone()))
                .map(|text| vec![text.trim().into()])
                .collect();
            blocks.push(table(format!("{full} indexes"), &["Definition"], rows));
        }
    }
    require_tables(&blocks, selected)?;
    for reference in schema.refs() {
        let relevant = [&reference.lhs, &reference.rhs].iter().any(|endpoint| {
            let name = &endpoint.table.to_string;
            matches(&qualified(endpoint.schema.as_ref(), name), name)
                || aliases.contains(name.as_str())
        });
        if relevant {
            references.push(vec![
                reference_name(&reference.lhs),
                cardinality(&reference.rel).into(),
                reference_name(&reference.rhs),
            ]);
        }
    }
    if !references.is_empty() {
        blocks.push(table(
            "Relationships".into(),
            &["Endpoint", "Cardinality", "Endpoint"],
            references,
        ));
    }
    Ok(("DBML".into(), blocks))
}

fn qualified(schema: Option<&dbml_rs::ast::Ident>, name: &str) -> String {
    match schema {
        Some(schema) => format!("{}.{name}", schema.to_string),
        None => name.to_owned(),
    }
}

fn reference_name(reference: &RefIdent) -> String {
    let columns = reference
        .compositions
        .iter()
        .map(|column| column.to_string.as_str())
        .collect::<Vec<_>>();
    let name = qualified(reference.schema.as_ref(), &reference.table.to_string);
    match columns.as_slice() {
        [column] => format!("{name}.{column}"),
        _ => format!("{name}.({})", columns.join(", ")),
    }
}

fn cardinality(relation: &Relation) -> &'static str {
    match relation {
        Relation::One2One => "1 : 1",
        Relation::One2Many => "1 : N",
        Relation::Many2One => "N : 1",
        Relation::Many2Many => "N : N",
        Relation::Undef => "",
    }
}

pub(super) fn sql(
    source: &str,
    selected: Option<&str>,
    dialect: Option<&str>,
) -> Result<(String, Vec<PreviewBlock>), String> {
    let (dialect, name): (&dyn Dialect, _) = match dialect.unwrap_or("postgresql") {
        "postgresql" => (&PostgreSqlDialect {}, "PostgreSQL"),
        "sqlite" => (&SQLiteDialect {}, "SQLite"),
        other => return Err(format!("Unsupported SQL dialect: {other}")),
    };
    let statements = Parser::new(dialect)
        .with_recursion_limit(32)
        .try_with_sql(source)
        .and_then(|mut parser| parser.parse_statements())
        .map_err(|err| format!("Invalid {name} DDL: {err}"))?;
    let mut tables = Vec::new();
    let mut indexes = Vec::new();
    for statement in &statements {
        match statement {
            Statement::CreateTable(definition)
                if definition.query.is_none() && !definition.columns.is_empty() =>
            {
                tables.push(definition);
            }
            Statement::CreateIndex(index) => indexes.push(index),
            _ => {
                return Err(
                    "Expected explicit CREATE TABLE and optional CREATE INDEX statements".into(),
                );
            }
        }
    }
    let mut blocks = Vec::new();
    for definition in tables {
        let full = definition.name.to_string();
        let short = definition
            .name
            .0
            .last()
            .and_then(|part| part.as_ident())
            .map(|name| name.value.as_str());
        if selected.is_some_and(|selected| selected != full && Some(selected) != short) {
            continue;
        }
        let rows = definition
            .columns
            .iter()
            .map(|column| {
                let attributes = column
                    .options
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" · ");
                vec![
                    column.name.to_string(),
                    column.data_type.to_string(),
                    attributes,
                ]
            })
            .collect();
        blocks.push(table(full.clone(), &["Column", "Type", "Attributes"], rows));
        let constraints = definition.constraints.iter().map(ToString::to_string);
        let indexes = indexes
            .iter()
            .filter(|index| index.table_name == definition.name)
            .map(ToString::to_string);
        let rows: Vec<_> = constraints
            .chain(indexes)
            .map(|definition| vec![definition])
            .collect();
        if !rows.is_empty() {
            blocks.push(table(
                format!("{full} constraints and indexes"),
                &["Definition"],
                rows,
            ));
        }
    }
    require_tables(&blocks, selected)?;
    Ok((format!("SQL DDL · {name}"), blocks))
}

fn require_tables(blocks: &[PreviewBlock], selected: Option<&str>) -> Result<(), String> {
    if blocks.is_empty() {
        return Err(match selected {
            Some(name) => format!("Table not found: {name}"),
            None => "No table definitions found".into(),
        });
    }
    Ok(())
}
