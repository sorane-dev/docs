# 建築 CAD・BIM（IFC）連携ロードマップ

国土交通省の「BIM図面審査」（2026年4月開始）および「BIMデータ審査」（2029年春予定）を見据え、CAD・BIM 側のファイル形式に対する `soraneDocs` の対応方針を整理します。

## 1. BIM（IFC: ISO 10303-21 / IFCXML）の位置づけ

BIM図面審査では、BIM ソフトウェアから書き出した申請図書（PDF）に加えて、設計者チェックリスト・適合誓約書および **IFC モデル** を確認申請用 CDE へ提出します。

- **第1段階（メタデータ抽出・申請書類との整合性チェック）**:
  - [ifc_extract.py](../scripts/building-confirmation/ifc_extract.py) のように、IFC STEP ファイルから `IFCBUILDING`、`IFCBUILDINGSTOREY`、`IFCELEMENTQUANTITY`（`GrossFloorArea` 等）、`IFCPROPERTYSET` を抽出する。
  - 抽出した階数・延べ面積・建築面積・構造等を共通物件データ（`building.schema.json`）と突合し、確認申請書（DOCX）や建築工事届（XLSX）との転記不整合を提出前に自動検出する。
- **第2段階（2029年 BIMデータ審査に向けた拡張）**:
  - `IFC4` / `IFC4.3` の空間構成・建具・防火区画属性の表形式インスペクタ（XLSX/SQLite テーブルへの展開と検証ルール適用）。
  - 軽量 2D 平面/立面プレビュー（SVG 投影）の検討。

```sh
python3 scripts/building-confirmation/ifc_extract.py \
  test/fixtures/building-confirmation/sample-building.ifc
```

## 2. 建築 CAD 形式（SXF / DXF / JWW）の評価方針

日本の建築設計および自治体の作成例では、PDF に加えて SXF（`.p21` / `.sfc`）、DXF、JWW（Jw_cad）が流通しています。

| 形式 | 特徴・利用実態 | `soraneDocs` での推奨方針 |
| :--- | :--- | :--- |
| **CAD 由来 PDF** | 審査機関への公式提出形式 | **最優先（既対応）**。純 Rust PDF ビューア・PDF/A 検証・署名検査で対応。 |
| **DXF** | テキストベースの 2D/3D CAD 交換形式 | **図面枠メタデータ・文字抽出**（図面番号・縮尺・面積表テキストの抽出）を優先評価。 |
| **SXF（`.sfc` / `.p21`）** | 公共建築・国交省 CAD 製図基準 | STEP/テキスト構造のため DXF と同様に図面属性抽出の対象候補。 |
| **JWW** | 日本の住宅・木造設計で普及する独自バイナリ | 仕様・フォント描画の再現コストが高いため、JWW 側で PDF 書き出しを行い、PDF/A 検査へ接続する運用を推奨。 |
