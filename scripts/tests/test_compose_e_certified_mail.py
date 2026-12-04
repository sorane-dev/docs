"""Regression tests for the notice XML written by the composer."""

import importlib.util
from pathlib import Path
import unittest
from xml.etree import ElementTree

SCRIPT = Path(__file__).resolve().parents[1] / "compose-e-certified-mail.py"
SPEC = importlib.util.spec_from_file_location("compose_e_certified_mail", SCRIPT)
COMPOSE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(COMPOSE)

NS = {"w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main"}
SAMPLE_XML = (
    f'<w:document xmlns:w="{NS["w"]}"><w:body>'
    '<w:p w:rsidR="006420E8"><w:pPr><w:jc w:val="left"/></w:pPr>'
    '<w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/></w:p>'
    '<w:sectPr><w:textDirection w:val="tbRl"/><w:docGrid w:type="lines"/></w:sectPr>'
    '</w:body></w:document>'
)


class ComposeNoticeTest(unittest.TestCase):
    def test_fills_paragraphs_and_keeps_section_and_bookmark(self):
        lines = COMPOSE.notice_lines("  通知 & <別紙>  \r\n\r\n以上\r\n")
        xml = COMPOSE.fill_document_xml(SAMPLE_XML, lines)
        root = ElementTree.fromstring(xml)
        paragraphs = root.findall("w:body/w:p", NS)
        actual = [p.findtext("w:r/w:t", "", NS) for p in paragraphs]
        self.assertEqual(actual, ["  通知 & <別紙>  ", "", "以上"])
        self.assertTrue(all(p.find("w:pPr/w:jc", NS) is not None for p in paragraphs))
        self.assertEqual(len(root.findall(".//w:bookmarkStart", NS)), 1)
        self.assertEqual(xml.split("<w:sectPr>", 1)[1], SAMPLE_XML.split("<w:sectPr>", 1)[1])

    def test_rejects_unrepresentable_and_control_characters_with_line_number(self):
        for value, message in (("通知\n𠮷", "第2行にJIS"), ("通知\n\t以上", "第2行にタブ")):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, message):
                COMPOSE.notice_lines(value)

    def test_rejects_blank_body(self):
        with self.assertRaisesRegex(ValueError, "本文が空"):
            COMPOSE.notice_lines("\r\n　 \r\n")


if __name__ == "__main__":
    unittest.main()
