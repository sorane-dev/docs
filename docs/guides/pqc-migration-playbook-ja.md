# PQC 移行ワークシート＆プレイブック（民間・行政共通）

`soraneDocs` は特定の組織・省庁の業務ルールを本体コードに固定せず、**汎用プリミティブ（TLS 正規化・台帳エンジン・CBOM 検査・複数台帳集計）** と **外部 YAML プロファイル／CSV テンプレート** の組み合わせで PQC 移行を支援します。

## 1. 事前準備（テンプレートの選択）

用途に合わせて `docs/templates/` の YAML をコピーして編集してください（組織方針・基準改定時も YAML の差し替えだけで追随できます）。

| 用途 | 民間・汎用 NIST 向け | 行政・DS-5x1 / CRYPTREC 参照例 |
| --- | --- | --- |
| 移行計画台帳プロファイル | [pqc-ledger-nist.yaml](../templates/pqc-ledger-nist.yaml) | [pqc-ledger-ds5x1-example.yaml](../templates/pqc-ledger-ds5x1-example.yaml) |
| CBOM 受入れ検査プロファイル | [pqc-compliance-nist.yaml](../templates/pqc-compliance-nist.yaml) | [pqc-compliance-ds5x1-example.yaml](../templates/pqc-compliance-ds5x1-example.yaml) |
| TLS ホスト台帳テンプレート | [tls-hosts-template.csv](../templates/tls-hosts-template.csv) | 同左 |

---

## 2. ステップ別ワークフロー

### Step 1: TLS 走査結果の取り込みと観測 CBOM 化
`sslyze` JSON・`testssl.sh` JSON・`sslscan` XML を CycloneDX 1.6 CBOM および TLS ポスチャ集計 XLSX へ変換します（`0x11EC` `X25519MLKEM768` 等のハイブリッド鍵交換も自動識別）。

```sh
# ホスト台帳 CSV（host,system_name,owner,group）を結合して観測 CBOM JSON を生成
ibisOffice --export tls-cbom sslyze-result.json --hosts-csv tls-hosts-template.csv --out-file observed-tls.cdx.json

# TLS 1.1 以前・TLS 1.3 非対応・ハイブリッド PQC 対応の集計 XLSX を生成
ibisOffice --export tls-cbom sslyze-result.json --hosts-csv tls-hosts-template.csv --out-file tls-posture.xlsx
```

観測 CBOM と宣言 CBOM の乖離確認には `--export cbom-reconcile` を使用します。

### Step 2: 暗号移行計画（初版）の作成と版間引き継ぎ
CBOM と外部 Ledger Profile YAML から移行計画 XLSX を作成します。担当者・目標期限・外部規定固定・例外候補などをブック上で編集し、次版 CBOM 更新時は `BOM reference` をキーに引き継ぎます。

```sh
ibisOffice --export cbom-plan app.cbom.cdx.json --profile docs/templates/pqc-ledger-ds5x1-example.yaml --out-file pqc-migration-plan.xlsx
```

既存ブックの版間更新は MCP ツール `app_refresh_pqc_plan` を利用できます。

### Step 3: CBOM 受入れ・納品前自己検査（CI ゲート）
Compliance Profile YAML に対して CycloneDX 1.6・パラメーター有無・必須プロパティ・禁止/要注意アルゴリズムを検査します（`--old-sbom` で前回納品 CBOM を渡すと `CBOM Diff` シートも同時出力）。不合格時は終了コード非ゼロを返すため、ベンダー CI の自己検査にそのまま組み込めます。

```sh
ibisOffice --export cbom-check delivered.cbom.cdx.json --profile docs/templates/pqc-compliance-ds5x1-example.yaml --old-sbom prev.cbom.cdx.json --out-file acceptance-report.xlsx
```

### Step 4: 複数システムの横断集計・サプライチェーン監査
システムごとの計画ブック（`.xlsx`）をフォルダ単位で一括集計し、量子脆弱残数・HNDL High・期限超過・例外候補数を XLSX / CSV で出力します。

```sh
# フォルダ内台帳の一括集計（XLSX / CSV）
ibisOffice --export cbom-rollup ./ledgers --out-file pqc-rollup.xlsx

# 補助：CBOM×SBOM 依存パス・GHA ワークフロー監査・ロックファイル差分・SLSA 来歴監査
ibisOffice --export cbom-agility --old-sbom sbom.cdx.json cbom.cdx.json --out-file agility.xlsx
ibisOffice --export gha-audit .github/workflows/ci.yml --out-file gha.sarif
ibisOffice --export lock-diff --old-sbom old/Cargo.lock Cargo.lock --out-file lock-diff.md
ibisOffice --export slsa-audit provenance.intoto.jsonl --out-file slsa-audit.xlsx
```

### Step 5: 設定ファイル棚卸し・署名・共有前点検・OSPO 事務支援
TLS 走査以外の設定ファイル棚卸し、証明書期限アラート、署名文書監査、CBOM の Ed25519 SSHSIG 署名・検証、外部共有前サニタイズ点検、および OSPO 向けレポート出力もオフラインで実行できます。

```sh
# 暗号設定ファイル（sshd_config / nginx.conf / openssl.cnf）の CBOM 化
ibisOffice --export config-cbom /etc/ssh/sshd_config --out-file sshd.cbom.cdx.json

# マイルストーン進捗・証明書有効期限アラート・署名済み文書の PQC 再署名監査
ibisOffice --export pqc-milestone cbom.cdx.json --out-file pqc-milestone.md
ibisOffice --export cert-expiry cbom.cdx.json --out-file cert-expiry.xlsx
ibisOffice --export signed-doc-audit ./signed-pdfs --out-file signed-doc-audit.xlsx

# CBOM の Ed25519 SSHSIG 署名・検証、および外部共有前サニタイズチェックリスト
ibisOffice --export cbom-sign cbom.cdx.json --profile ed25519.seed --out-file cbom.cdx.json.sig
ibisOffice --export cbom-verify cbom.cdx.json --profile cbom.cdx.json.sig --old-sbom allowed_signers
ibisOffice --export preshare-sanitize plan.xlsx --out-file preshare-checklist.md

# OSPO 事務支援（帰属表示・OSS 受入れレビュー・ライセンス仕分け・例外申請ドラフト）
ibisOffice --export third-party-notices sbom.cdx.json --out-file THIRD-PARTY-NOTICES.md
ibisOffice --export oss-intake --old-sbom old/Cargo.lock --new-sbom Cargo.lock sbom.cdx.json --out-file oss-intake.xlsx
ibisOffice --export license-triage sbom.cdx.json --out-file license-triage.xlsx
ibisOffice --export pqc-exceptions plan.xlsx --out-file pqc-exceptions.md
```
