#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Generate synthetic building confirmation DOCX/XLSX/JSON fixtures."""

import hashlib
import json
from pathlib import Path
import zipfile
from xml.sax.saxutils import escape

from pilot import to_docx_record

ROOT = Path(__file__).resolve().parents[2]
FIXTURE_DIR = ROOT / "test" / "fixtures" / "building-confirmation"


def build_sample_building() -> dict:
    return {
        "schemaVersion": 1,
        "application": {
            "kind": "new",
            "targetAuthority": "架空市建築主事",
            "submissionDate": "2026-05-15",
        },
        "applicant": {
            "name": "架空 太郎",
            "address": "架空県架空市青葉町1丁目2番3号",
        },
        "designer": {
            "licenseClass": "一級",
            "licenseNumber": "999999",
            "name": "設計 花子",
            "officeName": "架空建築設計事務所（一級建築士事務所）",
        },
        "site": {
            "address": "架空県架空市みずき台4丁目5番6",
            "useDistrict": "第一種低層住居専用地域",
            "fireZone": "指定なし",
            "siteAreaM2": 165.40,
        },
        "building": {
            "name": "架空邸新築工事",
            "primaryUseCode": "08010",
            "primaryUseLabel": "一戸建ての住宅",
            "workType": "新築",
            "structure": "木造",
            "storiesAbove": 2,
            "storiesBelow": 0,
            "buildingAreaM2": 64.50,
            "totalFloorAreaM2": 118.25,
            "maxHeightM": 8.45,
            "startDate": "2026-07-01",
            "completionDate": "2026-12-20",
            "estimatedCostThousandYen": 28500,
        },
        "energy": {
            "compliancePath": "仕様基準",
            "climateZone": 6,
            "uaValue": 0.56,
            "etaACValue": 2.4,
        },
    }


def _sdt_paragraph(label: str, tag: str, placeholder: str = " ") -> str:
    return (
        "<w:p>"
        f"<w:r><w:t xml:space=\"preserve\">{escape(label)}: </w:t></w:r>"
        "<w:sdt>"
        "<w:sdtPr>"
        f"<w:tag w:val=\"{escape(tag)}\"/>"
        "<w:text/>"
        "</w:sdtPr>"
        "<w:sdtContent>"
        f"<w:r><w:t>{escape(placeholder)}</w:t></w:r>"
        "</w:sdtContent>"
        "</w:sdt>"
        "</w:p>"
    )


def write_confirm_docx(out_path: Path, field_ids: list[str]) -> None:
    paragraphs = [
        "<w:p><w:r><w:t>確認申請書・建築計画概要書（合成テンプレート）</w:t></w:r></w:p>",
    ]
    for fid in field_ids:
        paragraphs.append(_sdt_paragraph(fid, f"ibis.form.{fid}"))

    document_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        "<w:body>"
        + "".join(paragraphs)
        + "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/></w:sectPr>"
        "</w:body></w:document>"
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        "</Types>"
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
        'Target="word/document.xml"/>'
        "</Relationships>"
    )
    with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", rels)
        zf.writestr("word/document.xml", document_xml)


def write_xlsx_template(
    out_path: Path,
    sheet_name: str,
    title: str,
    labels: list[tuple[str, str]],
    merge_cells: list[str],
    validations: list[tuple[str, str]],
) -> None:
    rows: dict[int, list[tuple[str, str]]] = {1: [("B1", title)]}
    for ref, text in labels:
        row_num = int("".join(ch for ch in ref if ch.isdigit()))
        rows.setdefault(row_num, []).append((ref, text))

    row_xml = []
    for r in sorted(rows):
        cells_xml = "".join(
            f'<c r="{ref}" t="inlineStr"><is><t>{escape(text)}</t></is></c>'
            for ref, text in rows[r]
        )
        row_xml.append(f'<row r="{r}">{cells_xml}</row>')

    merge_xml = ""
    if merge_cells:
        merge_xml = (
            f'<mergeCells count="{len(merge_cells)}">'
            + "".join(f'<mergeCell ref="{m}"/>' for m in merge_cells)
            + "</mergeCells>"
        )

    dv_xml = ""
    if validations:
        dv_items = "".join(
            f'<dataValidation type="list" allowBlank="1" sqref="{sqref}">'
            f'<formula1>"{escape(formula)}"</formula1></dataValidation>'
            for sqref, formula in validations
        )
        dv_xml = f'<dataValidations count="{len(validations)}">{dv_items}</dataValidations>'

    worksheet_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        "<sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>"
        f"<sheetData>{''.join(row_xml)}</sheetData>"
        f"{merge_xml}"
        f"{dv_xml}"
        '<pageSetup paperSize="9" orientation="portrait"/>'
        "</worksheet>"
    )
    workbook_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        "<sheets>"
        f'<sheet name="{escape(sheet_name)}" sheetId="1" r:id="rId1"/>'
        "</sheets>"
        "</workbook>"
    )
    wb_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" '
        'Target="worksheets/sheet1.xml"/>'
        "</Relationships>"
    )
    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
        'Target="xl/workbook.xml"/>'
        "</Relationships>"
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        "</Types>"
    )
    with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("xl/workbook.xml", workbook_xml)
        zf.writestr("xl/_rels/workbook.xml.rels", wb_rels)
        zf.writestr("xl/worksheets/sheet1.xml", worksheet_xml)


def main() -> None:
    FIXTURE_DIR.mkdir(parents=True, exist_ok=True)
    building = build_sample_building()
    (FIXTURE_DIR / "sample-building.json").write_text(
        json.dumps(building, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )

    rec = to_docx_record(building)
    (FIXTURE_DIR / "confirm-application-record.json").write_text(
        json.dumps(rec, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )

    docx_path = FIXTURE_DIR / "confirm-application-template.docx"
    field_ids = list(rec["data"].keys())
    write_confirm_docx(docx_path, field_ids)
    sha256 = hashlib.sha256(docx_path.read_bytes()).hexdigest()

    form_def = {
        "form": {"id": "building-confirmation-application", "version": 1},
        "fields": {fid: "text" for fid in field_ids},
        "templateSha256": sha256,
    }
    (FIXTURE_DIR / "confirm-application-form.json").write_text(
        json.dumps(form_def, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )

    write_xlsx_template(
        FIXTURE_DIR / "work-notification-template.xlsx",
        sheet_name="建築工事届",
        title="建築工事届（第四十号様式・模擬）",
        labels=[
            ("B4", "建築主氏名"),
            ("B5", "建築主住所"),
            ("B7", "建築場所"),
            ("B9", "主要用途コード"),
            ("F9", "主要用途"),
            ("B11", "工事種別"),
            ("F11", "構造"),
            ("B13", "地上階数"),
            ("F13", "地下階数"),
            ("B15", "延べ面積(m2)"),
            ("B17", "着工予定"),
            ("F17", "完了予定"),
            ("B19", "工事費予定額(千円)"),
        ],
        merge_cells=["B1:H1", "D4:H4", "D5:H5", "D7:H7"],
        validations=[
            ("D11", "新築,増築,改築,移転"),
            ("G11", "木造,鉄骨造,鉄筋コンクリート造,鉄骨鉄筋コンクリート造"),
        ],
    )

    write_xlsx_template(
        FIXTURE_DIR / "energy-spec-template.xlsx",
        sheet_name="仕様表",
        title="省エネ仕様基準 仕様表（模擬）",
        labels=[
            ("B4", "建物名称"),
            ("B5", "建築場所"),
            ("B7", "地域区分"),
            ("E7", "適合確認区分"),
            ("B9", "UA値"),
            ("E9", "ηAC値"),
            ("B11", "設計者氏名"),
            ("E11", "建築士登録番号"),
        ],
        merge_cells=["B1:G1", "C4:G4", "C5:G5"],
        validations=[("F7", "仕様基準,標準計算,省エネ適判")],
    )


if __name__ == "__main__":
    main()
