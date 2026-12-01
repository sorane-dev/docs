# OASYS preview fixtures

`synthetic.oas` is a generated two-page document. It exercises Japanese text,
half-width ASCII, an explicit line end and page break, and a placeholder for
a proprietary character. It contains no third-party document bytes.

[LODE 0.26](https://www.vector.co.jp/download/file/dos/writing/fh018146.html)
includes the historical OASYS online document `特殊文字.BIN` in `lode026.lzh`.
The file contains a character chart. Obtain the archive from Vector and
extract the sample locally. The original stays outside Git because its
standalone redistribution terms have not been established.

- Archive SHA-256: `9e5b243cc6486975ae832097d2e3d66c4ca8e9fdd47eaccf6f0ca4d739c95800`
- Document SHA-256: `024c59d2fd80136dd0980e1e1c1787533fe1d57204c7cf6d3a1023ce0ae36cbb`
- Observed: 5,888 bytes, one source page, 49 text records, first line starts
  with `&H2820 :=`. The chart includes all 20 codes from `2949` through
  `295C`. [JA7RHK's 30AX converter](https://github.com/ja7rhk/OASYS_SJIS_Converter/blob/e9ab3f848db5030c52c542c1e3ad7abc87e8a379/OASYS.cpp#L227-L232)
  identifies these as circled numbers 1–20. Its source repository contains
  no original OASYS documents. The chart also contains other proprietary
  glyphs that still appear as `�`.

## OASYS/Win

`synthetic.oa2` exercises descriptor and payload lengths, a text stream
split inside a CP932 character, half-width kana, the observed frame codes,
and an unsupported glyph. It contains no third-party document bytes.

[TONAMI Software Group's sample page](https://mfe.sakura.ne.jp/cg/girl_oas.html)
links the original OASYS/Win drawings and shows the expected appearance.
Download the originals for local validation. Keep them outside Git because
their redistribution terms have not been established.

| Sample | Size | SHA-256 | Body records before DOS EOF |
| --- | ---: | --- | ---: |
| [prty001.oa2](https://mfe.sakura.ne.jp/cg/prty001.oa2) | 5,409 | `ba78f49d270dfca87f1820e91a3170974635c021d956c55fcedcf4bab9cd2a72` | 25 |
| [prty002.oa2](https://mfe.sakura.ne.jp/cg/prty002.oa2) | 6,952 | `70ec3b04e3f3e75e23ad883784d2a03bf47402b4162796cb5e870165c5cc867c` | 46 |

Both originals contain format (`1OAS2FMT`), graphics (`1OAS2GRP`), and
DOS text (`5DOSTXT`) sections. After the four-byte file header, each
section starts with `F7 7E 80 00`. Its `F1 11` descriptor and
`F0 04` payload records give their lengths as big-endian 16-bit values.
The first `F4 00` descriptor field identifies the payload type.

The preview reads CP932 text with CRLF line breaks and DOS EOF from
`5DOSTXT`. It maps the eight frame codes (`FC 9F` through `FC A6`)
observed at the top, sides, and bottom of both samples. The preview
removes two inline formatting wrappers observed in these files: the
`EF C0 32` / `EF C0 33` pair around a star and the `EF C0 A2` /
`EF C0 C1` pair around text after the observed `EF CC` style properties.
The enclosed text and symbols remain visible. Other codes are still
reported as unsupported. The preview does not render the graphics
section or reproduce the original page layout.

The [2009 manual inquiry](https://w.atwiki.jp/ooooasys/pages/21.html)
identifies the February 1992 manual (99FR-8370-1) for OAS, FMT, and OA2.
The entry records the manual's ordering information at the time.
Useful additional samples include OA3, multi-page prose, vertical text,
tables, and external characters, with reference exports from OASYS.
