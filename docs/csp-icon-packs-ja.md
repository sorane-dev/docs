# CSP 公式 SVG アイコンパックの使い方（```` ```arch ```` / ```` ```c4 ````）

soraneDocs の YAML 宣言型アーキテクチャ図（```` ```arch ```` / ```` ```c4 ````）では、ノードの `icon:` フィールドに **`<provider>:<service>`** 形式でクラウド事業者（CSP）のサービスを指定できます。

```yaml
```arch
title: Multi-Cloud Edge-to-Core Document Pipeline
direction: lr # lr（左→右）または tb（上→下）
zones:
  - id: edge
    label: Edge / Client
    color: orange
    nodes:
      - { id: web, label: Web App, sub: WebGPU + WASM, icon: browser }
      - { id: worker, label: API Worker, sub: Cloudflare Workers, icon: cf:workers }
  - id: compute
    label: Cloud Compute
    color: blue
    nodes:
      - { id: fn, label: Render Function, sub: AWS Lambda, icon: aws:lambda }
      - { id: k8s, label: Batch Cluster, sub: Kubernetes Pod, icon: k8s:pod }
  - id: data
    label: Analytics & Storage
    color: green
    nodes:
      - { id: s3, label: Artifact Store, sub: AWS S3, icon: aws:s3 }
      - { id: bq, label: Telemetry DW, sub: BigQuery, icon: gcp:bigquery }
edges:
  - web <-> worker: HTTPS      # 双方向実線矢印
  - worker -> fn: gRPC         # 単方向実線矢印
  - worker --> k8s: Queue      # 非同期の破線矢印
  - fn -> s3: PutObject
  - k8s --> bq: Stream
```
```

## ライセンスと設計方針

各クラウド事業者の公式アイコン（AWS Architecture Icons、Google Cloud Architecture Icons、Azure Architecture Icons、Cloudflare Brand Assets、CNCF / Kubernetes Icons 等）には独自の商標・利用規約があるため、soraneDocs の OSS リポジトリ本体には同梱していません。

- **既定動作（オフライン／パック未配置時）**: 各 CSP のブランドカラーを用いたネイティブ図形バッジ（`[AWS]` / `[GCP]` / `[AZ]` / `[OCI]` / `[SAKURA]` / `[CF]` / `[K8S]` 等）で描画します。
- **公式 SVG パック配置時**: Markdown / YAML の記述を 1 文字も変えずに、ノード左側の専用スロットへ公式 SVG アイコンを自動埋め込みします（PowerPoint 上でもベクタ画像＋編集可能テキストとしてそのまま編集可能）。

## 配置ディレクトリと探索順

Markdown ファイルと同じディレクトリ（`base_dir`）およびシステムデザインシステムディレクトリから、以下の順で `.svg` を探索します：

1. `<base_dir>/.sorane/icons/<provider>/<service>.svg`（推奨）
2. `<base_dir>/.sorane/icons/<provider>_<service>.svg` / `<provider>-<service>.svg`
3. `<base_dir>/icons/<provider>/<service>.svg`
4. `<system_design_systems_dir>/icons/<provider>/<service>.svg`

汎用アイコン（プロバイダ接頭辞なし、例: `icon: db`）は `<dir>/<service>.svg` を探索します。

### 配置例

```text
my-design-vault/
├── .gitignore                 # .sorane/icons/ を無視すると商標アセットの誤コミットを防止できます
├── .sorane/
│   └── icons/
│       ├── aws/
│       │   ├── lambda.svg
│       │   └── s3.svg
│       ├── gcp/
│       │   └── bigquery.svg
│       ├── azure/
│       │   └── functions.svg
│       ├── oci/
│       │   └── vcn.svg
│       ├── sakura/
│       │   └── cloud-server.svg
│       ├── cf/
│       │   └── workers.svg
│       └── k8s/
│           └── pod.svg
└── docs/
    └── architecture-review.md
```

## 公式アイコンパックの入手先

各事業者の利用規約を確認のうえ、公式配布ページから SVG を取得して上記ディレクトリへ配置してください：

- **AWS**: AWS Architecture Icons（`https://aws.amazon.com/architecture/icons/`）
- **Google Cloud**: Google Cloud Architecture Diagramming Tool / Official Icons（`https://cloud.google.com/icons`）
- **Microsoft Azure**: Azure Architecture Icons（`https://learn.microsoft.com/azure/architecture/icons/`）
- **Oracle Cloud Infrastructure (OCI)**: OCI Architecture Diagram Toolkit / Icons（`https://docs.oracle.com/iaas/Content/General/Reference/graphicsforarchitecture.htm`）
- **さくらインターネット**: さくらのクラウド 公式アイコン素材（`https://cloud.sakura.ad.jp/` / 開発者向けアセット）
- **Cloudflare**: Cloudflare Brand / Developer Icons（`https://www.cloudflare.com/press-kit/`）
- **CNCF / Kubernetes**: CNCF Artwork（`https://github.com/cncf/artwork`）

## セキュリティ制約

- `provider` / `service` 名は ASCII 英数字・`-`・`_` のみ（最大 64 文字）に制限し、`..` 等のパストラバーサルを拒否します。
- 1 ファイルあたり 512 KiB 以下かつ `<svg` を含むファイルのみ読み込みます。
- パックに存在しないアイコンはエラーにせず、既定のカラーバッジへ安全にフォールバックします。
