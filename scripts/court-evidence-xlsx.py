#!/usr/bin/env python3
"""Fill the court's published evidence statement XLSX from a case JSON file."""

import argparse
from contextlib import contextmanager
from datetime import date
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import unicodedata
from xml.sax.saxutils import escape
from zipfile import ZIP_DEFLATED, ZipFile

TEMPLATE_SHA256 = "9c9c2db1aafbff449a80413b5daeb2ac20b057d9ccc4059ba3cfcb15cf8c46ce"
WORKBOOK = "xl/workbook.xml"
SHEET = "xl/worksheets/sheet1.xml"
FIRST_ROW = 12
LAST_ROW = 20
NUMBER = r"([甲乙丙丁戊][A-Za-z]*)([0-9]+)(?:-([0-9]+))?"
EVIDENCE_SUFFIX = {"original": "原本", "copy": "写し", "electronic": ""}
TREEES_IMAGE_SUBSTITUTION = "原本に代え写し（画像情報）"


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


def local_filing_path(case_dir, value):
    relative = Path(text(value, "提出用ファイル"))
    path = (case_dir / relative).resolve(strict=True)
    if relative.is_absolute() or not path.is_relative_to(case_dir) or not path.is_file():
        raise ValueError("提出用ファイルには案件フォルダー内のファイルを指定してください")
    return path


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
    for index, row in enumerate(evidence_rows(exhibits, case_dir), FIRST_ROW):
        title = row["title"]
        suffix = EVIDENCE_SUFFIX[row["kind"]]
        if suffix:
            title += f"\n{suffix}"
        serial = None
        if row["created"]:
            created = row["created"]
            serial = (created - date(1899, 12, 31)).days
            if created >= date(1900, 3, 1):
                serial += 1  # Excel reserves serial 60 for the fictitious 1900-02-29.
        values = (row["number"], title, serial, row["creator"], row["purpose"], row["notes"])
        cells.update((f"{column}{index}", value) for column, value in zip("ABCDEF", values))
    return cells, index


def evidence_rows(exhibits, case_dir):
    seen = set()
    for exhibit in exhibits:
        number = evidence_number(text(exhibit["number"], "号証"))
        if number in seen:
            raise ValueError(f"号証が重複しています ({number})")
        seen.add(number)
        path = local_filing_path(case_dir, exhibit["forFiling"])
        filename = Path(exhibit["forFiling"]).name
        prefix = re.match(NUMBER + r"(?=[\s_.]|$)", filename)
        if prefix is None or evidence_number(prefix[0]) != number:
            raise ValueError(f"提出用ファイル名の先頭と号証が一致しません ({number})")
        kind = exhibit["kind"]
        if kind not in EVIDENCE_SUFFIX:
            raise ValueError(f"原本・写し・電磁的記録の区分を確認してください ({number})")
        notes = text(exhibit.get("notes", ""), f"{number} 備考", optional=True)
        created = exhibit.get("createdOn")
        if created:
            created = iso_date(created, f"{number} 作成年月日")
            if created < date(1900, 1, 1):
                raise ValueError(f"作成年月日には1900年以降の日付を指定してください ({number})")
        elif created is not None or not notes.strip():
            raise ValueError(f"作成年月日を記入するか、不明の事情を備考に記載してください ({number})")
        yield {
            "number": number,
            "filename": number + filename[prefix.end():],
            "path": path,
            "kind": kind,
            "title": text(exhibit["title"], f"{number} 標目"),
            "created": created,
            "creator": text(exhibit["creator"], f"{number} 作成者"),
            "purpose": text(exhibit["purpose"], f"{number} 立証趣旨"),
            "notes": notes,
        }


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
    with ZipFile(BytesIO(template_bytes)) as source:
        sheet = source.read(SHEET).decode()
        for cell, value in cells.items():
            sheet = replace_cell(sheet, cell, value)
        sheet = sheet.replace('<autoFilter ref="A11:F11"', f'<autoFilter ref="A11:F{last}"', 1)
        sheet = re.sub(r"<sortState\b[^>]*>.*?</sortState>", "", sheet, count=1)
        workbook = source.read(WORKBOOK).decode().replace(
            "$A$11:$F$11</definedName>", f"$A$11:$F${last}</definedName>", 1
        )
        replacements = {SHEET: sheet.encode(), WORKBOOK: workbook.encode()}
        with new_archive(output_path) as output:
            for entry in source.infolist():
                data = replacements[entry.filename] if entry.filename in replacements else source.read(entry)
                output.writestr(entry, data)


@contextmanager
def new_archive(output_path):
    with tempfile.NamedTemporaryFile(dir=output_path.parent, delete=False) as staged:
        scratch = Path(staged.name)
    try:
        with ZipFile(scratch, "w", compression=ZIP_DEFLATED) as archive:
            yield archive
        os.link(scratch, output_path)  # Publish without overwriting an existing file.
    finally:
        scratch.unlink()


RECORD_FORMATS = {".pdf", ".mp4", ".mp3", ".jpeg", ".jpg", ".png"}
OFFICE_FORMATS = {".docx", ".xlsx", ".pptx"}
OUTSIDE_FORMATS = {
    "mints": RECORD_FORMATS | OFFICE_FORMATS,
    "treees": (RECORD_FORMATS - {".mp4", ".mp3"}) | OFFICE_FORMATS,
}


def check_upload_path(source, filename, allowed):
    suffix = Path(filename).suffix.lower()
    if suffix != source.suffix.lower() or suffix not in allowed:
        raise ValueError(f"この提出先に対応する拡張子ではありません ({source.name})")
    if suffix == ".pdf":
        with source.open("rb") as stream:
            if stream.read(5) != b"%PDF-":
                raise ValueError(f"PDFヘッダーが見つかりません ({source.name})")


def copy_for_package(archive, source, target, seen):
    key = unicodedata.normalize("NFC", target).casefold()
    if key in seen or any(c in target for c in '\\:*?<>"|') or any(ord(c) < 32 for c in target):
        raise ValueError(f"提出用ファイル名が重複しているか、使用できない文字を含みます ({target})")
    seen.add(key)
    digest = hashlib.sha256()
    size = 0
    with source.open("rb") as stream, archive.open(target, "w", force_zip64=True) as member:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
            size += len(block)
            member.write(block)
    if size == 0:
        raise ValueError(f"空の提出用ファイルです ({target})")
    return {"path": target, "bytes": size, "sha256": digest.hexdigest()}


def write_package(case_path, output_path, portal, statement):
    if output_path.suffix.lower() != ".zip":
        raise ValueError("出力先の拡張子には.zipを指定してください")
    if (portal == "mints") != (statement is not None):
        raise ValueError("mintsでは--statementに確認済みの証拠説明書PDFを指定してください。TreeeSではフォーム転記用データを出力します")
    case_path = case_path.resolve(strict=True)
    with case_path.open(encoding="utf-8") as source:
        case = json.load(source)
    exhibits = case["exhibits"]
    rows = list(evidence_rows(exhibits, case_path.parent))
    if not rows:
        raise ValueError("提出する証拠を1件以上指定してください")
    manifest = {"portal": portal, "case": case["case"], "exhibits": []}
    form = []
    names = set()
    with new_archive(output_path) as archive:
        for row, exhibit in zip(rows, exhibits):
            image_substitution = exhibit.get("treeesImageSubstitution", False)
            if type(image_substitution) is not bool:
                raise ValueError(f"treeesImageSubstitutionにはtrueまたはfalseを指定してください ({row['number']})")
            if image_substitution and (portal != "treees" or row["kind"] != "copy"):
                raise ValueError(f"treeesImageSubstitutionはTreeeS提出用の写しにのみ指定できます ({row['number']})")
            formats = RECORD_FORMATS if row["kind"] == "electronic" else {".pdf"}
            check_upload_path(row["path"], row["filename"], formats)
            filing = copy_for_package(archive, row["path"], f"evidence/{row['filename']}", names)
            entry = {"number": row["number"], "evidence": filing}
            include_original = exhibit.get("includeOriginalOutside", False)
            if type(include_original) is not bool:
                raise ValueError("includeOriginalOutsideにはtrueまたはfalseを指定してください")
            if include_original:
                original = local_filing_path(case_path.parent, exhibit["original"])
                original_name = Path(exhibit["original"]).name
                check_upload_path(original, original_name, OUTSIDE_FORMATS[portal])
                entry["outsideRecord"] = copy_for_package(
                    archive, original, f"outside-record/{row['number']} {original_name}", names
                )
            manifest["exhibits"].append(entry)
            if portal == "treees":
                form.append({
                    "ファイル名": row["filename"],
                    "証拠番号": row["number"],
                    "証拠の表示": row["title"],
                    "作成年月日": row["created"].strftime("%Y/%m/%d") if row["created"] else "",
                    "立証趣旨": row["purpose"],
                    "原本／写し": TREEES_IMAGE_SUBSTITUTION if image_substitution else EVIDENCE_SUFFIX[row["kind"]],
                    "作成者": row["creator"],
                    "補足事項": row["notes"],
                })
        if statement is not None:
            source = local_filing_path(case_path.parent, statement)
            check_upload_path(source, statement, {".pdf"})
            manifest["statement"] = copy_for_package(archive, source, "statement/証拠説明書.pdf", names)
        if form:
            archive.writestr("treees-form.txt", "\n\n".join(
                "\n".join(f"{key}　{value}" for key, value in fields.items()) for fields in form
            ) + "\n")
        archive.writestr("manifest.json", json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")


def main():
    args = sys.argv[1:]
    try:
        if args[:1] == ["prepare"]:
            parser = argparse.ArgumentParser(description="証拠提出の準備用ZIPを作成します")
            parser.add_argument("case", type=Path)
            parser.add_argument("output", type=Path)
            parser.add_argument("--portal", choices=("mints", "treees"), required=True)
            parser.add_argument("--statement", help="案件フォルダーから見た証拠説明書PDFのパス")
            prepared = parser.parse_args(args[1:])
            write_package(prepared.case, prepared.output, prepared.portal, prepared.statement)
        else:
            parser = argparse.ArgumentParser(description=__doc__, epilog="提出準備は prepare --help を参照")
            parser.add_argument("case", type=Path)
            parser.add_argument("template", type=Path)
            parser.add_argument("output", type=Path)
            parsed = parser.parse_args(args)
            write_statement(parsed.case, parsed.template, parsed.output)
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"証拠書類を出力できませんでした ({error})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
