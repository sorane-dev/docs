# PQC 移行支援のための汎用プリミティブ設計（2層分離モデル）

## 1. 設計方針（Upstream 親和性と民間・行政両立）

`soraneDocs` は特定の組織・省庁の業務方針を本体コードにハードコードせず、**汎用的なデータ処理プリミティブ**を Rust クレート（`ibis-formats`）に実装し、**組織固有の様式・期限・分類基準・プロパティ定義は外部 YAML/JSON プロファイルおよびワークシート／テンプレート**として分離する。

- **プロダクト本体（Policy-Agnostic Primitives）**:
  1. **TLS スキャン正規化・ホスト属性結合**（`testssl.sh` / `sslyze` / `sslscan` → CycloneDX 1.6 CBOM ＋ CSV 結合 ＋ TLS ポスチャ集計 XLSX）
  2. **データ駆動型 CBOM 移行台帳エンジン**（外部 Ledger Profile YAML による列定義・初期期限ルール・アルゴリズム分類表・日英見出し・要約集計）
  3. **汎用 CBOM コンプライアンス検査エンジン**（外部 Compliance Profile YAML による CycloneDX 1.6＋必須 property＋アルゴリズム適合検査と終了コード返却）
  4. **汎用マルチブック KPI 集計エンジン**（フォルダ内 XLSX 台帳群のグループ別集計＋スナップショット差分＋XLSX/CSV 出力）
- **外部プロファイル・テンプレート群（`docs/templates/`）**:
  - 民間向け標準プロファイル（NIST IR 8547 / CNSA 2.0 ベース）およびワークシート
  - 行政参照プロファイル例（DS-5x1 / CA-INV-02 / CRYPTREC 区分・期限ルールの YAML 表現）

## 2. 外部プロファイル仕様（案）

### 2.1 Ledger Profile（`sorane.cbom.ledger.v1`）

```yaml
schema: sorane.cbom.ledger.v1
locale: ja # ja | en
columns:
  - key: system_name
    label_ja: システム名
    label_en: System Name
    carry_forward: true
  - key: critical_system
    label_ja: 重要システム
    label_en: Critical System
    carry_forward: true
  - key: usage
    label_ja: 用途
    label_en: Usage
    default_from_primitive:
      kem: 鍵確立
      key-agreement: 鍵確立
      signature: 署名
      ae: 暗号化
      block-cipher: 暗号化
      hash: ハッシュ
      default: その他
    carry_forward: true
default_target_dates:
  - when: { critical_system: "該当", usage: "鍵確立" }
    value: "2030-12-31"
  - when: { critical_system: "該当", usage: "署名" }
    value: "2031-12-31"
  - when: { critical_system: "該当" }
    value: "2035-12-31"
algorithm_classification:
  # 外部基準（CRYPTREC / NIST / 自社基準）の改定時に YAML のみ更新
  - match_any: ["ML-KEM", "ML-DSA", "SLH-DSA"]
    category: PQC リスト
    migration_tier: Quantum-resistant
  - match_any: ["SHA-1", "MD5", "3DES", "RC4"]
    category: 運用監視
    migration_tier: Immediate
```

### 2.2 Compliance Profile（`sorane.cbom.compliance.v1`）

```yaml
schema: sorane.cbom.compliance.v1
require_cyclonedx_version: "1.6"
required_properties:
  # プロパティ名前空間はプロファイル側で指定（本体に固定しない）
  - namespace: "ca-inv:retention_period"
    description: 扱うデータの秘匿期間
  - namespace: "ca-inv:modifiability"
    description: 変更可能性（外部規定による固定を含む）
  - namespace: "ca-inv:storage_location"
    description: 鍵・証明書の保管場所
flag_algorithms:
  - match_any: ["RSA", "ECDSA", "ECDH", "DH"]
    severity: warning
    message: Quantum-vulnerable classical asymmetric algorithm
  - match_any: ["SHA-1", "MD5", "3DES"]
    severity: error
    message: Deprecated / weak legacy algorithm
```

## 3. 共通要件との整合

- **オフライン完結**: 外部通信を行わず、ローカルファイル入力のみで動作する。
- **秘密資材値の非転記**: 秘密鍵・対称鍵・シークレット値は一切 XLSX/CSV/Markdown に出力しない。
- **決定的出力**: `BTreeMap` / `BTreeSet` ベースのソートにより同一入力から同一出力を生成する。
- **入力サイズ上限**: 各入力 32 MiB 上限を維持する。
- **自動テスト**: 合成フィクスチャのみを用いてユニットテストを実装する。
