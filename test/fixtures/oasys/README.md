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
  with `&H2820 :=`. The chart contains proprietary glyphs shown as `�`.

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

Both originals contain a format section, a graphics section, and a
`5DOSTXT` section containing CP932 text, CRLF line breaks, and a DOS EOF
byte. The preview reads the text section and maps the eight frame codes
observed at the top, sides, and bottom of both samples. It does not render
the graphics section or reproduce the original page layout.

The [2009 manual inquiry](https://w.atwiki.jp/ooooasys/pages/21.html)
identifies the February 1992 manual (99FR-8370-1) for OAS, FMT, and OA2.
The entry records the manual's ordering information at the time.
Useful additional samples include OA3, multi-page prose, vertical text,
tables, and external characters, with reference exports from OASYS.
