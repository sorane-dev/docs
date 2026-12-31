<p align="right"><a href="cli-options.md">English</a> | <b>日本語</b></p>

# ibisOffice コマンドラインオプション

ibisOffice は、グラフィカルなオフィススイートとして通常通り起動できるだけでなく、ターミナルやバッチスクリプト、CI/CD パイプラインから利用可能な強力なコマンドラインインターフェース（CLI）を備えています。

画面を表示せずに Word・Excel・PowerPoint ドキュメントを PDF や PNG 画像に高速変換する **ヘッドレス・エクスポート** や、印刷オプションの指定、起動時間のベンチマーク計測などが可能です。

---

## 目次

1. [基本構文](#基本構文)
2. [ファイルを開く・表示オプション](#ファイルを開く表示オプション)
3. [ヘッドレス・エクスポート（--export）](#ヘッドレスエクスポート--export)
4. [印刷・エクスポート詳細オプション](#印刷エクスポート詳細オプション)
   - [Word (.docx) 向けオプション](#word-docx-向けオプション)
   - [PowerPoint (.pptx) 向けオプション](#powerpoint-pptx-向けオプション)
5. [UI スナップショット（--export ui）](#ui-スナップショット--export-ui)
6. [パフォーマンス計測・ベンチマーク](#パフォーマンス計測ベンチマーク)
7. [実用例（レシピ）](#実用例レシピ)

---

## 基本構文

```bash
# 通常の GUI 起動（ファイル指定またはスタートウィンドウ）
ibisOffice [OPTIONS] [FILE]

# ヘッドレス・エクスポート（画面を出さずにファイルを出力して終了）
ibisOffice --export <format> [EXPORT_OPTIONS] <FILE>

# ヘッドレス検査（画面を出さずに検査して終了。全合格は 0、未達ありは 1、入力エラーは 2）
ibisOffice --check pdf-ua [--out-file <report.json>] <FILE>

# UI スナップショット（画面を出さずにエディタUIのスナップショットを保存）
ibisOffice --export ui [--out-dir <dir>] [--steps <steps>] [<FILE>]

# AI エージェント向けの MCP サーバー（画面は出さない。MCP サーバーの文書を参照）
ibisOffice --mcp [OPTIONS]
ibisOffice --mcp --help

# 起動時間・パフォーマンス測定
ibisOffice [--timing] [--quit-after-first-frame] [<FILE>]
# 使い方・版の表示（画面は出さない。終了コード 0）
ibisOffice -h
ibisOffice --help
ibisOffice -V
ibisOffice --version

# `-` で始まるファイル名は `--` の後に書く
ibisOffice -- -report.docx
```

`-` で始まり、オプションにない引数は、ファイル名にならずエラー（終了コード 2）になります。

`ibisOffice --mcp` は、AI エージェントが文書を読み書きするための MCP サーバーを起動します（`--tool-categories` を付けると、222 ツールを一度に保持できないクライアント向けに `tools/list` でカテゴリー検索の 2 ツールだけを返します）。すべての MCP オプションは `ibisOffice --mcp --help` で表示します。詳しくは [MCP サーバー](mcp-ja.md) を参照してください。

### 対応ファイル形式
- **文書（DOCX 系）**: `.docx`・`.doc`・`.odt`・`.rtf`・`.md`（Markdown）・`.epub`（リフロー型 EPUB 3）・`.hwp`・`.hwpx`・`.jtd`・`.oas` / `.oa2`（富士通 OASYS、読み取り専用）・法令 XML / Lawtext
- **表計算（XLSX 系）**: `.xlsx`・`.xls`・`.ods`・`.csv`・`.tsv`
- **プレゼンテーション（PPTX 系）**: `.pptx`・`.ppt`・`.odp`・Marp スライド（フロントマターに `marp: true` を含む `.md`）
- **固定レイアウト・図面**: `.pdf`・`.xps`・`.ofd`・`.xdw`・`.vsdx`（図面）

※ `FILE` を省略して起動した場合は、テンプレート選択や新規作成が可能な「スタートウィンドウ」が開きます。

---

## ファイルを開く・表示オプション

| オプション | 引数 | 説明 |
|---|---|---|
| `FILE` | ファイルパス | 起動時に開く `.docx`, `.xlsx`, `.pptx` ファイルのパス。 |
| `--slide` | `<number>` | 起動時に指定したスライド番号（1 始まり）を直接表示します（PowerPoint 向け）。 |
| `--read-only` | （なし） | 閲覧だけのために開きます。編集はできず、サイドパネルは閉じたままです。 |
| `--background` | （なし） | 窓を他のアプリの後ろに開きます。ibisOffice は前面に出ず、どの窓もキーボードのフォーカスを取りません。起動済みのアプリに後から渡したファイルも同じで、利用者が自分で前に出す（Dock のアイコン、窓の一覧、Cmd+Tab）まで続きます。Mac では `open -g` も付けて起動します（`open -g -n ibisOffice.app --args --background FILE`）。`--export`・`--mcp` では無視されます。 |
| `--no-font-prompt` | （なし） | 起動時の初回フォント設定ダイアログ（セットアップ）の自動表示を抑止します（`--slide`・`--background` 指定時も自動で抑止されます）。メニューの **ヘルプ → セットアップ** からはいつでも手動で開けます。 |
| `--check` | `pdf-ua \| pdf-x` | 画面を出さずに `<FILE>` を検証し、JSON を標準出力（または `--out-file`）へ出力します。<br>・`pdf-ua`: PDF/UA（ISO 14289-1）構造・メタデータ 8 項目（`/Lang`・`/MarkInfo /Marked`・`/StructTreeRoot`・`/ViewerPreferences /DisplayDocTitle`・`/Outlines`・`/Info /Title`・XMP `pdfuaid:part`・XMP `dc:title`）を検査。<br>・`pdf-x`: PDF/X（`1a` / `3` / `4` / `4p`、`--pdfx-profile` で明示指定可）のバージョン・`/Trapped`・`/ID`・`/GTS_PDFX` 出力インテント・`/TrimBox`・フォント埋め込み・色空間・透過・対話要素禁止をプリフライト検査。<br>全項目合格は終了コード `0`、未達ありは `1`、空・破損・暗号化 PDF 等は `2` を返します。 |

**例:**
```bash
# PowerPoint ファイルを開き、最初から 5 枚目のスライドを表示する
ibisOffice --slide 5 presentation.pptx

# 文書を閲覧だけのために開く
ibisOffice --read-only report.docx
```

---

## ヘッドレス・エクスポート（--export）

文書の AI 向け書き出し、引用照合、DOCX の編集プレビューと別名保存は、`ai-json`、`ai-locate`、`ai-preview`、`ai-apply` を使用します。`ai-locate`、`ai-preview`、`ai-apply` には `--ai-query <file>` を、`ai-apply` には新しい出力先として `--out-file <file.docx>` を指定します。[Markdown リファレンスの CLI 実演](markdown-reference-ja.md#cli-で一括編集を試す)

`--require-preview` は `--export ai-apply` 専用です。編集案の `previewSha256` がプレビュー時に返された値と一致する場合に保存できます。

`--ai-receipt` を `ai-apply` に付けると、保存後に出力先と SHA-256 を含む JSON を標準出力に返します。

`ibisOffice --export md --include-metafile-previews --out-dir ./out input.docx` は、本文に元の EMF・WMF を残し、変換できた図の SVG と抽出できた文字を末尾に併記します。文字の順序は SVG の描画順です。輪郭や画像になった文字には OCR が必要です。ibisOffice は Markdown を DOCX に戻すときにプレビューの付録を除きます。

本文にはテキストボックスなどの図形を含めません（含めると DOCX に戻すときに本文の段落になるため）。図の横のテキストボックスに置いた出典などの文字も読むには `--include-shape-text` を付けます。各図形の段落を文書の順（本文、続いてヘッダー・フッター）に末尾の付録に並べます。この付録も DOCX に戻すときに除きます。`--include-metafile-previews` と併用できます。

`--include-xlsx-validations` を XLSX の `--export md` に付けると、表示シートの入力規則を Markdown に含めます。`--export xlsx` で規則を復元できます。[Markdown リファレンスの XLSX 往復](markdown-reference-ja.md#対応状況と残るギャップ)

`--include-xlsx-hidden-axes` を XLSX の `--export md` に付けると、表示シートの非表示行・列の値と式を Markdown に含めます。`--export xlsx` でセルと非表示状態を復元できます。

`--include-xlsx-hidden-sheets` を XLSX の `--export md` に付けると、非表示ワークシートを Markdown に含めます。`--export xlsx` でシートの順序、内容、`hidden` と `veryHidden` の状態を復元できます。入力規則や非表示行・列のオプションと併用できます。

`--include-xlsx-defined-names` を XLSX の `--export md` に付けると、ブック全体とシート単位の定義名を Markdown に含めます。`--export xlsx` で定義式とスコープを復元できます。

ウィンドウを一切表示せず、GPU / CPU レンダリングによりバックグラウンドで高速に出力を行い、完了後に即座に終了します。サーバー環境や自動化スクリプトに最適です。

| オプション | 引数 | 説明 |
|---|---|---|
| `--export` | `<format>` | エクスポート形式を指定します（必須）。<br>・`pdf`: ベクターグラフィックスと埋め込みフォントを含む高品質 PDF<br>・`pdf-ua-1`: アクセシビリティ対応のタグ付き PDF/UA-1（ISO 14289-1）。論理構造ツリー・アウトライン・`/Lang`・`/DisplayDocTitle`・図の `/Alt`・表見出し `TH` の `/Scope`・リンク `/Contents` を出力。必須のタイトル・言語・代替テキストが欠けている場合は書き出さず理由を示して失敗する<br>・`pdfa-2a`: 長期保存とアクセシビリティを両立する PDF/A-2a（ISO 19005-2 Level A）＋PDF/UA-1 タグ付きアーカイブ PDF<br>・`pdfa-2b`: 長期保存用の PDF/A-2b（ISO 19005-2）として書き出すベクター PDF。すべてのフォントを埋め込み、sRGB の出力インテントを付け、文書のプロパティ（タイトル・作成者・日時）を XMP に入れる。条件を満たせない文書（埋め込みを許さないフォント、どのフォントにも無い文字）は書き出さず、理由を出して失敗する<br>・`pdfa-3b`: 同じく PDF/A-3b（ISO 19005-3）。変換元のファイルを元の名前のまま、ソースとして埋め込む（`/AFRelationship /Source`）<br>・`pdfx-1a`: 商業印刷向け PDF/X-1a:2001（ISO 15930-1）。全色・画像を `moxcms` ICC プロファイルで CMYK 変換し、透過を含むページは高 DPI CMYK ラスタへ自動フラット化。`/TrimBox`・`/BleedBox`・`/GTS_PDFX` 出力インテント・`/Trapped /False` を付与し、リンク・しおり・暗号化を除外<br>・`pdfx-3`: 商業印刷向け PDF/X-3:2002（ISO 15930-3）。CMYK/RGB を許容し、透過ページを高 DPI フラット化。`/TrimBox`・`/BleedBox`・`/GTS_PDFX` 出力インテントを付与<br>・`pdfx-4`: 商業印刷向け PDF/X-4（ISO 15930-7）。CMYK/RGB と透過を維持したまま、CMYK ICC プロファイルを `/DestOutputProfile` として必須埋め込み、`/TrimBox`・`/BleedBox`・XMP `pdfxid:GTS_PDFXVersion` を付与<br>・`pdfx-4p`: 商業印刷向け PDF/X-4p（ISO 15930-7）。`pdfx-4` 相当で外部 ICC プロファイル参照（`/DestOutputProfileRef`＋`--icc-profile-url`）を出力<br>・`png`: 各ページ/スライドを PNG 画像として連番出力<br>・`jpg`（`jpeg` も可）: 各ページ/スライドを白背景合成済み JPEG 画像として連番出力（`<名前>-01.jpg`、`--jpeg-quality` で品質指定）<br>・`bmp`: 各ページ/スライドを白背景合成済み 24bit Windows BMP 画像として連番出力（`<名前>-01.bmp`）<br>・`tif` / `tiff`: マルチページ TIFF（LZW 圧縮）<br>・`svg`: Office 文書（`.docx`・`.xlsx`・`.pptx`・`.odt`・`.ods`・`.odp`・`.rtf`・`.md`・`.pdf` 等）を GPU 不要でページ単位のスタンドアロン SVG 1.1（`<名前>-01.svg`）として出力、または 2次元 CAD（`.dxf`・`.sfc`）、GIS（`.geojson`・`.shp`）、花子（`.jhd`・`.jhb`）をベクター SVG 出力<br>・`csv` / `tsv`: 表計算シートを CSV / TSV 出力（既定は UTF-8 BOM 付き）<br>・`unpack`: `winmail.dat`（TNEF）・`.eml`・`.lzh`・`.zip`・`.7z` から添付・収録ファイルを展開<br>・`pdf-image`: ページを画像化して埋め込んだ PDF<br>・`html`: 文書を 1 つの HTML ページ（グラフと SmartArt は画像。通常の Markdown はコード構文強調と CSS Paged Media `@page` を有効化）として `--out-dir` に `<名前>.html` で書き出す。表計算の場合は `--range` の最初の番号でシートを選ぶ<br>・`typst`: `sorane-mark` 1.1 で Markdown を Typst 形式へ変換し、`--out-dir` に `<名前>.typ`（または `--out-file`）で書き出す<br>・`webpub`: `sorane-mark` 1.1 で Markdown フロントマターから W3C / Vivliostyle Web Publication Manifest（`publication.json`）を生成し、`--out-file`（または `--out-dir` の `<名前>.publication.json`）へ書き出す<br>・`md`（`markdown` も可）: Markdown を `<名前>.md` で書き出す。DOCX・XLSX・PPTX・PDF・XPS・OFD・Markdown・法令 XML・Lawtext のファイルを受け付ける（[固定レイアウト文書を Markdown に書き出す](#固定レイアウト文書を-markdown-に書き出す)を参照）<br>・`ai-md` / `ai-markdown`: 公開対象フィルタ（`:::internal-only` 除外・`[redacted: ...]` マスク）と推定トークン数を算出した AI 向けクリーン Markdown を `--out-file`（または `--out-dir` の `<名前>.ai.md`）へ書き出す<br>・`llms-txt` / `llms-full-txt`: Markdown フォルダーから `llms.txt` 索引（または全展開 `llms-full.txt`）を `--out-file`（または `--out-dir`）へ書き出す<br>・`md-lint` / `md-lint-sarif`: ドメイン別 Markdown Lint（`--lint-profile` 指定可、`sorane-mark.toml` 自動検出・`unresolved-variable` / `unresolved-clause-ref` 対応）を実行し、JSON または SARIF 2.1.0 診断結果を `--out-file` または標準出力へ書き出す<br>・`pptx`: プレゼンテーション（`.pptx`・`.odp`・Marp `.md`）を `--out-dir`（または `--out-file`）に `<名前>.pptx` で書き出す<br>・`docx`: プレゼンテーション（`:::handout` ブロックを含む／含まない Marp `.md`・`.pptx`・`.odp`）から配布資料 `.docx` を生成、または文書（通常 `.md`・`.docx`・`.odt`・`.rtf`・`.txt`）を `--out-dir`（または `--out-file`）に `<名前>.docx` で書き出す（`--range`・`--include-notes`・`--include-thumbnails`・`--no-slide-summary` 対応）<br>・`txt`（`text` も可）: PDF・XPS・OFD の文字だけを `<名前>.txt` で書き出す（同じ節を参照）<br>・`lawxml`: 法令 XML を `<名前>.xml` で書き出す。入力は `md` と同じ<br>・`lawtext`: Lawtext を `<名前>.lawtext` で書き出す。入力は `md` と同じ<br>・`sbom-review`: 2 つのリリースの CycloneDX SBOM と OSV-Scanner の結果を比べた Markdown またはブック<br>・`sbom-table`: CycloneDX の SBOM・CBOM、または OSV-Scanner の JSON をブックにする<br>・`tls-cbom`: オフライン TLS 走査結果（`sslyze` JSON・`testssl.sh` JSON・`sslscan` XML）を CycloneDX 1.6 観測 CBOM JSON（`.xlsx` 指定時は `--hosts` CSV 結合集計ブック）へ変換する<br>・`cbom-plan`: 外部 YAML プロファイル（`ibis.cbom.ledger.v1`、`--profile`）で CBOM JSON から PQC 移行計画 `.xlsx` を生成する（`--previous` で前版 `bom-ref` 引き継ぎ対応）<br>・`cbom-check`: 外部 YAML 検査プロファイル（`ibis.cbom.compliance.v1`、`--profile`）で CBOM JSON を検査し、違反があれば非ゼロ終了コードを返す（CI ゲート向け）<br>・`row-heights`: `.xlsx`・`.xls` の各シートの各行の高さ（ポイント）。ibisOffice がファイルを開いたときの高さ（[ブックの行の高さ](#ブックの行の高さrow-heights)を参照）<br>・`ui`: エディタの UI 画面のスナップショット |
| `--jpeg-quality` | `<1-100>` | `--export jpg` の JPEG 品質を指定します（既定: `90`）。 |
| `--icc-profile` | `<file>` | PDF/X の CMYK 色変換および出力インテント埋め込みに使う CMYK ICC プロファイル（`.icc`/`.icm`、別名 `--pdfprofile`）。省略時は OS 導入済み CMYK プロファイルまたは内蔵 CMYK ICC v2 プロファイルを使用します。 |
| `--icc-output-condition` | `<id>` | PDF/X 出力インテントの `OutputConditionIdentifier`（例: `JC200103`・`FOGRA39`）。 |
| `--icc-registry` | `<url>` | PDF/X 出力インテントの `RegistryName`（既定: `http://www.color.org`）。 |
| `--icc-profile-url` | `<url>` | `pdfx-4p` で `/DestOutputProfileRef /URLs` に記載する外部 ICC プロファイル URL。 |
| `--embed-output-intent` / `--no-embed-output-intent` | （なし） | `pdfx-1a` / `pdfx-3` で ICC プロファイルを埋め込むかを切り替えます（`pdfx-4` は常に埋め込み、`pdfx-4p` は常に外部参照）。 |
| `--bleed` | `<mm>` | PDF/X の塗り足し幅（ミリメートル、`0..=100`）。`/MediaBox`・`/BleedBox`・`/TrimBox` を自動設定します。 |
| `--pdf-transparency` | `auto\|flatten\|keep` | PDF/X の透過処理方針（`auto` は `pdfx-1a`/`pdfx-3` で自動フラット化・`pdfx-4`/`pdfx-4p` で透過維持、`flatten` は `--dpi`（既定 `300`）で透過ページを高 DPI フラット化）。 |
| `--pdf-cmyk` | （なし） | `pdfx-3`・`pdfx-4`・`pdfx-4p` でも全色・画像を強制 CMYK 変換します（`pdfx-1a` は常に CMYK）。 |
| `--pdf-reverse-pages` | （なし） | PDF・SVG エクスポートのページを逆順に出力します。 |
| `--pdf-error-on-fault` / `--no-pdf-error-on-fault` | （なし） | PDF/X 書き出し後プリフライト違反時に失敗（既定）とするか警告のみにして続行するかを指定します。 |
| `--pdfx-profile` | `1a\|3\|4\|4p` | `--check pdf-x` 実行時に検証対象とする PDF/X 規格を指定します。 |
| `--lint-profile` | `<profile>` | `md-lint` / `md-lint-sarif` 実行時のドメイン Lint プロファイル（`gov-accessible`・`agent-skill`・`madr`・`standards`）。省略時はフロントマター `lint_profile:` またはファイルパスから自動判定します。 |
| `--encoding` | `<enc>` | `--export csv|tsv` 時の文字コードを指定します（`utf8-bom`（既定）、`utf8`、`sjis`、`cp932`）。 |
| `--out-dir` | `<dir>` | 出力先ディレクトリを指定します（デフォルト: カレントディレクトリ `.`）。ディレクトリが存在しない場合は自動作成されます。 |
| `--out-file` | `<file>` | `pptx`・`docx`・`sbom-review`・`sbom-table`・`row-heights` の出力先。`pptx`: 省略時は `--out-dir` の `<名前>.pptx`。`docx`: 省略時は `--out-dir` の `<名前>.docx`。`sbom-review`: `.xlsx` ならブック、それ以外は Markdown。省略時は標準出力。`sbom-table`: 必須で、`.xlsx` の名前にします。`row-heights`: 省略時は標準出力。`sbom-review` と `sbom-table` は既存のファイルを上書きしません。 |
| `--old-sbom`、`--new-sbom`、`--old-scan`、`--new-scan` | `<file>` | `--export sbom-review` の 4 つの JSON の入力。 |
| `--profile` | `<file>` | `--export cbom-plan`（`ibis.cbom.ledger.v1`）または `--export cbom-check`（`ibis.cbom.compliance.v1`）用の外部 YAML プロファイル。サンプルは [templates/cbom/](templates/cbom/) にある。 |
| `--hosts` | `<file>` | `--export tls-cbom` で `.xlsx` 集計ブックを出力するときに結合するホスト属性 CSV（`host,system_name,owner,group`、任意）。 |
| `--previous` | `<file>` | `--export cbom-plan` で人手記入列を `bom-ref` で引き継ぐための前版計画 `.xlsx`（任意）。 |
| `--width` | `<px>` | `png`・`jpg`・`bmp` と `pdf-image` の画像の横幅ピクセル数を指定します。アスペクト比は自動維持されます。省略時は解像度（`--dpi`）から決まります。 |
| `--dpi` | `<N>` | `png`・`jpg`・`bmp`・`pdf-image` および PDF/X 透過フラット化時の解像度（dpi）。画像の大きさは、ページの大きさ（インチ）×`N` です。省略時は **設定 → 保存 → 書き出す画像の解像度** の値です（既定は `400`、PDF/X フラット化時は `300`）。`--width` があれば `--width` を使います。1 億ピクセルを超える画像は、縦横比を保って縮めます。 |
| `--range` | `<range>` | 出力するスライドまたはページの範囲を指定します（例: `1`, `1,3-5`, `2-`）。省略時は全ページ/全スライドが出力されます。以前の名前 `--slides` も使えますが、警告が出ます。 |
| `--include-layout` | （なし） | スライドのレイアウト情報を付加してエクスポートします。以前の名前 `--layout` も使えますが、警告が出ます。 |
| `--include-notes` | （なし） | `--export docx` 時：発表者ノート（`<!-- ... -->`）を配布資料に含めます（既定は除外）。 |
| `--include-thumbnails` | （なし） | `--export docx` 時：各スライドのレンダリング済みサムネイル画像を配布資料に埋め込みます。 |
| `--no-slide-summary` | （なし） | `--export docx` 時：スライド要点（箇条書き・本文・表）を省略し、章見出しと `:::handout` 本文のみを出力します。 |

**例:**
```bash
# プレゼンテーション全体を PDF に変換
ibisOffice --export pdf presentation.pptx

# 1ページ目から3ページ目までを幅 2560px の高解像度 PNG として dist/ に保存
ibisOffice --export png --out-dir dist/ --width 2560 --range 1-3 document.docx

# スライドを 150 dpi の PNG にする
ibisOffice --export png --dpi 150 presentation.pptx
```

### JSON・JSONL の構造を閲覧する

デスクトップ版では「ファイル → 開く」またはフォルダー一覧から、通常の JSON を読み取り専用のツリーで開けます。フォルダー一覧では JSONL、NDJSON もツリーで開けます。JSONL は元の行番号付きで表示され、文字列を検索して行を絞り込めます。選んだ行のオブジェクトや配列を展開し、項目を選ぶと元データ上の位置と値を確認できます。整形式の行は、不正な行が混在していても閲覧できます。検索時はレコード一覧に加え、選択中のレコードのフィールド名や値を未展開の階層まで探せます。結果を選ぶと該当フィールドを開きます。

単一の JSON では、展開して読み込んだ項目を検索できます。名前がある配列要素には名前が表示されるため、CycloneDX の構成部品や暗号資産を番号と名前で区別できます。配列・オブジェクトの直下は256件ずつ表示し、入力は128 MiB、JSONL は先頭100万行まで閲覧できます。文書エディターの「表示 → 見出しアウトライン」も同じ階層表示を使い、見出しを選ぶと文書内の位置に移動します。

CycloneDX JSON は通常の「開く」とフォルダー一覧のどちらからも棚卸し表で開きます。「表示 → BOMの依存関係ツリーを開く」で読み取り専用のツリーを開き、「棚卸し表を表示」で元のウィンドウに戻れます。ツリーには、対象システムと構成部品・暗号資産・サービス・依存関係の項目数を最初に表示します。構成部品数には対象コンポーネントと暗号資産を含みます。依存関係の `dependsOn` や暗号資産の `signatureAlgorithmRef` などの値を選ぶと、同じファイル内で一意に解決できる `bom-ref` へ移動できます。参照先から文書全体へ戻れます。項目の詳細には、ファイル内で一意に解決できる直接の依存先・依存元・提供先・提供元も表示します。関係する項目名を選ぶと、その詳細へ移動できます。検索欄では構成部品・暗号資産・サービスを名前、`bom-ref`、種類で検索でき、結果の階層上の位置を確認して詳細を開けます。

自治体連携ファイルのヘッダーを持つ UTF-8 CSV（BOMあり・なし）は「開く」で判定されます。幅広・繰り返し列あり・列数が不揃いの場合はツリーで、整形された狭いファイルは読み取り専用の表で開きます。以下はツリーの操作です。先頭レコードを列名とし、選んだレコードを列番号付きで縦に表示します。同じ名前の列も列番号で区別できます。検索欄では選択中のレコードの列名・列番号・表示値で絞り込めます。`項目_1`・`項目_2` のように連番付きの列が複数ある場合は一つのグループにまとめます。コードの先頭ゼロや長い整数、引用符内の改行を保持し、数式を評価しません。項目を選ぶと引用符を含む元の値とバイト位置を確認できます。同じフォルダーに拡張子を `.hed` に置き換えた格納完了通知ファイルがあれば、ファイル名・バイト数・ヘッダーを除くデータ件数を照合します。不一致は通知の値と実際の値を表示します。

Markdown の見出し行にある「本文のセクションを折りたたむ」を押すと、文書ビューでその見出しの配下を折りたためます。「本文のセクションを展開する」で元に戻せます。折りたたみは表示状態で、Markdown ファイルには保存しません。

### ブックの行の高さ（`row-heights`）

```bash
ibisOffice --export row-heights book.xlsx heights.tsv
```

各シートの各行の高さを、ポイントで書き出します。ibisOffice がファイルを開いたときの高さです（印刷のための拡大・縮小の前）。出力はタブ区切りで、見出しは `sheet`、`name`、`row`、`height_pt`、`kind` です。1 行に 1 つの行を書きます。シートの番号（1 から）、シート名、行の番号（1 から）、高さ（非表示の行は `0`）、`custom`（ファイルが高さを決めている）または `auto` です。各シートの最後に、`kind` が `default` の行を書きます。シートが持つ最後の行の次の番号と、そこから先のすべての行の高さです。出力先は 2 つ目のファイル名か `--out-file` です。どちらも無ければ標準出力に書きます。

### SBOM と脆弱性スキャンの比較（`sbom-review`）

```bash
ibisOffice --export sbom-review \
  --old-sbom old.cdx.json --new-sbom new.cdx.json \
  --old-scan old.osv.json --new-scan new.osv.json \
  --out-file remediation.md
```

各リリースに対応する CycloneDX JSON と OSV-Scanner の `--format json` 出力を渡します。Markdown には旧版・新版の検出バージョン、SBOM に記載されたバージョン、勧告へのリンク、入力ファイルの SHA-256 が入ります。`--out-file` を省くと標準出力に書き出します。入力は各 32 MiB までです。

検出はパッケージと OSV ID の完全一致で比較します。SBOM 側は crates.io、npm、PyPI、Go の Package URL で照合します。新版で検出されず、かつ新版 SBOM の該当パッケージが単一バージョンで旧スキャンの勧告にある `fixed` と一致する場合は、両方の事実を表示します。比較には同一条件で採取したスキャン結果を使用し、スキャン範囲と本番への反映は別途確認してください。

比較結果を表計算で開くには、出力名を `remediation.xlsx` にします。検出結果、旧版・新版の部品一覧、入力の SHA-256、判定の注意事項が別シートになります。部品一覧は SBOM に記載された構成を表示します。

比較をせずに単体の SBOM やスキャン結果を表計算で開く場合は、次のように変換します。

```bash
ibisOffice --export sbom-table bom.cdx.json --out-file components.xlsx
ibisOffice --export sbom-table scan.osv.json --out-file findings.xlsx
```

デスクトップ版では **ファイル → 開く** から対応する JSON を開くと、編集可能な未保存のブックになります。`Findings` に担当・期限・判断・理由・証拠 URL を記入し、XLSX として保存できます。

**ファイル → 脆弱性レビューを更新…** で新しい OSV-Scanner JSON を選ぶと、現在の判断欄を引き継いだ新規ブックが開きます。新規検出、バージョン変更、再検出を要確認として表示します。未検出の行は最後に検出されたバージョンとともに残ります。比較元の SBOM や追加のワークシートは元のブックで参照できます。

**ファイル → 脆弱性レビューの要対応を表示…** で、その日の担当未設定、対応期限超過、延期期限切れ、スキャン差分の要確認を新しいブックに一覧表示します。期限はブックの日付セルまたは `YYYY-MM-DD` で入力します。判断を `延期`、`リスク受容`、`Deferred`、`Risk accepted` とした行では、期限を例外の見直し日として扱います。当日は期限内です。対応状況の記入は元のブックで行ってください。

CycloneDX JSON に暗号資産が含まれる場合は、暗号資産とその参照関係を別シートに表示します。暗号関連資材の値は表に転記されません。[CBOMの合成サンプル](../test/fixtures/cbom/README.md)

旧版・新版の暗号資産と参照関係の差分をXLSXで確認するには、`--export cbom-compare --old-sbom before.cdx.json --new-sbom after.cdx.json --out-file changes.xlsx` を使用します。暗号資産は `bom-ref` で照合します。

---

## 印刷・エクスポート詳細オプション

Microsoft Office の印刷・エクスポート詳細設定に準拠した出力制御が可能です。

### Word (.docx) 向けオプション

| オプション | 説明 |
|---|---|
| `--print-backgrounds` | 背景の色とイメージ（ページ背景）を出力に含めます（Word の「背景の色とイメージを印刷する」オプション準拠）。 |
| `--print-hidden-text` | 隠し文字を出力に含めます（Word の「隠し文字を印刷する」オプション準拠）。 |
| `--print-markup` | 変更履歴やコメント（校閲マークアップ）を出力に含めます（Word の「変更履歴とコメントを印刷する」準拠）。既定では `--export pdf`（PDF/A・PDF/UA・`pdf-image` を含む）は含めません。PNG・HTML の書き出しの既定は含めます。 |
| `--no-print-markup` | 変更履歴やコメントを出力から除外します。`--print-markup` と両方を指定したときは、後に指定したほうが有効です。 |
| `--markup-mode <all\|simple\|none\|original>` | DOCX 書き出し時の校閲マークアップ表示モードを指定します（デフォルト: `all`）。PDF では `--print-markup` と一緒に指定します。`all`: すべての変更履歴/コメント、`simple`: シンプルな変更履歴/コメント、`none`: 変更履歴/コメントなし、`original`: オリジナル。 |
| `--markup-reviewer <name>` | DOCX 書き出し時に変更履歴・コメントを表示する校閲者を絞り込みます（複数回指定可）。 |
| `--markup-no-reviewers` | DOCX 書き出し時にすべての校閲者の変更履歴・コメントを非表示にします（すべての校閲者のチェックを外した状態相当）。 |

**例:**
```bash
# 背景画像を含めた PDF を生成（校閲マークアップは既定で含めない）
ibisOffice --export pdf --print-backgrounds report.docx

# 変更履歴とコメントを含めた PDF を生成
ibisOffice --export pdf --print-markup report.docx
```

### PowerPoint (.pptx) 向けオプション

#### カラーモード
| オプション | 引数 | 説明 |
|---|---|---|
| `--print-color` | `color` \| `gray` \| `bw` | 印刷カラーモードを指定します（デフォルト: `color`。表計算の PDF / PNG 書き出しにも対応）。<br>・`color`: カラー印刷<br>・`gray`: グレースケール印刷<br>・`bw`: 単純白黒（ハイコントラスト白黒印刷） |

#### 配布資料（ハンドアウト）設定
| オプション | 引数 | 説明 |
|---|---|---|
| `--handout` | `<n>` | 1ページに複数のスライドを配置する配布資料形式で出力します。<br>指定可能な値: `1`, `2`, `3`, `4`, `6`, `8`, `9`, `16` |
| `--handout-landscape` | （なし） | 配布資料の用紙の向きを「横向き（ランドスケープ）」にします。 |
| `--handout-order` | `horizontal` \| `vertical` | 配布資料のスライドの並び順（デフォルト: `horizontal`。PowerPoint と同じ）。`horizontal` は横に並べてから次の行へ、`vertical` は縦に並べてから次の列へ進みます（1 ページ 4・6・9 枚の場合）。 |
| `--print-frame` | （なし） | 各スライドの外周に細い枠線を付けて出力します（「スライドに枠を付けて印刷」）。 |
| `--notes-pages` | （なし） | スライド画像の下に発表者ノートを配置した「ノート ページ」形式で出力します。 |
| `--outline-pages` | （なし） | スライド内のテキスト階層のみを箇条書きで並べた「アウトライン」形式で出力します。 |

#### 配布資料ヘッダー・フッター
| オプション | 引数 | 説明 |
|---|---|---|
| `--handout-header` | `<text>` | 配布資料のヘッダー文字列を指定します。 |
| `--handout-date` | `<text>` | 配布資料の日付欄の文字列を指定します（デフォルト: 今日の日付。配布資料マスターのヘッダーとフッターの設定で日付がオフなら出しません）。 |
| `--handout-footer` | `<text>` | 配布資料のフッター文字列を指定します。 |
| `--handout-number` | （なし） | 配布資料にページ番号を印刷します（デフォルトでオン。配布資料マスターのヘッダーとフッターの設定でオフなら出しませんが、このオプションを付けると出します）。 |
| `--no-handout-date` | （なし） | 配布資料・ノート・アウトラインに日付を印刷しません。 |
| `--no-handout-number` | （なし） | 配布資料・ノート・アウトラインにページ番号を印刷しません。 |

**例:**
```bash
# 1ページに3スライド配置し、枠線付き・横向き・ヘッダー・日付・ページ番号入りで PDF 出力
ibisOffice --export pdf --handout 3 --handout-landscape --print-frame \
  --handout-header "社内勉強会資料" --handout-date "2026-10-16" --handout-number \
  presentation.pptx

# 発表者ノート付き PDF を生成
ibisOffice --export pdf --notes-pages presentation.pptx
```

---

### 国土数値情報の属性表

国土数値情報の配布 ZIP からシェープファイルまたはGeoJSONの属性を XLSX に保存します。文字列型のコードは先頭のゼロを保持し、数値型は数値セルになります。点データには元の座標系の X、Y を付けます。出典、配布メタデータにある日付、CRS、宣言された文字コードは `Source` シートで確認できます。

```bash
ibisOffice --export gis-xlsx --gis-where 'N03_007=13101' \
  --out-file chiyoda.xlsx N03-20260101_13_GML.zip
```

`--gis-where` は任意の完全一致条件です。対象レイヤーが複数ある場合は `--gis-layer` に ZIP 内の `.shp` または `.geojson` のパスを指定します。

元の座標系の `min-x,min-y,max-x,max-y` を `--gis-bounds` に渡すと、点または地物の外接矩形で絞り込みます。点データを同じ座標系の区域データに照合する場合は、区域 ZIP と集計キーを指定します。

```bash
ibisOffice --export gis-xlsx --gis-areas N03-20260101_13_GML.zip \
  --gis-area-key N03_007 --gis-area-where 'N03_007=13101' \
  --gis-value L01_008 --out-file chiyoda-prices.xlsx L01-26_13_GML.zip
```

`Summary` には区域キー別の地点数と、`--gis-value` を指定した場合の数値件数・平均を出します。この例の `L01_008` は公示価格（円/㎡）です。複数の区域キーに該当する地点は各区域に含まれます。該当区域のない地点も属性表に残すには `--gis-keep-unmatched` を追加します。

`--export gis-html` を指定すると、同じ範囲や区域条件で地図と属性表を備えた単体 HTML を保存できます。地図上の地物をクリックすると該当行に移動し、表の選択ボタンで地図上の地物を強調表示できます。地図の上限は10,000地物です。


国土数値情報の JPGIS XML は、行政区域（N03）、地価公示（L01）、土地利用細分メッシュ（L03-b）の Markdown と SVG に対応します。Shapefile が同梱されている ZIP から GML を検査する場合は、対象の XML を指定します。L03-b の SVG は間引いたプレビューで、Markdown のカテゴリ件数は全セルを集計します。

### GTFS の運行日別時刻表と路線図

`calendar.txt` と `calendar_dates.txt` を使って指定日の便を抽出し、停留所順の時刻表または路線図を保存します。路線、運行日、便、停留所の参照切れは該当ファイルとレコード番号で報告します。24時以降の時刻は運行日の表記で保持します。経路形状を持たない便は、停留所を通過順に結んで表示します。

```bash
ibisOffice --export gtfs-xlsx --gtfs-date 2026-12-04 --gtfs-route 01 \
  --out-file timetable.xlsx feed.zip
ibisOffice --export gtfs-svg --gtfs-date 2026-12-04 --out-file routes.svg feed.zip
```

### 不動産価格と道路交通量の再取得

取得条件を JSON に保存して `--export mlit-xlsx` に渡します。XLSX の `Source` シートに出典と再実行用の条件を記録します。API から取得済みの JSON を変換するには `--mlit-response response.json` を追加します。

不動産情報ライブラリの XIT001 の例です。API 取得時は申請で発行されたキーを環境変数 `REINFOLIB_API_KEY` に設定します。

```json
{"provider":"reinfolib","year":2025,"quarter":2,"municipality":"13101","price_class":"01"}
```

国土交通省交通量 API の5分値の例です。API利用規約を確認のうえ、配信範囲内の観測日時を指定します。範囲は西・南・東・北の順です。期間指定には `end_period` を追加し、最長24時間までを指定できます。

```json
{"provider":"xroad","period":"202612031155","bounds":[139.15,35.141,139.32,35.56],"road_type":3}
```

```bash
ibisOffice --export mlit-xlsx --out-file observations.xlsx query.json
```

### PLATEAU の地区別ファイルと地物属性

PLATEAU の ZIP を開くか Markdown に出力すると、`udx` 内の CityGML ファイルを一覧できます。目的のメッシュを選び、元の CityGML と属性表を保存します。単体 GML から属性表を作成する場合は `--plateau-member` を省略します。

```bash
ibisOffice --export md citygml.zip
ibisOffice --export plateau-gml --plateau-member udx/bldg/533935_bldg_6697_op.gml \
  --out-file district.gml citygml.zip
ibisOffice --export plateau-xlsx --out-file buildings.xlsx district.gml
```

Web の3Dプレビューで建物をクリックすると、元の `gml:id` と取得できた属性を表示します。属性表を1地物に絞るには `--plateau-id` にその ID を指定します。

### 河川観測値と観測所の照合

水文水質データベースなどから入手した観測表と観測所一覧を、ヘッダー付きのCSVとして指定します。両方に `観測所記号`、`観測所コード`、または `station_id` が必要です。観測日時は元の文字列を保ち、水位・雨量・流量は数値にできる値を数値セルにします。欠測の記号と照合できない観測行も確認できます。

```bash
ibisOffice --export river-xlsx --river-stations stations.csv \
  --out-file levels.xlsx observations.csv
```

## UI スナップショット（--export ui）

ヘッドレス環境で ibisOffice のエディタ UI 自体の描画状態をスナップショット（PNG）として記録します。UI のレイアウト検証や自動化テストで使用されます。

| オプション | 引数 | 説明 |
|---|---|---|
| `--steps` | `<steps>` | 実行する UI アクションをカンマ区切りで指定します（デフォルト: `start`）。<br>例: `start,pagedown,end` |

**例:**
```bash
# スタートウィンドウの UI 画面を output/ にキャプチャ
ibisOffice --export ui --out-dir output/

# ドキュメントを開いた状態のエディタ画面をキャプチャ
ibisOffice --export ui --out-dir output/ presentation.pptx
```

---

## パフォーマンス計測・ベンチマーク

ibisOffice の高速な起動処理・レンダリング各ステージの所要時間を精密に測定するためのオプションです。

| オプション | 説明 |
|---|---|
| `--timing` | 起動各ステージ到達時のミリ秒（プロセス開始からの経過時間）を標準エラー出力（stderr）に `ibisOffice timing: <stage> <ms>` 形式で出力します。 |
| `--quit-after-first-frame` | ドキュメントおよびウィンドウの初回描画が完了（第2フレーム安定描画後）した時点で、自動的にプロセスを正常終了します。 |

### 計測されるステージ一覧
- `main`: `main()` 関数の実行開始
- `app`: アプリケーションループ・プラットフォーム層初期化完了
- `window`: ウィンドウ生成完了
- `first-frame`: ウィンドウの初回フレーム描画完了
- `second-frame`: 第2フレーム描画完了
- `read`: ファイルデータのディスク読み込み完了（非同期スレッド）
- `parsed`: OOXML（ドキュメントモデル）解析完了
- `loaded`: レイアウト計算完了・ウィンドウへのドキュメント読み込み完了
- `document-frame`: ドキュメント内容の初回描画完了
- `document-second-frame`: ドキュメント内容の第2フレーム描画完了
- `slide-pictures`: 表示中スライドの画像デコード完了
- `all-pictures`: ドキュメント内全画像デコード・サムネイル生成完了

**例:**
```bash
# 起動時間を計測し、描画完了後に自動終了する
ibisOffice --timing --quit-after-first-frame presentation.pptx
```

出力例:
```text
ibisOffice timing: main 0.12
ibisOffice timing: app 12.45
ibisOffice timing: window 28.30
ibisOffice timing: read 31.10
ibisOffice timing: parsed 38.50
ibisOffice timing: loaded 45.20
ibisOffice timing: first-frame 48.90
ibisOffice timing: document-frame 52.10
ibisOffice timing: document-second-frame 68.40
```

---

## 実用例（レシピ）

### 1. ドキュメントの一括 PDF 変換（CI/CD・バッチ処理）
```bash
for file in docs/*.docx slides/*.pptx; do
  ibisOffice --export pdf --out-dir dist/ "$file"
done
```

### 2. Web 掲載用の高解像度サムネイル画像の自動生成
```bash
# スライド 1 枚目を幅 1920px の PNG として書き出し
ibisOffice --export png --range 1 --width 1920 --out-dir thumbnails/ presentation.pptx
```

### 3. 会議用 2 in 1 白黒ハンドアウト PDF の作成
```bash
ibisOffice --export pdf --handout 2 --print-color bw --print-frame \
  --handout-header "2026年10月度 経営戦略会議" \
  --handout-footer "アイビス株式会社 機密" \
  --handout-number --out-dir handouts/ strategy.pptx
```

### 4. AI 向け Markdown・`llms.txt`・ドメイン Lint SARIF の生成
```bash
# 社外向けマスク済みの AI-Ready Markdown を出力
ibisOffice --export ai-md --out-dir dist/ spec.md

# Markdown フォルダから llms.txt + llms-full.txt を一括生成
ibisOffice --export llms-full-txt --out-dir dist/ docs/

# 行政アクセシビリティ基準 (gov-accessible) で SARIF 2.1.0 を出力
ibisOffice --export md-lint-sarif --lint-profile gov-accessible --out-file spec.sarif spec.md

# Markdown から Typst 形式または W3C / Vivliostyle Web Publication Manifest を生成
ibisOffice --export typst --out-dir dist/ spec.md
ibisOffice --export webpub --out-dir dist/ spec.md
```

## 固定レイアウト文書を Markdown に書き出す

```sh
ibisOffice --export md --out-dir ./out input.pdf
```

PDF・XPS（OXPS を含む）・OFD の抽出可能な本文をページ順に書き出します。パスワードなしで開ける暗号化 PDF（所有者が印刷・複写だけを制限したもの。Standard セキュリティハンドラの RC4・AES-128・AES-256）は復号して読みます。利用者パスワードが必要な PDF はその旨を報告します。行の順序は文字の位置から推定します。ビューアで復号できた図形・画像は、ページ上の配置を持つ SVG として本文に添えます。画像だけのページは OCR を行いません。段落や表の意味構造、署名、原本と同じ組版の復元には別の処理が必要です。DOCX・PPTX の EMF/WMF は Markdown 内に元の画像データを保持します。一般のブラウザーでの EMF/WMF 表示は閲覧環境に依存します。

表の列位置を保つには `--text-layout physical` を付けます。各ページの本文を ```` ```text ```` ブロックに入れ、文字を紙面上の位置に応じた桁に置きます（半角 1 桁・全角 2 桁、`pdftotext -layout` 相当）。Markdown のエスケープはしません。既定の `--text-layout reading` は、各行を語の間を空白 1 つで区切った Markdown として書き出します。

```sh
ibisOffice --export md --text-layout physical --out-dir ./out input.pdf
```

本文だけが要るときは `--export txt` を使います。各ページの行をそのまま書き、ページの終わりに改ページ文字（form feed、`pdftotext` と同じ）を置きます。Markdown のエスケープも図形も付けません。描画や画像の展開をしないので `--export md` より速く終わります。`--text-layout physical` も使えます。

```sh
ibisOffice --export txt --text-layout physical --out-dir ./out input.pdf
```

DOCX の浮動画像は、画像データと表示寸法に加え、位置の基準・オフセット・回り込みを Markdown の `docx-anchor` 属性に保持します。この属性を残して DOCX に戻すと浮動画像になります。属性なしの画像はインラインとして読み込みます。

DOCX の画像のトリミングは `docx-crop` に左・上・右・下の順で 10 万分率を、回転と反転は `docx-transform` に角度（度の 60,000 分の 1）・左右反転・上下反転の順で保持します。

DOCX の画像は、代替テキストに含まれる括弧や改行も復元できます。代替テキストのタイトルと説明、装飾画像の指定も保持します。

DOCX の画像補正では、明るさとコントラストを `docx-lum` に10万分率で、二色化の暗色と明色を `docx-duotone` に sRGB の16進値で保持します。

DOCX の画像では、透明にする sRGB 色を `docx-clear` に、画像全体の不透明度を `docx-opacity` に10万分率で保持します。

彩度と白黒二値化のしきい値は、10万分率でそれぞれ `docx-saturation`（0〜400000）と `docx-bilevel`（0〜100000）に保持します。グレースケールは `docx-grayscale=true` で指定します。
