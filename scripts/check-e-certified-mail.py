#!/usr/bin/env python3
"""Check local e-content-certified mail files against the supplied Japan Post templates."""

import argparse
import csv
import json
from pathlib import Path
import re
import sys
from xml.etree import ElementTree
from zipfile import BadZipFile, ZipFile

WORD_NS = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
DOCUMENT_XML = "word/document.xml"
MAX_XML_BYTES = 16 * 1024 * 1024
MAX_CSV_BYTES = 8 * 1024 * 1024


def body_xml(path):
    with ZipFile(path) as package:
        part = package.getinfo(DOCUMENT_XML)
        if part.file_size > MAX_XML_BYTES:
            raise ValueError("DOCX main document XML exceeds the inspection limit")
        return ElementTree.fromstring(package.read(part))


def section_layout(section):
    return tuple(
        tuple(sorted(child.attrib.items())) if child is not None else ()
        for child in (section.find(WORD_NS + name) for name in ("pgSz", "pgMar", "textDirection"))
    )


def check_document(path, template):
    reference = body_xml(template)
    document = body_xml(path)
    expected_sections = [section_layout(s) for s in reference.iter(WORD_NS + "sectPr")]
    if len(expected_sections) != 1 or not all(expected_sections[0][:2]):
        raise ValueError("expected a Japan Post DOCX template with one configured section")
    sections = [section_layout(s) for s in document.iter(WORD_NS + "sectPr")]
    problems = []
    if not sections or any(section != expected_sections[0] for section in sections):
        problems.append("用紙サイズ・余白・文字方向が指定雛形と一致しません")
    prohibited_elements = {"tbl", "drawing", "pict", "object", "ruby"}
    found = sorted(el for el in prohibited_elements if next(document.iter(WORD_NS + el), None) is not None)
    if found:
        problems.append("本文に図・表・埋め込みオブジェクト・ルビがあります")
    for index, paragraph in enumerate(document.iter(WORD_NS + "p"), 1):
        for part in paragraph.iter(WORD_NS + "t"):
            try:
                (part.text or "").encode("iso2022_jp")
            except UnicodeEncodeError:
                problems.append(f"本文の第{index}段落にJIS X 0208で表せない文字があります")
                break
    return problems


def csv_rows(path):
    if path.stat().st_size > MAX_CSV_BYTES:
        raise ValueError("CSV exceeds the inspection limit")
    with path.open(encoding="shift_jis", newline="") as source:
        return list(csv.reader(source, strict=True))


def check_csv(path, template):
    reference = csv_rows(template)
    rows = csv_rows(path)
    if len(reference) != 1 or len(reference[0]) != 50:
        raise ValueError("expected Japan Post template03.csv")
    if not rows:
        return ["CSVにヘッダーがありません"]
    problems = []
    header = rows[0]
    if len(header) != 50 or header[:20] != reference[0][:20]:
        problems.append("CSVの列数または先頭20列のヘッダーが指定雛形と一致しません")
    records = rows[1:]
    if not 1 <= len(records) <= 100:
        problems.append("CSVの差出データは1件以上100件以下にしてください")
    for line, row in enumerate(records, 2):
        if len(row) != 50:
            problems.append(f"CSVの第{line}レコードの列数が50列ではありません")
            continue
        for column, width in ((0, 3), (1, 4), (8, 3), (9, 4)):
            if not re.fullmatch(r"[0-9]{" + str(width) + "}", row[column]):
                problems.append(f"CSVの第{line}レコード・第{column + 1}列の郵便番号が半角{width}桁ではありません")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("document", type=Path)
    parser.add_argument("--document-template", required=True, type=Path)
    parser.add_argument("--csv", type=Path)
    parser.add_argument("--csv-template", type=Path)
    args = parser.parse_args()
    if (args.csv is None) != (args.csv_template is None):
        parser.error("--csv and --csv-template must be provided together")
    try:
        problems = check_document(args.document, args.document_template)
        if args.csv:
            problems.extend(check_csv(args.csv, args.csv_template))
    except (OSError, ValueError, csv.Error, KeyError, BadZipFile, ElementTree.ParseError) as error:
        # Parsing diagnostics can otherwise expose submitted text or local paths.
        print(f"入力または雛形を読み取れません ({type(error).__name__})", file=sys.stderr)
        return 2
    print(json.dumps({"findings": problems}, ensure_ascii=False, indent=2))
    return int(bool(problems))


if __name__ == "__main__":
    sys.exit(main())
