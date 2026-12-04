#!/usr/bin/env python3
"""Write a plain-text notice into an official Japan Post e-certified mail DOCX template."""

import argparse
import hashlib
from io import BytesIO
import os
from pathlib import Path
import re
import sys
import tempfile
from xml.sax.saxutils import escape
from zipfile import BadZipFile, ZipFile

TEMPLATES = {
    "15b068b5805aeed0b898a2779743a7694978cffd34b85da2e48f6e45bd4bb0bf",  # template01.docx
    "7e1c9d9f5cddd85bbddd590dbbde87ec0221913ab73ac51fbc140b7c7cbc3438",  # template02.docx
}
DOCUMENT_XML = "word/document.xml"
TEMPLATE_LIMIT = 256 * 1024
BODY_LIMIT = 128 * 1024

# Both published templates have one empty paragraph followed by their section settings.
# Keep its properties and bookmark, and leave the surrounding package XML untouched.
EMPTY_PARAGRAPH = re.compile(
    r"<w:body>(<w:p\s[^>]+>)(<w:pPr>.*?</w:pPr>)"
    r"(<w:bookmarkStart[^>]*/><w:bookmarkEnd[^>]*/>)</w:p>(?=<w:sectPr\b)"
)


def notice_lines(text):
    lines = text.replace("\r\n", "\n").replace("\r", "\n").removesuffix("\n").split("\n")
    if not any(line.strip() for line in lines):
        raise ValueError("本文が空です")
    for number, line in enumerate(lines, 1):
        if any(ord(char) < 32 or 127 <= ord(char) < 160 for char in line):
            raise ValueError(f"第{number}行にタブまたは制御文字があります")
        try:
            line.encode("iso2022_jp")
        except UnicodeEncodeError:
            raise ValueError(f"第{number}行にJISで表せない文字があります") from None
    return lines


def fill_document_xml(xml, lines):
    match = EMPTY_PARAGRAPH.search(xml)
    if not match:
        raise ValueError("公式雛形の空の本文段落が見つかりません")
    start, properties, bookmarks = match.groups()

    def text_run(line):
        return f'<w:r><w:t xml:space="preserve">{escape(line)}</w:t></w:r>' if line else ""

    first, *remaining = lines
    paragraphs = [f"{start}{properties}{bookmarks}{text_run(first)}</w:p>"]
    paragraphs.extend(f"<w:p>{properties}{text_run(line)}</w:p>" for line in remaining)
    return xml[:match.start()] + "<w:body>" + "".join(paragraphs) + xml[match.end():]


def compose(template, body, output):
    if output.suffix.lower() != ".docx":
        raise ValueError("出力先には拡張子.docxを指定してください")
    with template.open("rb") as stream:
        source_bytes = stream.read(TEMPLATE_LIMIT + 1)
    if hashlib.sha256(source_bytes).hexdigest() not in TEMPLATES:
        raise ValueError("対応する日本郵便の指定雛形 template01.docx または template02.docx を指定してください")
    with body.open("rb") as stream:
        raw = stream.read(BODY_LIMIT + 1)
    if len(raw) > BODY_LIMIT:
        raise ValueError("本文ファイルが大きすぎます")
    lines = notice_lines(raw.decode("utf-8-sig"))

    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as staged:
        scratch = Path(staged.name)
    try:
        with ZipFile(BytesIO(source_bytes)) as source, ZipFile(scratch, "w") as result:
            result.comment = source.comment
            for entry in source.infolist():
                data = source.read(entry)
                if entry.filename == DOCUMENT_XML:
                    data = fill_document_xml(data.decode("utf-8"), lines).encode("utf-8")
                result.writestr(entry, data)
        os.link(scratch, output)
    finally:
        scratch.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("template", type=Path, help="日本郵便の指定DOCX雛形")
    parser.add_argument("body", type=Path, help="UTF-8の本文テキスト")
    parser.add_argument("output", type=Path, help="新しいDOCXの保存先")
    args = parser.parse_args()
    try:
        compose(args.template, args.body, args.output)
    except FileExistsError:
        print("既存のファイルには書き込めません。新しい出力先を指定してください", file=sys.stderr)
        return 1
    except UnicodeDecodeError:
        print("本文テキストはUTF-8で保存してください", file=sys.stderr)
        return 1
    except (OSError, ValueError, BadZipFile) as error:
        print(f"e内容証明のDOCXを作成できませんでした ({error})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
