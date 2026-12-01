# 建築確認の電子提出・副本アーカイブ検査ワークフロー

建築確認の電子申請（ICBA 電子申請受付システム等）および建築士法第20条に基づく設計図書の電磁的保存において、`soraneDocs` / `ibisOffice` の既存機能を用いて「提出前の品質確認」と「受領した確認済証・副本の長期保存チェック」を行う手順をまとめます。

## 1. 提出前チェック（正本）

| 対象書類 | 推奨形式 | 確認ポイント | 利用する機能 |
| :--- | :--- | :--- | :--- |
| 確認申請書・添付文書類 | PDF（長期保存時は PDF/A-2b/3b） | フォント埋め込み、1ファイルあたりのサイズ上限（例: 100MB 未満）、文字化け・欠落なし | [pdfa.md](pdfa.md)（`--export pdfa-2b` / `pdfa-validate`） |
| 建築工事届（40号様式） | XLSX | 入力規則・結合セルの保持、A4 縦 1 ページ収まり | [building-confirmation-forms-ja.md](building-confirmation-forms-ja.md) |
| 設計図書（CAD 由来図面） | PDF（ベクタ推奨） | 縮尺表記と用紙サイズ（A1/A2/A3）、線種・文字の判読性、レイヤ統合状態 | 純 Rust PDF ビューア・テキスト抽出 |
| 束ね図書（一部機関・実務） | DocuWorks（`.xdw` / `.xbd`） | ページ順・アノテーション・束ね構成の欠落なし | DocuWorks 閲覧対応（`#254`） |

### PDF/A 出力と適合性確認

```sh
# DOCX/XLSX から長期保存向け PDF/A-2b を出力
ibisOffice --export pdfa-2b --out-dir ./submit application.docx

# XMP 宣言プロファイルと適合性の検証
ibisOffice --export pdfa-info ./submit/application.pdf
ibisOffice --export pdfa-validate --pdfa-profile 2b ./submit/application.pdf
```

外部の独立検証器を使う場合は `verapdf --flavour 2b ./submit/application.pdf` を併用します。

## 2. 受領後の副本・確認済証アーカイブ

審査機関から電子交付される「確認済証」および審査済みスタンプ付き「副本 PDF」は、建築士法や JIIMA ガイドライン（設計図書の電磁的記録による作成と保存のガイドライン）に沿って真正性と見読性を維持したまま保管します。

1. **電子署名の検証**: 確認済証・副本 PDF・建築士署名付き図書について、[signature-inspection.md](signature-inspection.md) の手順で署名者・改ざん有無・証明書有効期限・長期署名（PAdES / タイムスタンプ）を確認します。
2. **ファイル束・サイズ点検**: 提出・保管フォルダ一式に対して `archive_check.py` を実行し、許可外の形式、空ファイル、100MB 超過ファイル、PDF/A 宣言の有無を機械的に一覧化します。

```sh
python3 scripts/building-confirmation/archive_check.py ./submit --max-mb 100
```

## 3. CAD 由来 PDF・DocuWorks 取扱い時の注意

- **ラスタスキャン PDF とベクタ PDF**: 紙図面をスキャンした PDF は文字検索や細線の視認性が低下するため、CAD/BIM から直接ベクタ PDF（フォント埋め込み済）として書き出すことを推奨します。
- **DocuWorks（`.xdw` / `.xbd`）**: 電子申請システムによっては PDF のみ受付（`.xdw` 不可）の場合があるため、受領した `.xdw` を `soraneDocs` で内容確認したうえで、提出先要件に合わせて PDF へ統一します。
