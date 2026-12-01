#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Unit tests for archive_check.py."""

from pathlib import Path
import tempfile
import unittest

from archive_check import check_directory, inspect_pdf_bytes


class ArchiveCheckTest(unittest.TestCase):
    def test_inspect_pdfa_and_signature_markers(self):
        sample = (
            b"%PDF-1.7\n"
            b"<pdfaid:part>2</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\n"
            b"/Type/Sig /ByteRange [0 10 20 30]\n%%EOF\n"
        )
        info = inspect_pdf_bytes(sample)
        self.assertTrue(info["validHeader"])
        self.assertTrue(info["hasSignatureDict"])
        self.assertEqual(info["pdfaDeclared"], "2b")

    def test_directory_checks_errors_and_warnings(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "plan.pdf").write_bytes(b"%PDF-1.4\n%%EOF\n")
            (d / "bundle.xdw").write_bytes(b"XDW_DUMMY")
            (d / "empty.pdf").write_bytes(b"")
            report = check_directory(d, max_mb=100)
            self.assertFalse(report["ok"])
            self.assertEqual(report["fileCount"], 3)
            self.assertTrue(any("empty.pdf" in e for e in report["errors"]))
            self.assertTrue(any("bundle.xdw" in w for w in report["warnings"]))
            self.assertTrue(any("plan.pdf" in w for w in report["warnings"]))


if __name__ == "__main__":
    unittest.main()
