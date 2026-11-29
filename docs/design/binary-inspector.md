# ファイル内容推定・構造化バイナリ解析支援 設計仕様

最終更新: 2026-11-28

## 1. 目的

実務のデータ品質課題（拡張子偽装・文字化け・破損ファイル）の診断と、今後の新フォーマット対応（仕様解析・デバッグ）の双方を支援するため、**Wasm・オフライン完結**のバイナリ解析基盤を構築する。

---

## 2. 全体構成（3 レイヤー）

1. **Layer 1: 純粋 Rust 解析コア（`crates/ibis-formats/src/binary_inspect.rs`）**
   - **内容推定（Content Sniffing）**: `sniff_format(data, filename_hint)`
     - マジックバイト、テキスト文字コード（BOM / UTF-8 / Shift-JIS / EUC-JP / UTF-16LE/BE）、CSV/TSV/JSON/XML/HTML 判定
     - ZIP コンテナ内の `[Content_Types].xml` / `mimetype` / フォルダ構造による OOXML / ODF / VSDX / HWPX / EPUB 判別
     - OLE/CFB コンテナのディレクトリツリーによる DOC / XLS / PPT / JTD / HWP / VSD / MPP / 暗号化 OOXML 判別
     - 拡張子と推定結果の不一致（`extension_mismatch`）検知
   - **コンテナ検査（Container Inspection）**: `inspect_container(data)`
     - CFB/OLE ストリーム一覧＋OLE `SummaryInformation`（プロパティセット）デコード
     - ZIP エントリ一覧（パス・圧縮サイズ・展開サイズ・圧縮方式）
   - **Hex ダンプ・文字列抽出・Data Inspector**
     - `format_hexdump`（ASCII / UTF-8 / Shift-JIS / UTF-16LE テキスト列切替）
     - `extract_strings`（ASCII / UTF-16LE 文字列とバイトオフセット抽出）
     - `inspect_scalars`（選択オフセットの整数・浮動小数点・DOS日時・Windows FILETIME 即時解釈）

2. **Layer 2: ワークスペース・UI 統合（`crates/sorane-workspace`）**
   - 右ドック（またはインスペクタ）に「バイナリ解析」ビュー／タブを統合し、コンテナツリー・Hex ダンプ・Data Inspector・正体推定結果を表示する。

3. **Layer 3: AI / MCP 連携（`crates/ibis-doc-service`）**
   - `app_get_binary_profile` ツールとして、未知ファイルや拡張子不一致ファイルの正体推定・コンテナ一覧・Hex スライス・Strings 抽出を AI アシスタント／MCP から利用可能にする。
