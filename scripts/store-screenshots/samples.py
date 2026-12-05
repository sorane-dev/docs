# SPDX-License-Identifier: AGPL-3.0-only
"""Small, fictional documents designed to fit a phone viewport."""

from docx import Document
from docx.shared import Cm, Pt, RGBColor
from pptx import Presentation
from pptx.dml.color import RGBColor as SlideColor
from pptx.util import Inches, Pt as SlidePt
from xlsxwriter import Workbook

SAMPLES = {
    "01-document": ("Library Notes.docx", "FIELD NOTES"),
    "02-spreadsheet": ("Library Costs.xlsx", "PROJECT BUDGET"),
    "03-presentation": ("Library Plan.pptx", "DESIGN REVIEW"),
}

NAVY = "17305A"
BLUE = "2159A0"
ICE = "EAF2FF"


def document(path):
    doc = Document()
    section = doc.sections[0]
    section.page_width, section.page_height = Cm(14.8), Cm(21)
    section.left_margin = section.right_margin = Cm(1.3)
    section.top_margin = Cm(1.6)
    style = doc.styles["Normal"]
    style.font.size = Pt(13)
    style.font.color.rgb = RGBColor.from_string(NAVY)
    title = doc.add_heading("FIELD NOTES", 0)
    title.runs[0].font.color.rgb = RGBColor.from_string(BLUE)
    doc.add_heading("小さな図書室をつくる", 1)
    doc.add_paragraph("地域の公園に、散歩の途中で本を交換できる棚を設ける計画です。")
    doc.add_heading("次に試すこと", 2)
    for item in ("棚を置く場所を確認する", "雨の日の使い方を考える", "持ち寄る本の案内を書く"):
        doc.add_paragraph(item, style="List Bullet")
    doc.save(path)


def spreadsheet(path):
    with Workbook(path) as book:
        sheet = book.add_worksheet("予算")
        title = book.add_format({"bold": True, "font_size": 20, "font_color": NAVY})
        heading = book.add_format({"bold": True, "bg_color": BLUE, "font_color": "white"})
        number = book.add_format({"num_format": "#,##0", "font_color": NAVY})
        total = book.add_format({"bold": True, "bg_color": ICE, "num_format": "#,##0"})
        sheet.set_column("A:A", 13)
        sheet.set_column("B:B", 12)
        sheet.set_row(0, 34)
        sheet.merge_range("A1:C1", "PROJECT BUDGET", title)
        sheet.write_row("A3", ["項目", "金額（円）"], heading)
        for row, (label, value) in enumerate((("木材", 4200), ("留め具", 980), ("塗料", 1600), ("案内板", 1200)), 3):
            sheet.write(row, 0, label)
            sheet.write(row, 1, value, number)
        sheet.write("A8", "合計", total)
        sheet.write_formula("B8", "=SUM(B4:B7)", total, 7980)


def presentation(path):
    deck = Presentation()
    deck.slide_width, deck.slide_height = Inches(10), Inches(6.25)
    for label, title, detail in [
        ("DESIGN REVIEW", "小さな図書室", "公園に本を交換できる棚をつくる"),
        ("NEXT STEPS", "試作から始める", "棚を置く場所と、雨の日の使い方を確認する"),
    ]:
        slide = deck.slides.add_slide(deck.slide_layouts[6])
        slide.background.fill.solid()
        slide.background.fill.fore_color.rgb = SlideColor.from_string(ICE)
        for y, value, size, color in [(1.1, label, 32, BLUE), (2.0, title, 52, NAVY), (3.4, detail, 25, NAVY)]:
            box = slide.shapes.add_textbox(Inches(0.65), Inches(y), Inches(8.7), Inches(1))
            paragraph = box.text_frame.paragraphs[0]
            paragraph.text = value
            paragraph.font.name = "Arial"
            paragraph.font.size = SlidePt(size)
            paragraph.font.bold = y < 3
            paragraph.font.color.rgb = SlideColor.from_string(color)
    deck.save(path)


def generate(directory):
    directory.mkdir(parents=True, exist_ok=True)
    for (filename, _), writer in zip(SAMPLES.values(), (document, spreadsheet, presentation), strict=True):
        writer(directory / filename)
