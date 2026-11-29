#!/usr/bin/env python3
"""End-to-end CLI regression tests for P0-P3 procurement formats using synthetic fixtures."""

from __future__ import annotations

import os
import struct
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path


def run_cli(binary: Path, input_path: Path, export_fmt: str, out_dir: Path, extra: list[str] | None = None) -> Path:
    cmd = [str(binary), str(input_path), "--export", export_fmt, "--out-dir", str(out_dir)]
    if extra:
        cmd.extend(extra)
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"CLI failed ({proc.returncode}): {' '.join(cmd)}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    lines = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
    if not lines:
        raise AssertionError(f"No output path printed by CLI: {' '.join(cmd)}")
    return Path(lines[-1])


def build_minimal_cfb(streams: list[tuple[str, bytes]]) -> bytes:
    """Build a minimal valid OLE2 CFB v3 file with regular 512-byte sectors (pads streams >= 4096 bytes)."""
    sec = 512
    # Pad each stream to >= 4096 bytes so no mini-stream is needed.
    padded = [(name, data.ljust(max(4096, ((len(data) + 511) // 512) * 512), b"\x00"), len(data)) for name, data in streams]

    # Sector layout:
    # 0: FAT sector
    # 1: Directory sector (supports up to 4 entries: Root + 3 streams)
    # 2..: Stream sectors
    assert len(padded) <= 3, "This minimal helper supports up to 3 streams per CFB"

    fat = [0xFFFFFFFF] * 128
    fat[0] = 0xFFFFFFFD  # FATSECT
    fat[1] = 0xFFFFFFFE  # ENDOFCHAIN (Directory)

    dir_entries = bytearray(sec)
    stream_blobs = bytearray()
    cur_sec = 2

    def write_dir_entry(slot: int, name: str, etype: int, start_sec: int, size: int, left: int = -1, right: int = -1, child: int = -1) -> None:
        off = slot * 128
        raw_name = (name + "\x00").encode("utf-16le")
        dir_entries[off : off + len(raw_name)] = raw_name
        struct.pack_into("<H", dir_entries, off + 64, len(raw_name))
        dir_entries[off + 66] = etype
        dir_entries[off + 67] = 1  # black
        struct.pack_into("<iii", dir_entries, off + 68, left, right, child)
        struct.pack_into("<II", dir_entries, off + 116, start_sec, size)

    # Root entry points to child 1
    write_dir_entry(0, "Root Entry", 5, 0xFFFFFFFE, 0, child=1)

    for idx, (name, blob, orig_len) in enumerate(padded, start=1):
        n_secs = len(blob) // sec
        start_sec = cur_sec
        for s in range(n_secs):
            fat[cur_sec + s] = cur_sec + s + 1 if s + 1 < n_secs else 0xFFFFFFFE
        cur_sec += n_secs
        stream_blobs.extend(blob)
        left = -1
        right = idx + 1 if idx < len(padded) else -1
        write_dir_entry(idx, name, 2, start_sec, orig_len, left=left, right=right)

    header = bytearray(sec)
    header[0:8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
    struct.pack_into("<HHHH", header, 24, 0x003E, 0x0003, 0xFFFE, 9)
    struct.pack_into("<H", header, 32, 6)
    struct.pack_into("<IIIIII", header, 44, 1, 1, 0, 0, 0xFFFFFFFE, 0)
    struct.pack_into("<II", header, 68, 0xFFFFFFFE, 0)
    difat = [0xFFFFFFFF] * 109
    difat[0] = 0
    struct.pack_into("<109I", header, 76, *difat)

    fat_bytes = struct.pack("<128I", *fat)
    return bytes(header) + fat_bytes + bytes(dir_entries) + bytes(stream_blobs)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"Usage: {sys.argv[0]} <path-to-ibisOffice>", file=sys.stderr)
        return 2
    binary = Path(sys.argv[1]).resolve()
    if not binary.exists():
        print(f"Binary not found: {binary}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="ibis-reg-") as tmp:
        td = Path(tmp)
        out = td / "out"
        out.mkdir()

        # 1. P1: EML unpack + md
        eml = td / "sample.eml"
        eml.write_text(
            "From: sender@example.jp\r\nTo: recv@example.jp\r\nSubject: Test Notice\r\n"
            "Content-Type: text/plain; charset=utf-8\r\n\r\nHello EML\r\n",
            encoding="utf-8",
        )
        md_eml = run_cli(binary, eml, "md", out)
        assert "Test Notice" in md_eml.read_text(encoding="utf-8")

        # 2. P2: CALS/EC XML -> md
        cals = td / "INDEX_D.XML"
        cals.write_text(
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            "<report><基礎情報><工事名>テスト橋梁補修工事</工事名></基礎情報></report>\n",
            encoding="utf-8",
        )
        md_cals = run_cli(binary, cals, "md", out)
        assert "テスト橋梁補修工事" in md_cals.read_text(encoding="utf-8")

        # 3. P2: DXF -> svg + md
        dxf = td / "plan.dxf"
        dxf.write_text(
            "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n11\n100.0\n21\n50.0\n0\nENDSEC\n0\nEOF\n",
            encoding="utf-8",
        )
        svg_dxf = run_cli(binary, dxf, "svg", out)
        assert "<line" in svg_dxf.read_text(encoding="utf-8")
        md_dxf = run_cli(binary, dxf, "md", out)
        assert "DXF" in md_dxf.read_text(encoding="utf-8")

        # 4. P3: GeoJSON -> svg + md
        geojson = td / "map.geojson"
        geojson.write_text(
            '{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"庁舎"},"geometry":{"type":"Point","coordinates":[139.75,35.68]}}]}',
            encoding="utf-8",
        )
        svg_gj = run_cli(binary, geojson, "svg", out)
        assert "<circle" in svg_gj.read_text(encoding="utf-8")
        md_gj = run_cli(binary, geojson, "md", out)
        assert "庁舎" in md_gj.read_text(encoding="utf-8")

        # 5. P3: GTFS-JP ZIP -> md
        gtfs_zip = td / "gtfs_jp.zip"
        with zipfile.ZipFile(gtfs_zip, "w") as zf:
            zf.writestr("agency.txt", "agency_id,agency_name,agency_url,agency_timezone\nA1,市営バス,https://example.jp,Asia/Tokyo\n")
            zf.writestr("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nS1,市役所前,35.68,139.75\n")
            zf.writestr("routes.txt", "route_id,agency_id,route_short_name,route_long_name,route_type\nR1,A1,系統1,駅前〜市役所,3\n")
            zf.writestr("trips.txt", "route_id,service_id,trip_id\nR1,WD,T1\n")
            zf.writestr("stop_times.txt", "trip_id,arrival_time,departure_time,stop_id,stop_sequence\nT1,08:00:00,08:00:00,S1,1\n")
            zf.writestr("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nWD,1,1,1,1,1,0,0,20260101,20261231\n")
            zf.writestr("routes_jp.txt", "route_id,route_update_date,origin_stop,via_stop,destination_stop\nR1,20260101,駅前,中央,市役所\n")
        md_gtfs = run_cli(binary, gtfs_zip, "md", out)
        gtfs_text = md_gtfs.read_text(encoding="utf-8")
        assert "GTFS-JP" in gtfs_text and "市営バス" in gtfs_text

        # 6. P3: Synthetic Hanako (.jhd) -> md + svg
        text_rec = bytearray(40)
        text_rec[0:4] = b"\x01\x00\x16\x60"
        struct.pack_into(">4i", text_rec, 8, 100, 200, 500, 400)
        text_rec.extend(b"\x00\x00\x00\x0d" + "回帰テスト花子".encode("utf-16be") + b"\x00\x0d\x00\x01")
        struct.pack_into(">I", text_rec, 4, len(text_rec))

        vec_rec = bytearray(32)
        vec_rec[0:4] = b"\x01\x00\x01\x60"
        struct.pack_into(">H", vec_rec, 4, 32)
        struct.pack_into(">4i", vec_rec, 16, 100, 200, 500, 400)

        jhd = td / "synthetic.jhd"
        jhd.write_bytes(build_minimal_cfb([("FDMText", bytes(text_rec)), ("FDMVector", bytes(vec_rec))]))
        md_jhd = run_cli(binary, jhd, "md", out)
        assert "回帰テスト花子" in md_jhd.read_text(encoding="utf-8")
        svg_jhd = run_cli(binary, jhd, "svg", out)
        svg_jhd_txt = svg_jhd.read_text(encoding="utf-8")
        assert "<line" in svg_jhd_txt and "回帰テスト花子" in svg_jhd_txt

        # 7. P3: Synthetic Sanshiro (.jsd) -> md
        sheet_rec = bytearray(10)
        struct.pack_into("<H", sheet_rec, 0, 0x000A)
        sheet_rec.extend("予算表".encode("utf-16le") + b"\x00\x00")
        struct.pack_into("<H", sheet_rec, 2, len(sheet_rec))
        book = b"\xff\xff" + bytes(sheet_rec)

        sub = bytearray(6)
        struct.pack_into("<H", sub, 0, 0x0001)
        struct.pack_into("<H", sub, 4, 0x0027)
        sub.extend("令和8年度予算".encode("utf-16le") + b"\x00\x00")
        struct.pack_into("<H", sub, 2, len(sub))

        ws = bytearray(12)
        struct.pack_into("<H", ws, 0, 0x1000)
        struct.pack_into("<IHH", ws, 4, 5, 0, 1)  # row 0 -> 1, col 1 -> B => B1
        ws.extend(sub)
        struct.pack_into("<H", ws, 2, len(ws))

        jsd = td / "synthetic.jsd"
        jsd.write_bytes(build_minimal_cfb([("Book", book), ("WorkSheet1", bytes(ws))]))
        md_jsd = run_cli(binary, jsd, "md", out)
        jsd_text = md_jsd.read_text(encoding="utf-8")
        assert "予算表" in jsd_text and "令和8年度予算" in jsd_text and "`B1`" in jsd_text

        # 8. e-Tax XML (.xtx) -> md
        etax = td / "tax.xtx"
        etax.write_text(
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/hojin">'
            "<IT><NOZEISHA_NM>テスト株式会社</NOZEISHA_NM></IT>"
            "<HOZ600 VR=\"9.0\"><HOJIN_ZEI>100000</HOJIN_ZEI></HOZ600></DATA>\n",
            encoding="utf-8",
        )
        md_etax = run_cli(binary, etax, "md", out).read_text(encoding="utf-8")
        assert "納税者氏名・名称" in md_etax and "法人税額" in md_etax

        # 9. CityGML / PLATEAU (.gml) -> svg + md
        gml = td / "plateau.gml"
        gml.write_text(
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<core:CityModel xmlns:core="http://www.opengis.net/citygml/2.0" xmlns:bldg="http://www.opengis.net/citygml/building/2.0" xmlns:gml="http://www.opengis.net/gml">'
            "<core:cityObjectMember><bldg:Building gml:id=\"b1\"><gml:name>庁舎</gml:name><bldg:measuredHeight>42.0</bldg:measuredHeight>"
            "<bldg:lod0FootPrint><gml:Polygon><gml:exterior><gml:LinearRing><gml:posList>"
            "35.681 139.751 0 35.681 139.752 0 35.682 139.752 0 35.681 139.751 0"
            "</gml:posList></gml:LinearRing></gml:exterior></gml:Polygon></bldg:lod0FootPrint></bldg:Building></core:cityObjectMember></core:CityModel>\n",
            encoding="utf-8",
        )
        svg_gml = run_cli(binary, gml, "svg", out).read_text(encoding="utf-8")
        assert "<polygon" in svg_gml and "擬似 3D" in svg_gml
        assert "庁舎" in run_cli(binary, gml, "md", out).read_text(encoding="utf-8")

        # 10. BIM/CIM IFC (.ifc) -> svg + md
        ifc = td / "model.ifc"
        ifc.write_text(
            "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n"
            "#1=IFCPROJECT('01',$,'庁舎BIM',$,$,$,$,$,$);\n"
            "#2=IFCBUILDINGSTOREY('02',$,'1F',$,$,$,$,$,$,0.0);\n"
            "#3=IFCCARTESIANPOINT((0.0,0.0,0.0));\n#4=IFCAXIS2PLACEMENT3D(#3,$,$);\n#5=IFCLOCALPLACEMENT($,#4);\n"
            "#6=IFCRECTANGLEPROFILEDEF(.AREA.,$,$,8.0,0.3);\n#7=IFCEXTRUDEDAREASOLID(#6,$,$,3.0);\n"
            "#8=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#7));\n#9=IFCPRODUCTDEFINITIONSHAPE($,$,(#8));\n"
            "#10=IFCWALL('03',$,'Wall-A',$,$,#5,#9,$);\n#11=IFCRELCONTAINEDINSPATIALSTRUCTURE('04',$,$,$,(#10),#2);\n"
            "ENDSEC;\nEND-ISO-10303-21;\n",
            encoding="utf-8",
        )
        svg_ifc = run_cli(binary, ifc, "svg", out).read_text(encoding="utf-8")
        assert "階別平面図: 1F" in svg_ifc and "アイソメトリック" in svg_ifc
        assert "庁舎BIM" in run_cli(binary, ifc, "md", out).read_text(encoding="utf-8")

        # 11. Adobe InDesign IDML (.idml) -> svg + md + pptx
        idml = td / "koho.idml"
        with zipfile.ZipFile(idml, "w") as zf:
            zf.writestr("mimetype", "application/vnd.adobe.indesign-idml-package")
            zf.writestr(
                "designmap.xml",
                '<?xml version="1.0" encoding="UTF-8"?><Document xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" DOMVersion="19.0" Name="koho.indd" StoryList="u1"><idPkg:Spread src="Spreads/Spread_u2.xml"/><idPkg:Story src="Stories/Story_u1.xml"/></Document>',
            )
            zf.writestr(
                "Spreads/Spread_u2.xml",
                '<?xml version="1.0" encoding="UTF-8"?><idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Spread Self="u2"><Page Self="p1" GeometricBounds="0 0 842 595" ItemTransform="1 0 0 1 0 0"/><TextFrame Self="tf1" ParentStory="u1" GeometricBounds="40 40 160 400" ItemTransform="1 0 0 1 0 0"/></Spread></idPkg:Spread>',
            )
            zf.writestr(
                "Stories/Story_u1.xml",
                '<?xml version="1.0" encoding="UTF-8"?><idPkg:Story xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Story Self="u1"><ParagraphStyleRange><CharacterStyleRange><Content>広報テスト</Content></CharacterStyleRange></ParagraphStyleRange></Story></idPkg:Story>',
            )
        assert "広報テスト" in run_cli(binary, idml, "svg", out).read_text(encoding="utf-8")
        assert "広報テスト" in run_cli(binary, idml, "md", out).read_text(encoding="utf-8")
        pptx_idml = out / "koho.pptx"
        subprocess.run([str(binary), str(idml), "--export", "pptx", "--out-dir", str(out)], check=True, capture_output=True)
        assert pptx_idml.exists() and pptx_idml.read_bytes()[:4] == b"PK\x03\x04"

        # 12. Microsoft Project MSPDI XML -> svg + md + xlsx
        proj = td / "schedule.xml"
        proj.write_text(
            '<?xml version="1.0" encoding="UTF-8"?><Project xmlns="http://schemas.microsoft.com/project">'
            "<Title>改修工程</Title><Tasks><Task><UID>1</UID><ID>1</ID><Name>基本設計</Name>"
            "<Start>2026-04-01T08:00:00</Start><Finish>2026-04-20T17:00:00</Finish><PercentComplete>75</PercentComplete></Task></Tasks></Project>",
            encoding="utf-8",
        )
        assert "[Gantt] 改修工程" in run_cli(binary, proj, "svg", out).read_text(encoding="utf-8")
        assert "改修工程" in run_cli(binary, proj, "md", out).read_text(encoding="utf-8")
        xlsx_proj = out / "schedule.xlsx"
        subprocess.run([str(binary), str(proj), "--export", "xlsx", "--out-dir", str(out)], check=True, capture_output=True)
        assert xlsx_proj.exists() and xlsx_proj.read_bytes()[:4] == b"PK\x03\x04"

        # 13. Microsoft InfoPath Form XML -> svg + md
        ip = td / "form.xml"
        ip.write_text(
            '<?xml version="1.0" encoding="UTF-8"?><?mso-infoPathSolution solutionVersion="1.0" name="申請書"?><myFields><applicant>職員A</applicant></myFields>',
            encoding="utf-8",
        )
        assert "[InfoPath Form]" in run_cli(binary, ip, "svg", out).read_text(encoding="utf-8")
        assert "職員A" in run_cli(binary, ip, "md", out).read_text(encoding="utf-8")

        # 14. Legacy Visio (.vsd CFB) -> svg + md
        vsd = td / "net.vsd"
        vsd_stream = b"Visio (TM) Drawing\r\n\x00\x00\x00\x00\x00\x00\x0b\x00" + "ルータA\x00L2SW\x00".encode("utf-16le")
        vsd.write_bytes(build_minimal_cfb([("VisioDocument", vsd_stream)]))
        assert "[Visio VSD]" in run_cli(binary, vsd, "svg", out).read_text(encoding="utf-8")
        assert "ルータA" in run_cli(binary, vsd, "md", out).read_text(encoding="utf-8")

        # 15. Microsoft OneNote (.one) -> svg + md
        one = td / "notes.one"
        one_guid = bytes([0xE4, 0x52, 0x5C, 0x7B, 0x8C, 0xD8, 0xA7, 0x4D, 0xAE, 0xB1, 0x53, 0x78, 0xD0, 0x29, 0x96, 0xD3])
        one.write_bytes(one_guid + b"\x00" * (1024 - 16) + "議事録テスト\r議題1\r".encode("utf-16le"))
        assert "[OneNote]" in run_cli(binary, one, "svg", out).read_text(encoding="utf-8")
        assert "議事録テスト" in run_cli(binary, one, "md", out).read_text(encoding="utf-8")

        # 16. Shapefile + sibling DBF & KML -> svg + md
        shp = bytearray(128)
        struct.pack_into(">I", shp, 0, 9994)
        struct.pack_into("<I", shp, 28, 1000)
        struct.pack_into("<I", shp, 32, 1)
        struct.pack_into(">II", shp, 100, 1, 10)
        struct.pack_into("<I", shp, 108, 1)
        struct.pack_into("<dd", shp, 112, 139.75, 35.68)
        (td / "pts.shp").write_bytes(bytes(shp))
        dbf = bytearray(76)
        dbf[0] = 0x03
        struct.pack_into("<IHH", dbf, 4, 1, 65, 11)
        dbf[32:36] = b"NAME"
        dbf[43] = ord("C")
        dbf[48] = 10
        dbf[64] = 0x0D
        dbf[65:76] = b" Tokyo     "
        (td / "pts.dbf").write_bytes(bytes(dbf))
        assert "Tokyo" in run_cli(binary, td / "pts.shp", "svg", out).read_text(encoding="utf-8")
        assert "Tokyo" in run_cli(binary, td / "pts.shp", "md", out).read_text(encoding="utf-8")

        # 17. Apple iWork (.pages) -> md
        pages = td / "report.pages"
        with zipfile.ZipFile(pages, "w") as zf:
            zf.writestr("Index/Document.iwa", b"\x00\x04\x00\x00Hello Pages")
            zf.writestr("buildVersionHistory.plist", "<plist><string>14.0</string></plist>")
        assert "Pages" in run_cli(binary, pages, "md", out).read_text(encoding="utf-8")

        # 18. 3D Mesh (.obj) -> svg + md
        obj = td / "cube.obj"
        obj.write_text("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", encoding="utf-8")
        assert "<svg" in run_cli(binary, obj, "svg", out).read_text(encoding="utf-8")
        assert "OBJ" in run_cli(binary, obj, "md", out).read_text(encoding="utf-8")

        # 19. 3D Mesh (binary .stl) -> svg + md
        stl = td / "tri.stl"
        stl_hdr = b"Binary STL test" + b"\x00" * (80 - len(b"Binary STL test"))
        stl_tri = struct.pack("<12fH", 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0)
        stl.write_bytes(stl_hdr + struct.pack("<I", 1) + stl_tri)
        assert "<svg" in run_cli(binary, stl, "svg", out).read_text(encoding="utf-8")
        assert "STL" in run_cli(binary, stl, "md", out).read_text(encoding="utf-8")

        # 20. iCalendar (.ics) -> svg + md
        ics = td / "meeting.ics"
        ics.write_text("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:定例会議\r\nDTSTART:20260501T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n", encoding="utf-8")
        assert "<svg" in run_cli(binary, ics, "svg", out).read_text(encoding="utf-8")
        assert "定例会議" in run_cli(binary, ics, "md", out).read_text(encoding="utf-8")

        # 21. vCard (.vcf) -> svg + md
        vcf = td / "contact.vcf"
        vcf.write_text("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:山田太郎\r\nEMAIL:yamada@example.jp\r\nEND:VCARD\r\n", encoding="utf-8")
        assert "<svg" in run_cli(binary, vcf, "svg", out).read_text(encoding="utf-8")
        assert "山田太郎" in run_cli(binary, vcf, "md", out).read_text(encoding="utf-8")

        # 22. PKCS#7 Signature (.p7s) -> svg + md
        p7s = td / "sig.p7s"
        p7s.write_bytes(b"\x30\x80\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02SignerCN=TokyoTest")
        assert "<svg" in run_cli(binary, p7s, "svg", out).read_text(encoding="utf-8")
        assert "PKCS#7" in run_cli(binary, p7s, "md", out).read_text(encoding="utf-8")

    print("All procurement & extended format CLI regression checks passed (22/22).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
