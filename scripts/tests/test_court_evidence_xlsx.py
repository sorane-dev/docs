"""Regression checks for evidence numbering and the court statement cell types."""

import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from xml.etree import ElementTree
from zipfile import ZipFile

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

    def write_package(self, portal, statement=None, *, cli=False):
        source = self.root / self.exhibit["forFiling"]
        source.write_bytes(b"%PDF-1.7\ncase exhibit")
        case_path = self.root / "case.json"
        self.case["case"] = "架空事件"
        case_path.write_text(json.dumps(self.case, ensure_ascii=False), encoding="utf-8")
        output = self.root / f"{portal}.zip"
        if cli:
            subprocess.run(
                [sys.executable, str(SCRIPT), "prepare", str(case_path), str(output), "--portal", portal],
                check=True,
                capture_output=True,
            )
        else:
            STATEMENT.write_package(case_path, output, portal, statement)
        return output

    def test_mints_includes_statement_and_only_requested_original(self):
        (self.root / "review.pdf").write_bytes(b"%PDF-1.7\nreview")
        (self.root / "original.docx").write_bytes(b"example")
        self.exhibit["original"] = "original.docx"
        output = self.write_package("mints", "review.pdf")
        with ZipFile(output) as archive:
            report = json.loads(archive.read("manifest.json"))
            entry = report["exhibits"][0]
            self.assertNotIn("outsideRecord", entry)
            self.assertIn("statement/証拠説明書.pdf", archive.namelist())
            self.assertEqual(entry["evidence"]["sha256"],
                             hashlib.sha256(archive.read(entry["evidence"]["path"])).hexdigest())
        output.unlink()
        self.exhibit["includeOriginalOutside"] = True
        with ZipFile(self.write_package("mints", "review.pdf")) as archive:
            self.assertIn("outside-record/甲001-2 original.docx", archive.namelist())

    def test_treees_emits_form_text_and_rejects_outside_record_audio(self):
        self.exhibit.update(kind="electronic", notes="紙を電子化")
        output = self.write_package("treees")
        with ZipFile(output) as archive:
            self.assertFalse(any(name.startswith("statement/") for name in archive.namelist()))
            form = archive.read("treees-form.txt").decode()
            self.assertIn("原本／写し　\n", form)
            self.assertIn("補足事項　紙を電子化", form)
        output.unlink()
        (self.root / "audio.mp3").write_bytes(b"example")
        self.exhibit.update(original="audio.mp3", includeOriginalOutside=True)
        with self.assertRaisesRegex(ValueError, "拡張子"):
            self.write_package("treees")
        self.assertFalse(output.exists())

    def test_treees_preserves_explicit_image_substitution(self):
        for kind, selection, label in [
            ("copy", True, "原本に代え写し（画像情報）"),
            ("copy", False, "写し"),
            ("original", False, "原本"),
            ("electronic", False, ""),
        ]:
            with self.subTest(kind=kind, image_substitution=selection):
                self.exhibit.update(kind=kind, treeesImageSubstitution=selection)
                output = self.write_package("treees", cli=True)
                try:
                    with ZipFile(output) as archive:
                        form = archive.read("treees-form.txt").decode()
                        self.assertIn(f"原本／写し　{label}\n", form)
                        item = json.loads(archive.read("manifest.json"))["exhibits"][0]["evidence"]
                        self.assertEqual(
                            item["sha256"], hashlib.sha256(archive.read(item["path"])).hexdigest()
                        )
                finally:
                    output.unlink()

    def test_rejects_image_substitution_in_other_contexts(self):
        for portal, kind, selection in [
            ("mints", "copy", True),
            ("treees", "original", True),
            ("treees", "electronic", True),
            ("treees", "copy", "true"),
        ]:
            with self.subTest(portal=portal, kind=kind, image_substitution=selection):
                self.exhibit.update(kind=kind, treeesImageSubstitution=selection)
                (self.root / "review.pdf").write_bytes(b"%PDF-1.7\nreview")
                statement = "review.pdf" if portal == "mints" else None
                with self.assertRaisesRegex(ValueError, "treeesImageSubstitution"):
                    self.write_package(portal, statement)
                self.assertFalse((self.root / f"{portal}.zip").exists())


if __name__ == "__main__":
    unittest.main()
