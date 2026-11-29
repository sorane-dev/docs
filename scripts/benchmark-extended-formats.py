#!/usr/bin/env python3
"""Benchmark latency and output size across extended procurement/CAD/DTP/3D/PIM formats."""

import argparse
import pathlib
import subprocess
import sys
import tempfile
import time
import zipfile


def bench_case(binary: pathlib.Path, src: pathlib.Path, fmt: str, out_dir: pathlib.Path) -> tuple[float, int]:
    t0 = time.perf_counter()
    res = subprocess.run(
        [str(binary), str(src), "--export", fmt, "--out-dir", str(out_dir)],
        capture_output=True,
        text=True,
        check=False,
    )
    dt_ms = (time.perf_counter() - t0) * 1000.0
    if res.returncode != 0:
        raise RuntimeError(f"{src.name} --export {fmt} failed: {res.stderr.strip()}")
    out_file = out_dir / f"{src.stem}.{fmt}"
    size = out_file.stat().st_size if out_file.exists() else 0
    return dt_ms, size


def generate_synthetic_bench_files(td: pathlib.Path) -> list[tuple[pathlib.Path, str]]:
    cases: list[tuple[pathlib.Path, str]] = []

    # 1. 2,000-triangle 3D OBJ mesh
    obj = td / "mesh_2k.obj"
    lines = ["o BenchMesh\n"]
    for i in range(2000):
        x = float(i % 50)
        y = float(i // 50)
        lines.append(f"v {x} {y} 0\nv {x+1} {y} 0\nv {x} {y+1} 1\n")
        base = i * 3 + 1
        lines.append(f"f {base} {base+1} {base+2}\n")
    obj.write_text("".join(lines), encoding="utf-8")
    cases.append((obj, "svg"))
    cases.append((obj, "md"))

    # 2. Multi-storey IFC
    ifc = td / "building.ifc"
    ifc_lines = [
        "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n",
        "#1=IFCPROJECT('0',$,'Bench Tower',$,$,$,$,$,$);\n",
        "#2=IFCBUILDINGSTOREY('1',$,'1F',$,$,$,$,$,.ELEMENT.,0.0);\n",
        "#3=IFCBUILDINGSTOREY('2',$,'2F',$,$,$,$,$,.ELEMENT.,3500.0);\n",
    ]
    for i in range(50):
        ifc_lines.append(f"#{10+i}=IFCWALL('w{i}',$,'Wall-{i}',$,$,$,$,$);\n")
    ifc_lines.append("ENDSEC;\nEND-ISO-10303-21;\n")
    ifc.write_text("".join(ifc_lines), encoding="utf-8")
    cases.append((ifc, "svg"))
    cases.append((ifc, "md"))

    # 3. 20-task MS Project XML -> svg + xlsx
    proj = td / "schedule_20.xml"
    tasks = "".join(
        f"<Task><UID>{i+1}</UID><ID>{i+1}</ID><Name>Task {i+1}</Name>"
        f"<Start>2026-05-{(i%20)+1:02d}T09:00:00</Start>"
        f"<Finish>2026-05-{(i%20)+5:02d}T18:00:00</Finish>"
        f"<PercentComplete>{(i*10)%101}</PercentComplete></Task>"
        for i in range(20)
    )
    proj.write_text(
        f'<?xml version="1.0" encoding="UTF-8"?><Project xmlns="http://schemas.microsoft.com/project"><Title>Bench Plan</Title><Tasks>{tasks}</Tasks></Project>',
        encoding="utf-8",
    )
    cases.append((proj, "svg"))
    cases.append((proj, "xlsx"))

    # 4. Multi-spread IDML -> pptx
    idml = td / "catalog.idml"
    with zipfile.ZipFile(idml, "w") as zf:
        zf.writestr("mimetype", "application/vnd.adobe.indesign-idml-package")
        zf.writestr(
            "designmap.xml",
            '<?xml version="1.0" encoding="UTF-8"?><Document xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" Name="Bench"><idPkg:Spread src="Spreads/Spread_1.xml"/><idPkg:Spread src="Spreads/Spread_2.xml"/></Document>',
        )
        zf.writestr(
            "Spreads/Spread_1.xml",
            '<?xml version="1.0" encoding="UTF-8"?><idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Spread Self="s1"><Page GeometricBounds="0 0 400 300"/></Spread></idPkg:Spread>',
        )
        zf.writestr(
            "Spreads/Spread_2.xml",
            '<?xml version="1.0" encoding="UTF-8"?><idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Spread Self="s2"><Page GeometricBounds="0 0 400 300"/></Spread></idPkg:Spread>',
        )
    cases.append((idml, "pptx"))

    # 5. iWork (.pages) + PIM (.ics)
    pages = td / "memo.pages"
    with zipfile.ZipFile(pages, "w") as zf:
        zf.writestr("Index/Document.iwa", b"\x00\x04\x00\x00Bench Pages")
        zf.writestr("Metadata/Properties.plist", b"Pages 14.0")
    cases.append((pages, "md"))

    ics = td / "calendar.ics"
    ics.write_text("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Bench Sync\r\nDTSTART:20260501T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n", encoding="utf-8")
    cases.append((ics, "svg"))

    return cases


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("binary", type=pathlib.Path, help="Path to ibisOffice binary")
    ap.add_argument("--corpus-dir", type=pathlib.Path, default=None, help="Optional local corpus directory")
    args = ap.parse_args()

    if not args.binary.is_file():
        print(f"Binary not found: {args.binary}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory() as tmp:
        td = pathlib.Path(tmp)
        out = td / "out"
        out.mkdir()
        cases = generate_synthetic_bench_files(td)
        if args.corpus_dir and args.corpus_dir.is_dir():
            for p in sorted(args.corpus_dir.iterdir()):
                if p.is_file():
                    cases.append((p, "md"))

        print("| File | Export | Time (ms) | Output (bytes) |")
        print("| --- | --- | ---: | ---: |")
        for src, fmt in cases:
            dt_ms, size = bench_case(args.binary, src, fmt, out)
            print(f"| `{src.name}` | `{fmt}` | {dt_ms:.1f} | {size} |")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
