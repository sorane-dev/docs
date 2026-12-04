"""Regression checks for evidence numbering and the court statement cell types."""

import importlib.util
from pathlib import Path
import tempfile
import unittest
from xml.etree import ElementTree

SCRIPT = Path(__file__).resolve().parents[1] / "court-evidence-xlsx.py"
SPEC = importlib.util.spec_from_file_location("court_evidence_xlsx", SCRIPT)
STATEMENT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(STATEMENT)


class CourtEvidenceStatementTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        filename = "甲001-2 契約書.pdf"
        (self.root / filename).touch()
        self.exhibit = {
            "number": "甲1-2",
            "title": "契約書",
            "kind": "copy",
            "createdOn": "2026-04-01",
            "creator": "原告",
            "purpose": "契約の内容",
            "forFiling": filename,
        }
        self.case = {
            "evidenceStatement": {
                "caption": "架空地方裁判所 令和8年（ワ）第123号",
                "issuedOn": "2026-12-04",
                "submittedBy": "原告",
            },
            "exhibits": [self.exhibit],
        }

    def test_typed_date_and_branch_number(self):
        cells, last = STATEMENT.form_cells(self.case, self.root)
        self.assertEqual(last, 12)
        self.assertEqual(cells["A12"], "甲001-2")
        self.assertEqual(cells["B12"], "契約書\n写し")
        self.assertEqual(cells["C12"], 46113)

    def test_rejects_another_branch_and_normalized_duplicate(self):
        wrong = "甲001-3 契約書.pdf"
        (self.root / wrong).touch()
        self.exhibit["forFiling"] = wrong
        with self.assertRaisesRegex(ValueError, "一致しません"):
            STATEMENT.form_cells(self.case, self.root)
        self.exhibit["forFiling"] = "甲001-2 契約書.pdf"
        self.case["exhibits"].append(dict(self.exhibit, number="甲001-02"))
        with self.assertRaisesRegex(ValueError, "重複"):
            STATEMENT.form_cells(self.case, self.root)

    def test_formula_like_input_remains_text(self):
        xml = STATEMENT.replace_cell('<c r="E13" s="80"/>', "E13", "=1&2")
        cell = ElementTree.fromstring(xml)
        self.assertEqual(cell.get("s"), "81")
        self.assertEqual(cell.get("t"), "inlineStr")
        self.assertEqual(cell.findtext("is/t"), "=1&2")
        self.assertIsNone(cell.find("f"))


if __name__ == "__main__":
    unittest.main()
