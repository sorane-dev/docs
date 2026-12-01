#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Bidirectional bridge between ICBA-style confirmation XML and common building JSON / XLSX."""

import argparse
import json
from pathlib import Path
import xml.etree.ElementTree as ET

from pilot import load_json, prefill_xlsx, validate_building

ICBA_NS = "urn:icba:kenchiku:shinsei:v1"


def _text(parent: ET.Element, tag: str) -> str:
    el = parent.find(f"{{{ICBA_NS}}}{tag}")
    if el is None or el.text is None or not el.text.strip():
        raise ValueError(f"Missing or empty XML element: {tag}")
    return el.text.strip()


def xml_to_building(xml_path: Path) -> dict:
    root = ET.fromstring(xml_path.read_text(encoding="utf-8"))
    app = root.find(f"{{{ICBA_NS}}}Application")
    applicant = root.find(f"{{{ICBA_NS}}}Applicant")
    designer = root.find(f"{{{ICBA_NS}}}Designer")
    site = root.find(f"{{{ICBA_NS}}}Site")
    bldg = root.find(f"{{{ICBA_NS}}}Building")
    energy = root.find(f"{{{ICBA_NS}}}Energy")
    if None in (app, applicant, designer, site, bldg, energy):
        raise ValueError("Missing required top-level section in ICBA XML")

    data = {
        "schemaVersion": 1,
        "application": {
            "kind": _text(app, "Kind"),
            "targetAuthority": _text(app, "TargetAuthority"),
            "submissionDate": _text(app, "SubmissionDate"),
        },
        "applicant": {
            "name": _text(applicant, "Name"),
            "address": _text(applicant, "Address"),
        },
        "designer": {
            "licenseClass": _text(designer, "LicenseClass"),
            "licenseNumber": _text(designer, "LicenseNumber"),
            "name": _text(designer, "Name"),
            "officeName": _text(designer, "OfficeName"),
        },
        "site": {
            "address": _text(site, "Address"),
            "useDistrict": _text(site, "UseDistrict"),
            "fireZone": _text(site, "FireZone"),
            "siteAreaM2": float(_text(site, "SiteAreaM2")),
        },
        "building": {
            "name": _text(bldg, "Name"),
            "primaryUseCode": _text(bldg, "PrimaryUseCode"),
            "primaryUseLabel": _text(bldg, "PrimaryUseLabel"),
            "workType": _text(bldg, "WorkType"),
            "structure": _text(bldg, "Structure"),
            "storiesAbove": int(_text(bldg, "StoriesAbove")),
            "storiesBelow": int(_text(bldg, "StoriesBelow")),
            "buildingAreaM2": float(_text(bldg, "BuildingAreaM2")),
            "totalFloorAreaM2": float(_text(bldg, "TotalFloorAreaM2")),
            "maxHeightM": float(_text(bldg, "MaxHeightM")),
            "startDate": _text(bldg, "StartDate"),
            "completionDate": _text(bldg, "CompletionDate"),
            "estimatedCostThousandYen": int(_text(bldg, "EstimatedCostThousandYen")),
        },
        "energy": {
            "compliancePath": _text(energy, "CompliancePath"),
            "climateZone": int(_text(energy, "ClimateZone")),
            "uaValue": float(_text(energy, "UaValue")),
            "etaACValue": float(_text(energy, "EtaACValue")),
        },
    }
    return validate_building(data)


def building_to_xml(data: dict) -> str:
    validate_building(data)
    ET.register_namespace("", ICBA_NS)
    root = ET.Element(f"{{{ICBA_NS}}}ConfirmationApplication", {"schemaVersion": "1"})

    def add_section(sec_name: str, fields: list[tuple[str, object]]) -> None:
        sec = ET.SubElement(root, f"{{{ICBA_NS}}}{sec_name}")
        for tag, val in fields:
            el = ET.SubElement(sec, f"{{{ICBA_NS}}}{tag}")
            el.text = str(val)

    app = data["application"]
    add_section("Application", [
        ("Kind", app["kind"]),
        ("TargetAuthority", app["targetAuthority"]),
        ("SubmissionDate", app["submissionDate"]),
    ])
    applicant = data["applicant"]
    add_section("Applicant", [
        ("Name", applicant["name"]),
        ("Address", applicant["address"]),
    ])
    designer = data["designer"]
    add_section("Designer", [
        ("LicenseClass", designer["licenseClass"]),
        ("LicenseNumber", designer["licenseNumber"]),
        ("Name", designer["name"]),
        ("OfficeName", designer["officeName"]),
    ])
    site = data["site"]
    add_section("Site", [
        ("Address", site["address"]),
        ("UseDistrict", site["useDistrict"]),
        ("FireZone", site["fireZone"]),
        ("SiteAreaM2", f"{site['siteAreaM2']:.2f}"),
    ])
    b = data["building"]
    add_section("Building", [
        ("Name", b["name"]),
        ("PrimaryUseCode", b["primaryUseCode"]),
        ("PrimaryUseLabel", b["primaryUseLabel"]),
        ("WorkType", b["workType"]),
        ("Structure", b["structure"]),
        ("StoriesAbove", b["storiesAbove"]),
        ("StoriesBelow", b["storiesBelow"]),
        ("BuildingAreaM2", f"{b['buildingAreaM2']:.2f}"),
        ("TotalFloorAreaM2", f"{b['totalFloorAreaM2']:.2f}"),
        ("MaxHeightM", f"{b['maxHeightM']:.2f}"),
        ("StartDate", b["startDate"]),
        ("CompletionDate", b["completionDate"]),
        ("EstimatedCostThousandYen", b["estimatedCostThousandYen"]),
    ])
    e = data["energy"]
    add_section("Energy", [
        ("CompliancePath", e["compliancePath"]),
        ("ClimateZone", e["climateZone"]),
        ("UaValue", f"{e['uaValue']:.2f}"),
        ("EtaACValue", f"{e['etaACValue']:.1f}"),
    ])

    ET.indent(root, space="  ")
    return ET.tostring(root, encoding="unicode", xml_declaration=True) + "\n"


def _flatten(d: dict, prefix: str = "") -> dict:
    out = {}
    for k, v in d.items():
        key = f"{prefix}.{k}" if prefix else k
        if isinstance(v, dict):
            out.update(_flatten(v, key))
        else:
            out[key] = v
    return out


def diff_xml(before_xml: Path, after_xml: Path) -> dict[str, dict]:
    a = _flatten(xml_to_building(before_xml))
    b = _flatten(xml_to_building(after_xml))
    changes = {}
    for key in sorted(set(a) | set(b)):
        if a.get(key) != b.get(key):
            changes[key] = {"before": a.get(key), "after": b.get(key)}
    return changes


def main() -> int:
    parser = argparse.ArgumentParser(description="ICBA XML <-> building JSON / XLSX bridge")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_from = sub.add_parser("from-xml")
    p_from.add_argument("input_xml", type=Path)
    p_from.add_argument("out_json", type=Path)

    p_to = sub.add_parser("to-xml")
    p_to.add_argument("building_json", type=Path)
    p_to.add_argument("out_xml", type=Path)

    p_diff = sub.add_parser("diff")
    p_diff.add_argument("before_xml", type=Path)
    p_diff.add_argument("after_xml", type=Path)

    p_xlsx = sub.add_parser("bridge-xlsx")
    p_xlsx.add_argument("input_xml", type=Path)
    p_xlsx.add_argument("template_xlsx", type=Path)
    p_xlsx.add_argument("mapping_json", type=Path)
    p_xlsx.add_argument("out_xlsx", type=Path)

    args = parser.parse_args()
    if args.cmd == "from-xml":
        data = xml_to_building(args.input_xml)
        args.out_json.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    elif args.cmd == "to-xml":
        xml_str = building_to_xml(load_json(args.building_json))
        args.out_xml.write_text(xml_str, encoding="utf-8")
    elif args.cmd == "diff":
        print(json.dumps(diff_xml(args.before_xml, args.after_xml), ensure_ascii=False, indent=2))
    elif args.cmd == "bridge-xlsx":
        data = xml_to_building(args.input_xml)
        prefill_xlsx(args.template_xlsx, data, load_json(args.mapping_json), args.out_xlsx)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
