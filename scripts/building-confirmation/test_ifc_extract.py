#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Unit tests for IFC metadata extraction."""

from pathlib import Path
import unittest

from ifc_extract import parse_ifc_metadata
from pilot import load_json

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
FIXTURE_DIR = ROOT / "test" / "fixtures" / "building-confirmation"


class IfcExtractTest(unittest.TestCase):
    def test_extracts_ifc4_metadata_consistent_with_sample_building(self):
        meta = parse_ifc_metadata(FIXTURE_DIR / "sample-building.ifc")
        expected = load_json(FIXTURE_DIR / "sample-building.json")

        self.assertEqual(meta["ifcSchema"], "IFC4")
        self.assertEqual(meta["buildingName"], expected["building"]["name"])
        self.assertEqual(meta["storiesAbove"], expected["building"]["storiesAbove"])
        self.assertEqual(meta["storiesBelow"], expected["building"]["storiesBelow"])
        self.assertAlmostEqual(meta["totalFloorAreaM2"], expected["building"]["totalFloorAreaM2"])
        self.assertAlmostEqual(meta["buildingProperties"]["BuildingAreaM2"], expected["building"]["buildingAreaM2"])
        self.assertAlmostEqual(meta["buildingProperties"]["MaxHeightM"], expected["building"]["maxHeightM"])
        self.assertEqual(meta["buildingProperties"]["Structure"], expected["building"]["structure"])


if __name__ == "__main__":
    unittest.main()
