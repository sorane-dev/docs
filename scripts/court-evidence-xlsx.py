#!/usr/bin/env python3
"""Fill the court's published evidence statement XLSX from a case JSON file."""

import argparse
from datetime import date
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from xml.sax.saxutils import escape
from zipfile import ZipFile

TEMPLATE_SHA256 = "9c9c2db1aafbff449a80413b5daeb2ac20b057d9ccc4059ba3cfcb15cf8c46ce"
WORKBOOK = "xl/workbook.xml"
SHEET = "xl/worksheets/sheet1.xml"
FIRST_ROW = 12
LAST_ROW = 20
NUMBER = r"([甲乙丙丁戊][A-Za-z]*)([0-9]+)(?:-([0-9]+))?"
EVIDENCE_SUFFIX = {"original": "原本", "copy": "写し", "electronic": ""}


def text(value, label, *, optional=False):
    if not isinstance(value, str) or (not optional and not value.strip()):
        raise ValueError(f"{label}には文字列を入力してください")
    return value


def iso_date(value, label):
    try:
        parsed = date.fromisoformat(text(value, label))
    except ValueError as error:
        raise ValueError(f"{label}にはYYYY-MM-DDの日付を入力してください") from error
    if parsed.isoformat() != value:
        raise ValueError(f"{label}にはYYYY-MM-DDの日付を入力してください")
    return parsed


def evidence_number(value):
    match = re.fullmatch(NUMBER, value)
    if match is None or not match[2].strip("0") or (match[3] and not match[3].strip("0")):
        raise ValueError(f"号証の形式を確認してください ({value})")
    prefix, main, part = match.groups()
    main = main.lstrip("0").zfill(3)
    return f"{prefix.upper()}{main}" + (f"-{part.lstrip('0')}" if part else "")


def local_filing_file(case_dir, value):
    relative = Path(text(value, "提出用ファイル"))
    path = (case_dir / relative).resolve(strict=True)
    if relative.is_absolute() or not path.is_relative_to(case_dir) or not path.is_file():
        raise ValueError("提出用ファイルには案件フォルダー内のファイルを指定してください")
    return relative.name


def form_cells(case, case_dir):
    header = case["evidenceStatement"]
    sequence = header.get("sequence", 1)
    if type(sequence) is not int or sequence < 1:
        raise ValueError("証拠説明書の通し番号には正の整数を指定してください")
    issued = iso_date(header["issuedOn"], "提出日")
    cells = {
        "A3": text(header["caption"], "裁判所・事件番号"),
        "C5": f"証 拠 説 明 書（{sequence}）",
        "E6": f"{issued.year}年{issued.month}月{issued.day}日",
        "B8": text(header["submittedBy"], "提出者"),
    }
    exhibits = case["exhibits"]
    if not 1 <= len(exhibits) <= LAST_ROW - FIRST_ROW + 1:
        raise ValueError("公式雛形1冊の明細には1件から9件まで指定できます")
    seen = set()
    for index, exhibit in enumerate(exhibits, FIRST_ROW):
        number = evidence_number(text(exhibit["number"], "号証"))
        if number in seen:
            raise ValueError(f"号証が重複しています ({number})")
        seen.add(number)
        filename = local_filing_file(case_dir, exhibit["forFiling"])
        prefix = re.match(NUMBER + r"(?=[\s_.]|$)", filename)
        if prefix is None or evidence_number(prefix[0]) != number:
            raise ValueError(f"提出用ファイル名の先頭と号証が一致しません ({number})")
        title = text(exhibit["title"], f"{number} 標目")
        kind = exhibit["kind"]
        if kind not in EVIDENCE_SUFFIX:
            raise ValueError(f"原本・写し・電磁的記録の区分を確認してください ({number})")
        suffix = EVIDENCE_SUFFIX[kind]
        if suffix:
            title += f"\n{suffix}"
        notes = text(exhibit.get("notes", ""), f"{number} 備考", optional=True)
        created = exhibit.get("createdOn")
        serial = None
        if created:
            created_date = iso_date(created, f"{number} 作成年月日")
            if created_date < date(1900, 1, 1):
                raise ValueError(f"作成年月日には1900年以降の日付を指定してください ({number})")
            serial = (created_date - date(1899, 12, 31)).days
            if created_date >= date(1900, 3, 1):
                serial += 1  # Excel reserves serial 60 for the fictitious 1900-02-29.
        elif created is not None or not notes.strip():
            raise ValueError(f"作成年月日を記入するか、不明の事情を備考に記載してください ({number})")
        values = (number, title, serial, text(exhibit["creator"], f"{number} 作成者"),
                  text(exhibit["purpose"], f"{number} 立証趣旨"), notes)
        cells.update((f"{column}{index}", value) for column, value in zip("ABCDEF", values))
    return cells, index


def excel_text(value):
    value = value.replace("\r\n", "\n").replace("\r", "\n")
    if re.search(r"[\x00-\x08\x0b\x0c\x0e-\x1f\ud800-\udfff\ufffe\uffff]", value):
        raise ValueError("Excelに書き込めない文字が含まれています")
    if len(value.encode("utf-16-le")) // 2 > 32767:
        raise ValueError("Excelのセルの文字数上限を超えています")
    # Escape literal Excel escape-looking text as well as XML markup.
    return escape(re.sub(r"_(?=x[0-9a-fA-F]{4}_)", "_x005F_", value))


def replace_cell(xml, cell, value):
    if value is None or value == "":
        return xml

    # These exact cells and styles belong to the hash-pinned worksheet.
    pattern = rf'<c r="{cell}" s="([0-9]+)"(?:/>| t="s"><v>[0-9]+</v></c>)'
    def cell_xml(match):
        style = match[1]
        if cell.startswith("E") and style == "80":
            style = "81"  # Same court style with wrapping enabled.
        start = f'<c r="{cell}" s="{style}"'
        if isinstance(value, int):
            return f"{start}><v>{value}</v></c>"
        return f'{start} t="inlineStr"><is><t xml:space="preserve">{excel_text(value)}</t></is></c>'

    xml, count = re.subn(pattern, cell_xml, xml)
    if count != 1:
        raise ValueError(f"公式雛形の入力欄が見つかりません ({cell})")
    return xml


def write_statement(case_path, template_path, output_path):
    case_path = case_path.resolve(strict=True)
    with case_path.open(encoding="utf-8") as source:
        cells, last = form_cells(json.load(source), case_path.parent)
    if output_path.suffix.lower() != ".xlsx":
        raise ValueError("出力先の拡張子には.xlsxを指定してください")
    with template_path.open("rb") as source:
        template_bytes = source.read(256 * 1024)
    if hashlib.sha256(template_bytes).hexdigest() != TEMPLATE_SHA256:
        raise ValueError("対応する裁判所公式雛形 shouko_setsumeisho_f3.xlsx を指定してください")
    scratch = None
    try:
        with ZipFile(BytesIO(template_bytes)) as source:
            sheet = source.read(SHEET).decode()
            for cell, value in cells.items():
                sheet = replace_cell(sheet, cell, value)
            sheet = sheet.replace('<autoFilter ref="A11:F11"', f'<autoFilter ref="A11:F{last}"', 1)
            sheet = re.sub(r"<sortState\b[^>]*>.*?</sortState>", "", sheet, count=1)
            workbook = source.read(WORKBOOK).decode().replace(
                "$A$11:$F$11</definedName>", f"$A$11:$F${last}</definedName>", 1
            )
            with tempfile.NamedTemporaryFile(dir=output_path.parent, delete=False) as staged:
                scratch = Path(staged.name)
                with ZipFile(staged, "w") as output:
                    for entry in source.infolist():
                        replacement = {SHEET: sheet, WORKBOOK: workbook}.get(entry.filename)
                        output.writestr(entry, replacement.encode() if replacement is not None else source.read(entry))
        os.link(scratch, output_path)  # Publish the complete archive without overwriting an existing file.
    finally:
        if scratch is not None:
            scratch.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", type=Path)
    parser.add_argument("template", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        write_statement(args.case, args.template, args.output)
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"証拠説明書を出力できませんでした ({error})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
