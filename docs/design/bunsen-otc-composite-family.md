# 文選明朝・文選ゴシック OTC 複合ファミリー対応設計

## 1. 背景と目的

[`sorane-dev/moji`](https://github.com/sorane-dev/moji) が配布する **文選明朝**（通常版・画面版）および **文選ゴシック**（v0.22.0 以降、ならびに KAGE 3 面版）は、1 つの `.otc`（OpenType Font Collection）ファイル内に **MJ 面（主面）** と **GJ 面（補助面）**（KAGE 版ではさらに **EX 面**）を別 Face として収録している。

2 面（または 3 面）構成となる理由は次の 2 点である。

1. **OpenType の 65,535 グリフ上限**：MJ 面（61,360+ グリフ）と GJ 面（9,420+ グリフ）を 1 Face に統合できない。
2. **ライセンス分離**：通常版・画面版の文選明朝および文選ゴシックでは、MJ 面が IPA フォントライセンス v1.0、GJ 面が SIL OFL 1.1 であり、再配布可能な単一 TTF への結合はできない。

本設計の目的は、利用者と文書フォーマット（DOCX / XLSX / PPTX / Markdown / JTD）からは **`文選明朝`・`文選明朝 画面版`・`文選ゴシック`（および `IPAmj明朝`＋`Add Character_GJMincho`）をそれぞれ単一のフォントファミリーとして扱える** ようにしつつ、描画・異体字入力・PDF 埋め込みの内部では同一系統の MJ 面→GJ 面（→EX 面）へ確実に連鎖させることである。

---

## 2. 対象フォントと OTC 構成（v0.22.0 / v0.14.0 KAGE）

| OTC ファイル | Face 0（主面：MJ） | Face 1（補助面：GJ） | Face 2（補助面：EX） | 特徴 |
| --- | --- | --- | --- | --- |
| `BunsenMincho-VF.otc` | `文選明朝` / `Bunsen Mincho` | `文選明朝 GJ面` / `Bunsen Mincho GJ Face` | — | `wght` 300–700 (既定 400)、JIS X 0213:2004、`jp90`、`chws`/`vchw`/`kern`、`HVAR`、MJ PUP・結合 PUP は Face 0 |
| `BunsenMinchoScreen-VF.otc` | `文選明朝 画面版` / `Bunsen Mincho Screen` | `文選明朝 画面版 GJ面` / `Bunsen Mincho Screen GJ Face` | — | 上記に加え TrueType 画面ヒント・`cvar`・`gasp` |
| `BunsenGothic-VF.otc` | `文選ゴシック` / `Bunsen Gothic` | `文選ゴシック GJ面` / `Bunsen Gothic GJ Face` | — | IPAex＋IPAmj ハイブリッド、`wght` 300–700、MJ PUP・結合 PUP は Face 0 |
| `BunsenKAGEMincho-VF.otc` | `文選KAGE明朝` / `Bunsen KAGE Mincho` | `文選KAGE明朝 GJ面` / `Bunsen KAGE Mincho GJ Face` | `文選KAGE明朝 EX面` / `Bunsen KAGE Mincho EX Face` | 全 3 面 SIL OFL 1.1、結合 PUP は Face 1 |
| `BunsenKAGEGothic-VF.otc` | `文選KAGEゴシック` / `Bunsen KAGE Gothic` | `文選KAGEゴシック GJ面` / `Bunsen KAGE Gothic GJ Face` | `文選KAGEゴシック EX面` / `Bunsen KAGE Gothic EX Face` | 全 3 面 SIL OFL 1.1、結合 PUP は Face 1 |

従来構成（個別ファイル）のペアも同一モデルに統合する。

* `IPAmj明朝` / `IPAmjMincho` → `Add Character_GJMincho` / `追加文字行政事務標準明朝`

---

## 3. アーキテクチャ設計

```mermaid
flowchart LR
    OTC["OTC ファイル (.otc)<br/>Face 0: 主面 (MJ)<br/>Face 1: 補助面 (GJ)<br/>Face 2: 補助面 (EX)"]
    IDX["OpenTypeIndex<br/>・日英ファミリー名対応<br/>・同一 OTC 由来ペア検出"]
    COMP["CompositeFamily 解決<br/>(静的ペア + OTC 自動検出)"]
    UI["フォント選択 UI (font_list)<br/>・主面のみ表示<br/>・補助面は通常一覧から隠蔽"]
    DOC["文書モデル / 保存<br/>主面名のみ保存<br/>(例: 文選明朝 / 文選ゴシック)"]
    SHP["描画 (Fonts::font)<br/>primary = 主面<br/>fallbacks = [GJ, EX, ...]"]
    VAR["異体字入力 / PUP 表示<br/>(variant_input / variant_pup_fonts)"]

    OTC --> IDX
    IDX --> COMP
    COMP --> UI
    UI --> DOC
    DOC --> SHP
    COMP --> SHP
    COMP --> VAR
```

### 3.1 `.otc` ファイルの第一級サポート

現在コードベース全体のフォント拡張子判定が `ttf | otf | ttc` のみのため、`.otc` がスキャン・セットアップ・ローカル読込から除外される。以下をすべて `ttf | otf | ttc | otc`（および先頭マジック `b"ttcf"`）対応にする。

* `crates/ibis-office-base/src/app_data.rs`（`font_files_in`、`downloaded_item_licenses_in`）
* `crates/ibis-office-render/src/shape_view.rs`（`fonts_of_file`、`add_extra_font_dirs`、`font_files_in`）
* `crates/ibis-office-shell/src/font_setup.rs`（`parse_list_at`）
* `crates/ibis-office-shell/src/font_setup_dialog.rs`（ブラウザの `.ttf,.otf,.ttc,.otc` ファイル選択）

大容量 OTC（72〜118 MB）のメモリ対策（Phase 2 で実装済み）：

* Linux / Web（`CosmicTextSystem` / `fontdb`）および Windows（`DirectWrite` `IDWriteFontSetBuilder1::AddFontFile`）は `ttcf` コレクション内の全 Face をネイティブに認識できるため、`#[cfg(not(target_os = "macos"))]` では `split_collection` をスキップし、`fonts_of_file` から単一の `mmap`（`Cow::Borrowed`）スライスをゼロコピーで直接渡す（`add_fonts_now` / `add_extra_font_dirs` も同様）。
* macOS（`MacTextSystem`）は `CGFont::from_data_provider` が Face 0 のみ対応のため、`#[cfg(target_os = "macos")]` に限定して `split_collection` を維持する（将来 `CTFontManagerCreateFontDescriptorsFromData` へ移行可能）。

### 3.2 複合ファミリー（Composite Family）モデル

「主面（Primary: MJ）→ 補助面（Companions: GJ, EX）」の対応を 2 経路で解決する。

1. **同一 OTC ファイルからの構造的自動検出（`OpenTypeIndex`）**
   * `parse_opentype_faces_named` が 1 つの `ttcf` ファイルから 2 面以上を読み込んだ際、各 Face のファミリー名集合（Name ID 16 / Name ID 1、日英両言語）を照合する。
   * ある Face B の名前が別の Face A の名前に対して既知の補助面サフィックス（` GJ面`、` GJ Face`、` EX面`、` EX Face`）を付けた形に一致する場合、A → B を同一コレクション由来の補助面（GJ を EX より先）として `OpenTypeIndex` に記録する。
   * これにより、将来 `sorane-dev/moji` や自治体カスタムビルドで新しい文選系 OTC が追加されても、コード変更なしで自動的に 1 ファミリーとして束ねられる。
2. **静的ペア定義（分離ファイル・OS インストール環境向け）**
   * 文選明朝 / 文選明朝 画面版 / 文選ゴシック / 文選 KAGE 明朝 / 文選 KAGE ゴシックの各 MJ → GJ（→ EX）ペア、および `IPAmjMincho` / `IPAmj明朝` → `Add Character_GJMincho` / `追加文字行政事務標準明朝` を静的テーブルに持つ。
   * 静的ペアと `OpenTypeIndex` 動的ペアの両方を参照し、現在利用可能な補助面だけを優先順（GJ → EX）で返す。

### 3.3 フォールバック連鎖と書体系統の保証

* **明示指定時にも補助面を付与**：`Fonts::font` で解決された `family` に対応する補助面が存在する場合、既存の `chain_fallbacks` / `mincho_supplement` より**前（最優先）**に補助面を積む。
  * これにより、文書で `文選明朝` を指定したときは `文選明朝 GJ面`、`文選ゴシック` を指定したときは `文選ゴシック GJ面` が優先的に使われ、明朝とゴシックの GJ 字形混在を防ぐ。
  * GJ 面には空白（`U+0020`, `U+00A0`）が含まれるが、主面（MJ）が常に第 1 優先となるため空白のメトリクスや MJ 後方互換 PUP（`U+101000..104295`）・結合 PUP（`U+10022A..1002F3`）が GJ 面に奪われない。
* **未導入書体の代替（`category_stand_in`）**：
  * **明朝系（`CjkFace::Mincho`）**：`文選明朝`（通常版・画面版・KAGE 版）のペア、または `IPAmj + ACGJ` ペアが導入されていれば行政事務標準明朝セットとして優先選択する。
  * **ゴシック系（`CjkFace::Gothic`）**：`文選ゴシック`（通常版・KAGE 版）のペアが導入されていれば行政事務標準ゴシックセットとして選択できるようにする（これまで欠けていたゴシック系での IVS・GJ 描画が可能になる）。
* **日英ファミリー名対応（`SAME_TYPEFACE_NAMES` / `EAST_ASIAN_HINTS`）**：
  * `文選明朝` ⇔ `Bunsen Mincho`、`文選明朝 画面版` ⇔ `Bunsen Mincho Screen`、`文選ゴシック` ⇔ `Bunsen Gothic`、KAGE 版 2 書体を `SAME_TYPEFACE_NAMES` に登録し、`"Bunsen"` を東アジア書体ヒントへ追加する。

### 3.4 UI・文書保存での単一ファミリー表現

* **フォントドロップダウン（`crates/ibis-office-shell/src/font_list.rs`）**：
  * 補助面（`* GJ面` / `* GJ Face` / `* EX面` / `* EX Face`、および主面と同居時の `Add Character_GJMincho` / `追加文字行政事務標準明朝`）は、通常の「システムフォント」一覧から隠蔽する。
  * 既存文書が明示的に補助面名を指定している場合は、「この文書で使用中のフォント」セクションには従来通り表示され、フォント置換で主面へ統一できる。
  * `japanese_font_sort_key` に `文選明朝` / `文選ゴシック` の読み（`ぶんせんみんちょう` / `ぶんせんごしっく`）を追加し、日本語フォント群の五十音順へ自然に配置する。
* **文書フォーマット**：DOCX / XLSX / PPTX / Markdown / JTD には主面名（`文選明朝` 等）のみを保存する。

### 3.5 異体字入力パネル・Excel PUP 表示との統合

* **`crates/ibis-office-shell/src/variant_input.rs`**：
  * `MJ_FAMILIES` / `GJ_FAMILIES` に文選明朝・文選明朝 画面版・文選ゴシック・文選 KAGE 系を追加する。
  * 同一ペア（文選明朝＋文選明朝 GJ 面、文選ゴシック＋文選ゴシック GJ 面、IPAmj＋ACGJ）を優先して選択し、明朝とゴシックの混在を避ける。
* **`crates/ibis-office-xlsx/src/variant_pup_fonts.rs`**：
  * 元のランが複合ファミリー（文選明朝・文選ゴシック等）を指定している場合は、そのラン自身の主面が MJ PUP / 結合 PUP を持つかをまず確認し、欠ける GJ PUP だけ同一複合ファミリーの GJ 面へ振り分ける。

---

## 4. Phase 2（描画基盤対応）と Phase 3（今後の配信・結合検証）

Phase 1 で `sorane-dev/docs` 側の `.otc` 対応・複合ファミリー解決・UI 統合を完了し、Phase 2 で各 OS の描画基盤（`forks/gpui-pre-*`）およびゼロコピー OTC 読込を実装した。

| 対象 | 課題 | 実装状況・対応内容 |
| --- | --- | --- |
| **`gpui-pre-wgpu` (Linux / Web)** | `CosmicTextSystem::resolve_variable_weight` が主面のみに `wght` を適用しており、`user_fallback_chain` 内の可変 GJ 面にウェイトが伝播しない。また `layout_line_no_separators` が同一 `database_id` の可変フォールバックでウェイト不一致を検出しない | **Phase 2 実装・Linux 検証済み**：`resolve_fallback_chain_weight` を追加し、`user_fallback_chain` 内の各可変 Face に要求 `font_weight` を解決・保持。`fallback_attrs` へ各フォールバック固有の `weight` を設定し、`layout_line_no_separators` で `loaded_font.weight != glyph.font_weight && !loaded_font.variations.is_empty()` 時も正しい可変 `FontId` を取得する |
| **`gpui-pre-macos`** | `administrative_fallbacks` が `Add Character_GJMincho` 固定かつ既定ウェイト (400) のまま `clone_with_font_size` しているため、文選 GJ 面が CoreText で `LastResort` になり、太字 (`wght=700`) で GJ 面が細くなる。また `id_for_native_font` が `postscript_name` のみでキー付けしているため可変ウェイト別インスタンスが衝突する | **Phase 2 実装済み（macOS 実機/CI ビルド検証待ち）**：`CTFontCopyCharacterSet` + `CFCharacterSetHasMemberInPlane(set, 16)` で Plane-16 カバレッジを持つフォールバック候補を `Vec<FontKitFont>` として順序保持。`CTFontCopyVariationAxes` / `kCTFontVariationAttribute` (`apply_wght_variation`) で主面・補助面双方の `wght` を同期し、`font_ids_by_varied_postscript`（`(postscript_name, variations)`）と `added_font_data_by_family` で可変インスタンス識別・`font_data` / `font_tables` 解決・二重合成ボールド抑止を行う |
| **`gpui-pre-windows`** | `DirectWriteState::generate_font_fallbacks` が `system_font_collection` のみを参照しており、アプリ内 `add_fonts`（`custom_font_collection`）の GJ 面がフォールバックに乗らない | **Phase 2 実装済み（Windows 実機/CI ビルド検証待ち）**：`generate_font_fallbacks` に `custom_font_collection` を渡し、`custom_font_collection` を優先探索して `builder.AddMapping` の `fontCollection` 引数にカスタムコレクションを渡す。`add_fonts` 後に `font_to_font_id` キャッシュをクリアする |
| **ゼロコピー `.otc` 読込（`shape_view.rs`）** | `fonts_of_file` / `add_fonts_now` / `add_extra_font_dirs` が全 OS で `split_collection` していたため、72〜118 MB の OTC がヒープに展開されていた | **Phase 2 実装・Linux 検証済み**：`split_collection` を `#[cfg(target_os = "macos")]` に限定し、Linux / Windows では `.otc`/`.ttc` を `Cow::Borrowed` の `mmap` でゼロコピー供給、WASM でも分割せず `fontdb` へ直接渡す |
| **PDF 埋め込み・`ToUnicode`（`pdf_vector.rs`）** | Face 0（MJ 面）で cmap format 14 の IVS と共有される Plane-16 MJ 後方互換 PUP（`U+101000..104295`）が `glyph_characters` の PUA ペナルティ対象外だったため、PDF `/ToUnicode` に標準 IVS ではなく私用領域コードポイントが出る恐れがあった。また単一 OTC からの 2 面＋可変 `wght` 埋め込みの結合回帰テストが未整備だった | **実装・Linux 検証済み**：`glyph_characters` の PUA ペナルティへ Plane 15/16（`0xF0000..=0xFFFFD \| 0x100000..=0x10FFFD`）を追加し、IVS が共有 MJ PUP に勝つ一方、PUP 専用グリフ（GJ 面・結合 PUP）は自身のコードポイントを保持する挙動を保証。単一 2 面可変 OTC から Regular/Bold（`/StemV 95.4` / `168.6`）を PDF 出力し、`ibis_pdf` で IVS・結合 PUP・GJ PUP の抽出往復を検証するテストを追加 |
| **Web 版配信・`font-list.txt`（Phase 3 残り）** | 72〜118 MB の OTC を WASM ヒープへ丸ごと展開するとメモリ圧迫が大きい。また MJ (IPA) と GJ (OFL) の 2 ライセンス併記が必要 | `subset-fetch` 向け WOFF2 分割（MJ 基本＋拡張＋GJ ブロック）および配信先 URL 確定後の `docs/font-list.txt` 登録（`checked: false`、両ライセンス同梱）を整備する |

> **Submodule 運用メモ**：`forks/gpui-pre-wgpu`・`forks/gpui-pre-macos`・`forks/gpui-pre-windows` の変更は、それぞれ `sorane-dev/gpui-pre-*` フォーク（`gpui-pre-windows` は未作成のため必要に応じてフォーク作成）へプッシュしたうえで、`.gitmodules` およびサブモジュール参照コミットを更新する。

---

## 5. 検証計画・結果

1. **`.otc` 読み込み・ゼロコピー・インデックス化テスト（通過済み）**
   * `ibis-office-base`：`app_data` のフォント探索とライセンス探索が `.otc` を認識すること。
   * `ibis-office-shell`：`font_setup::parse_list` が `.otc` エントリを受理すること。
   * `ibis-office-render`：2 面（MJ + GJ）および 3 面（MJ + GJ + EX）の合成 `ttcf` コレクションから `parse_opentype_faces_from_slice` および `OpenTypeIndex` が全 Face と複合ファミリー関係（主面→補助面）を自動抽出できること。
   * `ibis-office-render`（`font_file_tests`）：非 macOS で `fonts_of_file` が `.otc` を単一の `Cow::Borrowed` `mmap` スライスとしてゼロコピー返却し、両 Face がパース可能であること。
2. **複合ファミリー解決・フォールバック・可変ウェイト同期テスト（通過済み）**
   * `ibis-office-render`：`文選明朝` 明示指定時に `文選明朝 GJ面` がフォールバック先頭に付くこと（`文選ゴシック` 指定時は `文選ゴシック GJ面` が付き、明朝 GJ が混ざらないこと）。未導入明朝・未導入ゴシック代替および同一 OTC 内カスタム命名の自動グルーピング。
   * `gpui-pre-wgpu`（`tests/variable_otc_fallback.rs`）：単一ゼロコピー OTC から MJ / GJ 両面が読み込まれ、可変主面（`wght` 300 / 400 / 700）および静的太字主面のいずれからでも可変 GJ フォールバックへ `wght` が正確に伝播すること。
3. **PDF 埋め込み・`ToUnicode` テキスト抽出結合テスト（通過済み）**
   * `ibis-office-app`（`pdf_vector::turn_tests::bunsen_otc_dual_face_variable_weight_and_tounicode_pdf_export`）：単一 2 面可変 OTC から Face 0 / Face 1・Regular (`wght=400`) / Bold (`wght=700`) を同一 PDF へ埋め込み、`/StemV 95.4`・`/StemV 168.6` と `ibis_pdf` による IVS (`葛\u{E0100}`)・結合 PUP (`U+10022A`)・GJ PUP (`U+100000`) の正確なテキスト抽出を確認。
4. **UI・PUP・異体字入力テスト（通過済み）**
   * `font_list`：通常のフォント一覧に `文選明朝 GJ面` / `Bunsen Mincho GJ Face` / `文選ゴシック GJ面` / `文選KAGE明朝 EX面` が現れず、主面のみ 1 行で並ぶこと。
   * `variant_pup_fonts`：文選ファミリー指定ランでは自身の主面・GJ 面を優先して分割されること。
5. **macOS / Windows 実機・CI 検証（要実施）**
   * macOS CI：`gpui-pre-macos` のビルドおよび `BunsenMincho-VF.otc` / `BunsenGothic-VF.otc` の通常・太字（`wght=700`）での Plane-16 GJ 字形描画（`LastResort` 回避・二重合成ボールド非発生）と PDF 書き出し確認。
   * Windows CI：`gpui-pre-windows` のビルドおよびアプリ内 `add_fonts` で登録した `.otc` の MJ → GJ フォールバックとウェイト同期確認。
