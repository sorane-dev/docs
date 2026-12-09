#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Validate common building confirmation data and bridge to DOCX/XLSX forms."""

import argparse
from datetime import date
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET
import zipfile

SCHEMA_PATH = Path(__file__).with_name("building.schema.json")
SS_NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
XML_NS = "http://www.w3.org/XML/1998/namespace"


def load_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def get_nested(data: dict, dotted_key: str):
    cur = data
    for part in dotted_key.split("."):
        if not isinstance(cur, dict) or part not in cur:
            raise KeyError(f"Missing field: {dotted_key}")
        cur = cur[part]
    return cur


def set_nested(data: dict, dotted_key: str, value) -> None:
    parts = dotted_key.split(".")
    cur = data
    for part in parts[:-1]:
        cur = cur.setdefault(part, {})
    cur[parts[-1]] = value


def _validate_node(value, schema: dict, path: str = "$") -> None:
    if "const" in schema:
        if value != schema["const"]:
            raise ValueError(f"{path}: expected {schema['const']!r}, got {value!r}")
        return
    if "enum" in schema:
        if value not in schema["enum"]:
            raise ValueError(f"{path}: {value!r} not in {schema['enum']!r}")
        return

    t = schema.get("type")
    if t == "object":
        if not isinstance(value, dict):
            raise ValueError(f"{path}: expected object")
        req = schema.get("required", [])
        for key in req:
            if key not in value:
                raise ValueError(f"{path}.{key}: required field missing")
        props = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            extra = set(value.keys()) - set(props.keys())
            if extra:
                raise ValueError(f"{path}: unexpected properties {sorted(extra)}")
        for key, prop_schema in props.items():
            if key in value:
                _validate_node(value[key], prop_schema, f"{path}.{key}")
    elif t == "string":
        if not isinstance(value, str):
            raise ValueError(f"{path}: expected string")
        if "pattern" in schema and not re.search(schema["pattern"], value):
            raise ValueError(f"{path}: string {value!r} does not match {schema['pattern']}")
        if schema.get("format") == "date":
            try:
                date.fromisoformat(value)
            except ValueError as exc:
                raise ValueError(f"{path}: invalid ISO date {value!r}") from exc
    elif t == "integer":
        if type(value) is not int:
            raise ValueError(f"{path}: expected integer")
        if "minimum" in schema and value < schema["minimum"]:
            raise ValueError(f"{path}: {value} < minimum {schema['minimum']}")
        if "maximum" in schema and value > schema["maximum"]:
            raise ValueError(f"{path}: {value} > maximum {schema['maximum']}")
    elif t == "number":
        if type(value) not in (int, float):
            raise ValueError(f"{path}: expected number")
        if "exclusiveMinimum" in schema and value <= schema["exclusiveMinimum"]:
            raise ValueError(f"{path}: {value} <= exclusiveMinimum {schema['exclusiveMinimum']}")


def validate_building(data: dict, schema: dict | None = None) -> dict:
    if schema is None:
        schema = load_json(SCHEMA_PATH)
    _validate_node(data, schema)

    b = data["building"]
    start = date.fromisoformat(b["startDate"])
    comp = date.fromisoformat(b["completionDate"])
    if comp < start:
        raise ValueError("$.building.completionDate: must be on or after startDate")

    if b["storiesAbove"] == 1 and b["totalFloorAreaM2"] < b["buildingAreaM2"] * 0.5:
        raise ValueError("$.building.totalFloorAreaM2: unexpectedly small relative to buildingAreaM2")

    return data


def to_docx_record(data: dict, form_id: str = "building-confirmation-application", version: int = 1) -> dict:
    validate_building(data)
    app = data["application"]
    applicant = data["applicant"]
    designer = data["designer"]
    site = data["site"]
    b = data["building"]
    e = data["energy"]

    return {
        "form": {"id": form_id, "version": version},
        "data": {
            "application.kind": "確認申請" if app["kind"] == "new" else "計画変更確認申請",
            "application.targetAuthority": app["targetAuthority"],
            "application.submissionDate": app["submissionDate"],
            "applicant.name": applicant["name"],
            "applicant.address": applicant["address"],
            "designer.license": f"{designer['licenseClass']}建築士 登録第 {designer['licenseNumber']} 号",
            "designer.name": designer["name"],
            "designer.officeName": designer["officeName"],
            "site.address": site["address"],
            "site.useDistrict": site["useDistrict"],
            "site.fireZone": site["fireZone"],
            "site.siteAreaM2": f"{site['siteAreaM2']:.2f}",
            "building.name": b["name"],
            "building.primaryUse": f"{b['primaryUseLabel']} ({b['primaryUseCode']})",
            "building.workType": b["workType"],
            "building.structure": b["structure"],
            "building.stories": f"地上 {b['storiesAbove']} 階 / 地下 {b['storiesBelow']} 階",
            "building.buildingAreaM2": f"{b['buildingAreaM2']:.2f}",
            "building.totalFloorAreaM2": f"{b['totalFloorAreaM2']:.2f}",
            "building.maxHeightM": f"{b['maxHeightM']:.2f}",
            "energy.compliancePath": f"{e['compliancePath']} (UA={e['uaValue']:.2f}, ηAC={e['etaACValue']:.1f})",
        },
    }


def to_xlsx_cells(data: dict, mapping: dict) -> dict:
    validate_building(data)
    cells = {}
    for dotted_key, spec in mapping["fields"].items():
        cells[spec["cell"]] = get_nested(data, dotted_key)
    return cells


def extract_from_cells(cells: dict, mapping: dict) -> dict:
    extracted = {}
    for dotted_key, spec in mapping["fields"].items():
        ref = spec["cell"]
        raw = cells.get(ref)
        if raw in (None, ""):
            raise ValueError(f"{ref}: missing required value for {dotted_key}")
        ftype = spec["type"]
        if ftype == "integer":
            if isinstance(raw, float) and raw.is_integer():
                raw = int(raw)
            if type(raw) is not int:
                raise ValueError(f"{ref}: expected integer, got {raw!r}")
        elif ftype == "number":
            if type(raw) not in (int, float):
                raise ValueError(f"{ref}: expected number, got {raw!r}")
            raw = float(raw)
        else:
            if not isinstance(raw, str) or not raw.strip():
                raise ValueError(f"{ref}: expected nonempty text, got {raw!r}")
        set_nested(extracted, dotted_key, raw)
    return extracted


def _col_row(ref: str) -> tuple[str, int]:
    m = re.fullmatch(r"([A-Z]+)([0-9]+)", ref)
    if not m:
        raise ValueError(f"Invalid cell reference: {ref}")
    return m.group(1), int(m.group(2))


def _find_sheet_path(zf: zipfile.ZipFile, sheet_name: str) -> str:
    wb_root = ET.fromstring(zf.read("xl/workbook.xml"))
    rels_root = ET.fromstring(zf.read("xl/_rels/workbook.xml.rels"))
    rel_map = {rel.attrib["Id"]: rel.attrib["Target"] for rel in rels_root}
    r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    for sheet in wb_root.findall(f".//{{{SS_NS}}}sheet"):
        if sheet.attrib.get("name") == sheet_name:
            rid = sheet.attrib[f"{{{r_ns}}}id"]
            target = rel_map[rid].lstrip("/")
            return target if target.startswith("xl/") else f"xl/{target}"
    raise ValueError(f"Sheet not found: {sheet_name}")


def _spreadsheet_string(element: ET.Element) -> str:
    # CT_Rst stores visible text in t or r/t. The separate rPh/t runs are
    # pronunciation annotations, not part of the cell's value.
    values = []
    text_tag = f"{{{SS_NS}}}t"
    run_tag = f"{{{SS_NS}}}r"
    for child in element:
        if child.tag == text_tag:
            values.append(child.text or "")
        elif child.tag == run_tag:
            run_text = child.find(text_tag)
            if run_text is not None:
                values.append(run_text.text or "")
    return "".join(values)


def read_xlsx_cells(xlsx_path: Path, sheet_name: str) -> dict:
    with zipfile.ZipFile(xlsx_path, "r") as zf:
        shared_strings = []
        if "xl/sharedStrings.xml" in zf.namelist():
            ss_root = ET.fromstring(zf.read("xl/sharedStrings.xml"))
            for si in ss_root.findall(f"{{{SS_NS}}}si"):
                shared_strings.append(_spreadsheet_string(si))

        sheet_path = _find_sheet_path(zf, sheet_name)
        ws_root = ET.fromstring(zf.read(sheet_path))
        cells = {}
        for c in ws_root.findall(f".//{{{SS_NS}}}c"):
            ref = c.attrib.get("r")
            if not ref:
                continue
            ctype = c.attrib.get("t")
            if ctype == "inlineStr":
                is_el = c.find(f"{{{SS_NS}}}is")
                cells[ref] = _spreadsheet_string(is_el) if is_el is not None else ""
                continue
            v_el = c.find(f"{{{SS_NS}}}v")
            if v_el is None or v_el.text is None:
                continue
            if ctype == "s":
                cells[ref] = shared_strings[int(v_el.text)]
            elif ctype == "str":
                cells[ref] = v_el.text
            else:
                num = float(v_el.text)
                cells[ref] = int(num) if num.is_integer() else num
        return cells


def prefill_xlsx(template_xlsx: Path, data: dict, mapping: dict, out_xlsx: Path) -> None:
    ET.register_namespace("", SS_NS)
    cells_to_write = to_xlsx_cells(data, mapping)
    sheet_name = mapping["sheet"]

    with zipfile.ZipFile(template_xlsx, "r") as zin:
        sheet_path = _find_sheet_path(zin, sheet_name)
        ws_root = ET.fromstring(zin.read(sheet_path))
        sheet_data = ws_root.find(f"{{{SS_NS}}}sheetData")
        if sheet_data is None:
            raise ValueError("Missing sheetData in worksheet")

        row_map = {}
        for row_el in sheet_data.findall(f"{{{SS_NS}}}row"):
            row_map[int(row_el.attrib["r"])] = row_el

        for ref, val in cells_to_write.items():
            _, row_idx = _col_row(ref)
            row_el = row_map.get(row_idx)
            if row_el is None:
                row_el = ET.SubElement(sheet_data, f"{{{SS_NS}}}row", {"r": str(row_idx)})
                row_map[row_idx] = row_el

            cell_el = None
            for c in row_el.findall(f"{{{SS_NS}}}c"):
                if c.attrib.get("r") == ref:
                    cell_el = c
                    break
            if cell_el is None:
                cell_el = ET.SubElement(row_el, f"{{{SS_NS}}}c", {"r": ref})

            for child in list(cell_el):
                cell_el.remove(child)

            if isinstance(val, str):
                cell_el.attrib["t"] = "inlineStr"
                is_el = ET.SubElement(cell_el, f"{{{SS_NS}}}is")
                t_el = ET.SubElement(is_el, f"{{{SS_NS}}}t")
                t_el.text = val
            else:
                cell_el.attrib.pop("t", None)
                v_el = ET.SubElement(cell_el, f"{{{SS_NS}}}v")
                v_el.text = str(val)

        updated_xml = ET.tostring(ws_root, encoding="utf-8", xml_declaration=True)

        out_xlsx.parent.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(out_xlsx, "w", compression=zipfile.ZIP_DEFLATED) as zout:
            for item in zin.infolist():
                if item.filename == sheet_path:
                    zout.writestr(item, updated_xml)
                else:
                    zout.writestr(item, zin.read(item.filename))


def main() -> int:
    parser = argparse.ArgumentParser(description="Building confirmation form & schema tool")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_val = sub.add_parser("validate", help="Validate common building JSON")
    p_val.add_argument("building_json", type=Path)

    p_docx = sub.add_parser("to-docx-record", help="Generate docx_form record.json")
    p_docx.add_argument("building_json", type=Path)
    p_docx.add_argument("out_json", type=Path)

    p_prefill = sub.add_parser("prefill-xlsx", help="Prefill XLSX template from building JSON")
    p_prefill.add_argument("template_xlsx", type=Path)
    p_prefill.add_argument("building_json", type=Path)
    p_prefill.add_argument("mapping_json", type=Path)
    p_prefill.add_argument("out_xlsx", type=Path)

    p_extract = sub.add_parser("extract-xlsx", help="Extract mapped fields from XLSX")
    p_extract.add_argument("xlsx_path", type=Path)
    p_extract.add_argument("mapping_json", type=Path)

    args = parser.parse_args()
    if args.cmd == "validate":
        validate_building(load_json(args.building_json))
        print("OK")
    elif args.cmd == "to-docx-record":
        rec = to_docx_record(load_json(args.building_json))
        args.out_json.write_text(json.dumps(rec, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    elif args.cmd == "prefill-xlsx":
        prefill_xlsx(args.template_xlsx, load_json(args.building_json), load_json(args.mapping_json), args.out_xlsx)
    elif args.cmd == "extract-xlsx":
        mapping = load_json(args.mapping_json)
        cells = read_xlsx_cells(args.xlsx_path, mapping["sheet"])
        print(json.dumps(extract_from_cells(cells, mapping), ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
