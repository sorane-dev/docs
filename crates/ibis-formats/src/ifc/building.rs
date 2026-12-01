// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use super::{
    parse_ref, parse_ref_list, parse_step, parse_step_string, property_set, split_top_level_args,
};
use crate::Error;

type Entities = HashMap<u64, (String, String)>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IfcBuildingMetadata {
    pub ifc_schema: String,
    pub project_name: Option<String>,
    pub building_name: Option<String>,
    pub stories_above: usize,
    pub stories_below: usize,
    pub building_properties: BTreeMap<String, Value>,
    #[serde(default)]
    pub stories_unknown: usize,
    #[serde(default)]
    pub storeys: Vec<IfcStoreyMetadata>,
    pub building_gross_floor_area_m2: Option<f64>,
    pub total_floor_area_m2: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IfcStoreyMetadata {
    pub name: String,
    pub elevation_m: Option<f64>,
    pub gross_floor_area_m2: Option<f64>,
    pub properties: BTreeMap<String, Value>,
}

fn args_for<'a>(entities: &'a Entities, id: u64, expected_kind: &str) -> Option<Vec<&'a str>> {
    let (kind, args) = entities.get(&id)?;
    (kind == expected_kind).then(|| split_top_level_args(args))
}

fn definition_refs(arg: &str) -> Vec<u64> {
    // IFC4 can wrap a list of definitions in the select's type name.
    if let Some((kind, values)) = arg.split_once('(')
        && kind
            .trim()
            .eq_ignore_ascii_case("IFCPROPERTYSETDEFINITIONSET")
        && let Some(values) = values.strip_suffix(')')
    {
        return parse_ref_list(values);
    }
    parse_ref_list(arg)
}

fn property_value(value: String) -> Value {
    if let Ok(integer) = value.parse::<i64>() {
        Value::Number(integer.into())
    } else if let Some(decimal) = value.parse::<f64>().ok().and_then(Number::from_f64) {
        Value::Number(decimal)
    } else {
        Value::String(value)
    }
}

fn properties(entities: &Entities, definitions: &BTreeSet<u64>) -> BTreeMap<String, Value> {
    let mut properties = BTreeMap::new();
    for id in definitions {
        if let Some(set) = property_set(entities, *id) {
            for (key, value) in set.properties {
                properties
                    .entry(key)
                    .or_insert_with(|| property_value(value));
            }
        }
    }
    properties
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn measure(value: &str) -> Option<f64> {
    // A select such as IfcMeasureWithUnit.ValueComponent wraps the real.
    let value = value
        .split_once('(')
        .and_then(|(_, inner)| inner.strip_suffix(')'))
        .unwrap_or(value);
    finite(value.trim().parse().ok()?)
}

fn unit_scale(
    entities: &Entities,
    id: u64,
    unit_type: &str,
    si_name: &str,
    depth: u8,
) -> Option<f64> {
    let (kind, args) = entities.get(&id)?;
    if depth == 0 {
        return None;
    }
    let args = split_top_level_args(args);
    if *args.get(1)? != unit_type {
        return None;
    }
    match kind.as_str() {
        "IFCSIUNIT" if *args.get(3)? == si_name => {
            let exponent = match *args.get(2)? {
                "$" => 0,
                ".EXA." => 18,
                ".PETA." => 15,
                ".TERA." => 12,
                ".GIGA." => 9,
                ".MEGA." => 6,
                ".KILO." => 3,
                ".HECTO." => 2,
                ".DECA." => 1,
                ".DECI." => -1,
                ".CENTI." => -2,
                ".MILLI." => -3,
                ".MICRO." => -6,
                ".NANO." => -9,
                ".PICO." => -12,
                ".FEMTO." => -15,
                ".ATTO." => -18,
                _ => return None,
            };
            let power = if unit_type == ".AREAUNIT." { 2 } else { 1 };
            Some(10_f64.powi(exponent * power))
        }
        "IFCCONVERSIONBASEDUNIT" => {
            let factor = args_for(entities, parse_ref(args.get(3)?)?, "IFCMEASUREWITHUNIT")?;
            let value = measure(factor.first()?)?;
            let scale = unit_scale(
                entities,
                parse_ref(factor.get(1)?)?,
                unit_type,
                si_name,
                depth - 1,
            )?;
            let result = finite(value * scale)?;
            (result > 0.0).then_some(result)
        }
        _ => None,
    }
}

fn project_scale(
    entities: &Entities,
    project: Option<u64>,
    unit_type: &str,
    si_name: &str,
) -> Option<f64> {
    let Some(project) = project else {
        return Some(1.0);
    };
    let project = args_for(entities, project, "IFCPROJECT")?;
    let Some(unit_assignment) = project.get(8).filter(|arg| **arg != "$") else {
        return Some(1.0);
    };
    let assignment = args_for(entities, parse_ref(unit_assignment)?, "IFCUNITASSIGNMENT")?;
    for unit in parse_ref_list(assignment.first()?) {
        let (_, args) = entities.get(&unit)?;
        // All named units carry Dimensions then UnitType. IfcMonetaryUnit
        // has only Currency and does not supply a length or area unit.
        if split_top_level_args(args).get(1) == Some(&unit_type) {
            return unit_scale(entities, unit, unit_type, si_name, 8);
        }
    }
    Some(1.0)
}

fn gross_floor_area(
    entities: &Entities,
    definitions: &BTreeSet<u64>,
    project_area_scale: Option<f64>,
) -> Option<f64> {
    let mut areas = definitions
        .iter()
        .filter_map(|id| args_for(entities, *id, "IFCELEMENTQUANTITY"))
        .flat_map(|args| {
            args.get(5)
                .map(|arg| parse_ref_list(arg))
                .unwrap_or_default()
        })
        .filter_map(|id| args_for(entities, id, "IFCQUANTITYAREA"))
        .filter(|args| {
            args.first()
                .and_then(|arg| parse_step_string(arg))
                .as_deref()
                == Some("GrossFloorArea")
        })
        .map(|args| {
            let scale = match *args.get(2)? {
                "$" => project_area_scale?,
                unit => unit_scale(
                    entities,
                    parse_ref(unit)?,
                    ".AREAUNIT.",
                    ".SQUARE_METRE.",
                    8,
                )?,
            };
            let value = measure(args.get(3)?)?;
            (value >= 0.0).then(|| finite(value * scale)).flatten()
        });
    let first = areas.next()??;
    areas.all(|area| area == Some(first)).then_some(first)
}

/// Extract quantities and properties attached to a building and its storeys,
/// using the same STEP parser as the general IFC preview.
pub fn extract_ifc_building_metadata(data: &[u8]) -> Result<IfcBuildingMetadata, Error> {
    let parsed = parse_step(data)?;
    let entities = &parsed.entities;
    let ids_of = |kind: &str| {
        entities
            .iter()
            .filter(|(_, (found, _))| found == kind)
            .map(|(&id, _)| id)
            .collect::<BTreeSet<_>>()
    };
    let buildings = ids_of("IFCBUILDING");
    let projects = ids_of("IFCPROJECT");
    let building = buildings.first().copied();
    let storey_ids = ids_of("IFCBUILDINGSTOREY");
    let mut children = BTreeMap::<u64, BTreeSet<u64>>::new();
    let mut parents = BTreeMap::<u64, BTreeSet<u64>>::new();
    let mut definitions = HashMap::<u64, BTreeSet<u64>>::new();
    for (kind, args) in entities.values() {
        if !matches!(
            kind.as_str(),
            "IFCRELAGGREGATES" | "IFCRELDEFINESBYPROPERTIES"
        ) {
            continue;
        }
        let args = split_top_level_args(args);
        let [_, _, _, _, left, right, ..] = args.as_slice() else {
            continue;
        };
        if kind == "IFCRELAGGREGATES" {
            if let Some(parent) = parse_ref(left) {
                for child in parse_ref_list(right) {
                    children.entry(parent).or_default().insert(child);
                    parents.entry(child).or_default().insert(parent);
                }
            }
        } else {
            let property_ids = definition_refs(right);
            for object in parse_ref_list(left) {
                definitions.entry(object).or_default().extend(&property_ids);
            }
        }
    }

    let mut selected_storeys = BTreeSet::new();
    let mut project = None;
    if let Some(building) = building {
        let mut stack = vec![building];
        let mut visited = HashSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if projects.contains(&id) {
                project = Some(project.map_or(id, |current: u64| current.min(id)));
            }
            stack.extend(parents.get(&id).into_iter().flatten().copied());
        }

        let mut stack = vec![building];
        let mut visited = HashSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if storey_ids.contains(&id) {
                selected_storeys.insert(id);
            } else if id == building || !buildings.contains(&id) {
                stack.extend(children.get(&id).into_iter().flatten().copied());
            }
        }
        if selected_storeys.is_empty() && buildings.len() == 1 {
            selected_storeys.extend(storey_ids.iter().filter(|&&id| !parents.contains_key(&id)));
        }
    }
    if project.is_none() && projects.len() == 1 {
        project = projects.first().copied();
    }

    let (area_scale, length_scale) = if project.is_none() && projects.len() > 1 {
        (None, None)
    } else {
        (
            project_scale(entities, project, ".AREAUNIT.", ".SQUARE_METRE."),
            project_scale(entities, project, ".LENGTHUNIT.", ".METRE."),
        )
    };
    let name_of = |id, kind| {
        args_for(entities, id, kind)
            .and_then(|args| parse_step_string(args.get(2)?))
            .filter(|name| !name.is_empty())
    };
    let empty_definitions = BTreeSet::new();
    let definitions_of = |id| definitions.get(&id).unwrap_or(&empty_definitions);
    let building_definitions = building.map(definitions_of).unwrap_or(&empty_definitions);

    let mut stories_above = 0;
    let mut stories_below = 0;
    let mut storeys = Vec::new();
    for id in selected_storeys {
        let Some(args) = args_for(entities, id, "IFCBUILDINGSTOREY") else {
            continue;
        };
        let name = name_of(id, "IFCBUILDINGSTOREY")
            .or_else(|| args.get(7).and_then(|arg| parse_step_string(arg)))
            .unwrap_or_else(|| format!("Storey #{id}"));
        let elevation = args.get(9).and_then(|arg| measure(arg));
        match elevation {
            Some(value) if value < 0.0 => stories_below += 1,
            Some(_) => stories_above += 1,
            None => {}
        }
        let definitions = definitions_of(id);
        storeys.push(IfcStoreyMetadata {
            name,
            elevation_m: elevation
                .zip(length_scale)
                .and_then(|(value, scale)| finite(value * scale)),
            gross_floor_area_m2: gross_floor_area(entities, definitions, area_scale),
            properties: properties(entities, definitions),
        });
    }
    let total_floor_area_m2 = if storeys.is_empty() {
        None
    } else {
        storeys
            .iter()
            .try_fold(0.0, |sum, storey| finite(sum + storey.gross_floor_area_m2?))
    };
    Ok(IfcBuildingMetadata {
        ifc_schema: parsed.summary.schema,
        project_name: project.and_then(|id| name_of(id, "IFCPROJECT")),
        building_name: building.and_then(|id| name_of(id, "IFCBUILDING")),
        stories_above,
        stories_below,
        stories_unknown: storeys.len() - stories_above - stories_below,
        building_properties: properties(entities, building_definitions),
        building_gross_floor_area_m2: gross_floor_area(entities, building_definitions, area_scale),
        total_floor_area_m2,
        storeys,
    })
}
