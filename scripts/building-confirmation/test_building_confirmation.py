#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Unit tests for building confirmation schema validation and DOCX/XLSX bridging."""

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zipfile

from pilot import (
    SS_NS,
    extract_from_cells,
    load_json,
    prefill_xlsx,
    read_xlsx_cells,
    to_docx_record,
    validate_building,
)

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
FIXTURE_DIR = ROOT / "test" / "fixtures" / "building-confirmation"


class BuildingConfirmationTest(unittest.TestCase):
    def setUp(self):
        self.building = load_json(FIXTURE_DIR / "sample-building.json")
        self.work_mapping = load_json(SCRIPT_DIR / "work_notification_mapping.json")
        self.energy_mapping = load_json(SCRIPT_DIR / "energy_spec_mapping.json")

    def test_valid_sample_building(self):
        validated = validate_building(self.building)
        self.assertEqual(validated["building"]["primaryUseCode"], "08010")

    def test_rejects_completion_before_start(self):
        bad = copy.deepcopy(self.building)
        bad["building"]["completionDate"] = "2026-06-01"
        with self.assertRaisesRegex(ValueError, "completionDate"):
            validate_building(bad)

    def test_rejects_invalid_primary_use_code(self):
        bad = copy.deepcopy(self.building)
        bad["building"]["primaryUseCode"] = "ABC"
        with self.assertRaisesRegex(ValueError, "primaryUseCode"):
            validate_building(bad)

    def test_docx_form_fixture_consistency(self):
        form_def = load_json(FIXTURE_DIR / "confirm-application-form.json")
        docx_path = FIXTURE_DIR / "confirm-application-template.docx"
        actual_sha = hashlib.sha256(docx_path.read_bytes()).hexdigest()
        self.assertEqual(form_def["templateSha256"], actual_sha)

        generated = to_docx_record(self.building)
        expected = load_json(FIXTURE_DIR / "confirm-application-record.json")
        self.assertEqual(generated, expected)

        with zipfile.ZipFile(docx_path, "r") as zf:
            doc_xml = zf.read("word/document.xml").decode("utf-8")
        for fid in form_def["fields"]:
            self.assertIn(f'w:val="ibis.form.{fid}"', doc_xml)

    def test_work_notification_xlsx_roundtrip_preserves_merges_and_validations(self):
        template = FIXTURE_DIR / "work-notification-template.xlsx"
        with tempfile.TemporaryDirectory() as tmp:
            out_xlsx = Path(tmp) / "filled-work.xlsx"
            prefill_xlsx(template, self.building, self.work_mapping, out_xlsx)

            cells = read_xlsx_cells(out_xlsx, self.work_mapping["sheet"])
            extracted = extract_from_cells(cells, self.work_mapping)
            self.assertEqual(extracted["applicant"]["name"], self.building["applicant"]["name"])
            self.assertEqual(extracted["building"]["primaryUseCode"], "08010")
            self.assertEqual(extracted["building"]["estimatedCostThousandYen"], 28500)
            self.assertAlmostEqual(extracted["building"]["totalFloorAreaM2"], 118.25)

            with zipfile.ZipFile(out_xlsx, "r") as zf:
                ws_root = ET.fromstring(zf.read("xl/worksheets/sheet1.xml"))
            self.assertIsNotNone(ws_root.find(f"{{{SS_NS}}}mergeCells"))
            self.assertIsNotNone(ws_root.find(f"{{{SS_NS}}}dataValidations"))

    def test_extract_cli_ignores_phonetic_annotations(self):
        template = FIXTURE_DIR / "work-notification-template.xlsx"
        mapping = SCRIPT_DIR / "work_notification_mapping.json"
        ss = f"{{{SS_NS}}}"
        rel_ns = "{http://schemas.openxmlformats.org/package/2006/relationships}"
        types_ns = "{http://schemas.openxmlformats.org/package/2006/content-types}"
        with tempfile.TemporaryDirectory() as tmp:
            filled = Path(tmp) / "filled.xlsx"
            annotated = Path(tmp) / "annotated.xlsx"
            prefill_xlsx(template, self.building, self.work_mapping, filled)
            ws = "xl/worksheets/sheet1.xml"
            rels = "xl/_rels/workbook.xml.rels"
            types = "[Content_Types].xml"
            with zipfile.ZipFile(filled) as zin, zipfile.ZipFile(annotated, "w") as zout:
                sheet = ET.fromstring(zin.read(ws))
                person = sheet.find(f".//{ss}c[@r='D4']")
                person.remove(person.find(f"{ss}is"))
                person.set("t", "s")
                ET.SubElement(person, f"{ss}v").text = "0"
                strings = ET.Element(f"{ss}sst")
                item = ET.SubElement(strings, f"{ss}si")
                for text in ("試験", " 太郎"):
                    run = ET.SubElement(item, f"{ss}r")
                    t = ET.SubElement(run, f"{ss}t")
                    t.set("{http://www.w3.org/XML/1998/namespace}space", "preserve")
                    t.text = text
                ruby = ET.SubElement(item, f"{ss}rPh", {"sb": "0", "eb": "2"})
                ET.SubElement(ruby, f"{ss}t").text = "シケン"

                address = sheet.find(f".//{ss}c[@r='D5']/{ss}is")
                address.find(f"{ss}t").text = "架空市"
                ruby = ET.SubElement(address, f"{ss}rPh", {"sb": "0", "eb": "3"})
                ET.SubElement(ruby, f"{ss}t").text = "カクウシ"

                relationships = ET.fromstring(zin.read(rels))
                ET.SubElement(relationships, f"{rel_ns}Relationship", {
                    "Id": "rIdPhoneticFixture",
                    "Target": "sharedStrings.xml",
                    "Type": "http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings",
                })
                content_types = ET.fromstring(zin.read(types))
                ET.SubElement(content_types, f"{types_ns}Override", {
                    "PartName": "/xl/sharedStrings.xml",
                    "ContentType": "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml",
                })
                replacements = {ws: sheet, rels: relationships, types: content_types}
                for name in zin.namelist():
                    data = ET.tostring(replacements[name]) if name in replacements else zin.read(name)
                    zout.writestr(name, data)
                zout.writestr("xl/sharedStrings.xml", ET.tostring(strings))

            result = subprocess.run(
                [sys.executable, SCRIPT_DIR / "pilot.py", "extract-xlsx", annotated, mapping],
                check=True, capture_output=True, text=True, encoding="utf-8",
            )
            extracted = json.loads(result.stdout)
            self.assertEqual(extracted["applicant"], {"name": "試験 太郎", "address": "架空市"})
            self.assertEqual(extracted["building"]["primaryUseCode"], "08010")
            self.assertEqual(extracted["building"]["totalFloorAreaM2"], 118.25)

    def test_energy_spec_xlsx_roundtrip(self):
        template = FIXTURE_DIR / "energy-spec-template.xlsx"
        with tempfile.TemporaryDirectory() as tmp:
            out_xlsx = Path(tmp) / "filled-energy.xlsx"
            prefill_xlsx(template, self.building, self.energy_mapping, out_xlsx)
            cells = read_xlsx_cells(out_xlsx, self.energy_mapping["sheet"])
            extracted = extract_from_cells(cells, self.energy_mapping)
            self.assertEqual(extracted["energy"]["climateZone"], 6)
            self.assertAlmostEqual(extracted["energy"]["uaValue"], 0.56)
            self.assertAlmostEqual(extracted["energy"]["etaACValue"], 2.4)


if __name__ == "__main__":
    unittest.main()
