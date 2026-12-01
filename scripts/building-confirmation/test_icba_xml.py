#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Unit tests for ICBA XML bridge."""

from pathlib import Path
import tempfile
import unittest

from icba_xml import building_to_xml, diff_xml, xml_to_building
from pilot import extract_from_cells, load_json, prefill_xlsx, read_xlsx_cells

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
FIXTURE_DIR = ROOT / "test" / "fixtures" / "building-confirmation"


class IcbaXmlTest(unittest.TestCase):
    def test_xml_roundtrip_matches_sample_building(self):
        building = load_json(FIXTURE_DIR / "sample-building.json")
        xml_fixture = FIXTURE_DIR / "sample-icba-application.xml"
        parsed = xml_to_building(xml_fixture)
        self.assertEqual(parsed, building)

        with tempfile.TemporaryDirectory() as tmp:
            out_xml = Path(tmp) / "out.xml"
            out_xml.write_text(building_to_xml(building), encoding="utf-8")
            reparsed = xml_to_building(out_xml)
            self.assertEqual(reparsed, building)

    def test_diff_detects_amendment_changes(self):
        building = load_json(FIXTURE_DIR / "sample-building.json")
        modified = load_json(FIXTURE_DIR / "sample-building.json")
        modified["building"]["totalFloorAreaM2"] = 122.50
        modified["building"]["estimatedCostThousandYen"] = 29800

        with tempfile.TemporaryDirectory() as tmp:
            before_xml = Path(tmp) / "before.xml"
            after_xml = Path(tmp) / "after.xml"
            before_xml.write_text(building_to_xml(building), encoding="utf-8")
            after_xml.write_text(building_to_xml(modified), encoding="utf-8")

            changes = diff_xml(before_xml, after_xml)
            self.assertEqual(set(changes.keys()), {
                "building.totalFloorAreaM2",
                "building.estimatedCostThousandYen",
            })
            self.assertEqual(changes["building.totalFloorAreaM2"]["after"], 122.50)

    def test_xml_to_work_notification_xlsx_bridge(self):
        parsed = xml_to_building(FIXTURE_DIR / "sample-icba-application.xml")
        mapping = load_json(SCRIPT_DIR / "work_notification_mapping.json")
        template = FIXTURE_DIR / "work-notification-template.xlsx"
        with tempfile.TemporaryDirectory() as tmp:
            out_xlsx = Path(tmp) / "from-xml.xlsx"
            prefill_xlsx(template, parsed, mapping, out_xlsx)
            cells = read_xlsx_cells(out_xlsx, mapping["sheet"])
            extracted = extract_from_cells(cells, mapping)
            self.assertEqual(extracted["building"]["primaryUseCode"], "08010")
            self.assertEqual(extracted["applicant"]["name"], "架空 太郎")


if __name__ == "__main__":
    unittest.main()
