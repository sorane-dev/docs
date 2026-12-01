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

The preview handles the observed fixed-width online layout. OASYS/Win
`.oa2` and OASYS V10 `.oa3` still need original samples. Useful additions
include multi-page prose, vertical text, tables and rules, external
characters, and graphics, with reference exports or printouts from OASYS.
