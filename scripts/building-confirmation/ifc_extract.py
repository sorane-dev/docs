#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Lightweight IFC (ISO 10303-21 STEP SPF) metadata & area extractor for building confirmation."""

import argparse
import json
from pathlib import Path
import re

ENTITY_RE = re.compile(r"^\s*#(\d+)\s*=\s*([A-Z0-9_]+)\s*\((.*)\)\s*;\s*$")
SCHEMA_RE = re.compile(r"FILE_SCHEMA\s*\(\s*\(\s*'([^']+)'")


def _split_args(raw: str) -> list[str]:
    args = []
    buf = []
    depth = 0
    in_str = False
    i = 0
    while i < len(raw):
        ch = raw[i]
        if ch == "'":
            if in_str and i + 1 < len(raw) and raw[i + 1] == "'":
                buf.append("'")
                i += 2
                continue
            in_str = not in_str
            buf.append(ch)
        elif not in_str:
            if ch == "(":
                depth += 1
                buf.append(ch)
            elif ch == ")":
                depth -= 1
                buf.append(ch)
            elif ch == "," and depth == 0:
                args.append("".join(buf).strip())
                buf = []
            else:
                buf.append(ch)
        else:
            buf.append(ch)
        i += 1
    if buf:
        args.append("".join(buf).strip())
    return args


def _unquote(val: str) -> str | None:
    if val in ("$", "*"):
        return None
    if val.startswith("'") and val.endswith("'"):
        return val[1:-1]
    return val


def _decode_step_str(s: str | None) -> str | None:
    if s is None:
        return None
    # Handle basic \X2\...\X0\ UTF-16BE STEP escapes if present
    def _repl(m):
        hex_str = m.group(1)
        return bytes.fromhex(hex_str).decode("utf-16-be")

    return re.sub(r"\\X2\\([0-9A-Fa-f]+)\\X0\\", _repl, s)


def _parse_ref_list(val: str) -> list[int]:
    val = val.strip()
    if not (val.startswith("(") and val.endswith(")")):
        return []
    inner = val[1:-1].strip()
    if not inner:
        return []
    return [int(x.strip().lstrip("#")) for x in inner.split(",") if x.strip().startswith("#")]


def _parse_numeric_wrapper(val: str) -> float | None:
    m = re.search(r"\(\s*([-+]?\d+(?:\.\d+)?)\s*\)", val)
    if m:
        return float(m.group(1))
    try:
        return float(val)
    except ValueError:
        return None


def parse_ifc_metadata(ifc_path: Path) -> dict:
    text = ifc_path.read_text(encoding="utf-8")
    schema_m = SCHEMA_RE.search(text)
    ifc_schema = schema_m.group(1) if schema_m else "UNKNOWN"

    entities: dict[int, tuple[str, list[str]]] = {}
    for line in text.splitlines():
        m = ENTITY_RE.match(line)
        if m:
            eid = int(m.group(1))
            etype = m.group(2)
            args = _split_args(m.group(3))
            entities[eid] = (etype, args)

    project_name = None
    building_name = None
    storeys = []
    quantities: dict[int, dict[str, float]] = {}
    properties: dict[int, dict[str, str | float]] = {}

    for eid, (etype, args) in entities.items():
        if etype == "IFCPROJECT" and len(args) > 2:
            project_name = _decode_step_str(_unquote(args[2]))
        elif etype == "IFCBUILDING" and len(args) > 2:
            building_name = _decode_step_str(_unquote(args[2]))
        elif etype == "IFCBUILDINGSTOREY" and len(args) > 2:
            sname = _decode_step_str(_unquote(args[2])) or f"Storey#{eid}"
            elev = float(args[9]) if len(args) > 9 and args[9] not in ("$", "*") else 0.0
            storeys.append({"id": eid, "name": sname, "elevationM": elev})
        elif etype == "IFCELEMENTQUANTITY" and len(args) > 5:
            qmap = {}
            for qref in _parse_ref_list(args[5]):
                qent = entities.get(qref)
                if qent and qent[0].startswith("IFCQUANTITY") and len(qent[1]) >= 4:
                    qname = _decode_step_str(_unquote(qent[1][0]))
                    qval = _parse_numeric_wrapper(qent[1][3])
                    if qname and qval is not None:
                        qmap[qname] = qval
            quantities[eid] = qmap
        elif etype == "IFCPROPERTYSET" and len(args) > 4:
            pmap = {}
            for pref in _parse_ref_list(args[4]):
                pent = entities.get(pref)
                if pent and pent[0] == "IFCPROPERTYSINGLEVALUE" and len(pent[1]) >= 3:
                    pname = _decode_step_str(_unquote(pent[1][0]))
                    raw_val = pent[1][2]
                    num = _parse_numeric_wrapper(raw_val)
                    if pname:
                        if num is not None:
                            pmap[pname] = num
                        else:
                            m_str = re.match(r"^[A-Z0-9_]+\(\s*'((?:[^']|'')*)'\s*\)$", raw_val)
                            inner = m_str.group(1).replace("''", "'") if m_str else _unquote(raw_val)
                            pmap[pname] = _decode_step_str(inner) or raw_val
            properties[eid] = pmap

    # Link quantities/properties back to building/storeys via IFCRELDEFINESBYPROPERTIES
    storey_areas: dict[int, float] = {}
    building_props: dict[str, str | float] = {}
    for _, (etype, args) in entities.items():
        if etype == "IFCRELDEFINESBYPROPERTIES" and len(args) >= 6:
            related = _parse_ref_list(args[4])
            prop_def = int(args[5].lstrip("#")) if args[5].startswith("#") else None
            if prop_def in quantities:
                qmap = quantities[prop_def]
                area = qmap.get("GrossFloorArea") or qmap.get("NetFloorArea")
                if area is not None:
                    for obj_id in related:
                        if any(s["id"] == obj_id for s in storeys):
                            storey_areas[obj_id] = area
            if prop_def in properties:
                for obj_id in related:
                    if entities.get(obj_id, ("", []))[0] == "IFCBUILDING":
                        building_props.update(properties[prop_def])

    for s in storeys:
        if s["id"] in storey_areas:
            s["grossFloorAreaM2"] = storey_areas[s["id"]]

    above_count = sum(1 for s in storeys if s["elevationM"] >= 0.0)
    below_count = sum(1 for s in storeys if s["elevationM"] < 0.0)
    total_floor_area = round(sum(storey_areas.values()), 2) if storey_areas else None

    return {
        "ifcSchema": ifc_schema,
        "projectName": project_name,
        "buildingName": building_name,
        "storiesAbove": above_count,
        "storiesBelow": below_count,
        "totalFloorAreaM2": total_floor_area,
        "buildingProperties": building_props,
        "storeys": [{k: v for k, v in s.items() if k != "id"} for s in storeys],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Extract building confirmation metadata from IFC STEP file")
    parser.add_argument("ifc_path", type=Path)
    args = parser.parse_args()
    print(json.dumps(parse_ifc_metadata(args.ifc_path), ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
