# e-Tax（`.xtx`）ローカル生成・控除証明書連携・JPKI 署名アーキテクチャ設計書

## 1. 背景とスコープ

国税電子申告・納税システム（e-Tax）は、受付システムへの直接 API 送信に事前の API 認証情報申請・秘密保持契約等を要する一方、申告・申請データ形式（`.xtx`）自体は標準的な XML + XML-DSig であり、公式の **e-Tax ソフト（WEB 版）** が「外部作成した `.xtx` ファイルの読み込み・送信」を標準サポートしている。

そのため `sorane-etax` は **受付システムへの直接送信を行わず**、以下のローカル完結ワークフローに特化する（upstream との差分を最小限に抑えるため独立クレート `crates/sorane-etax` として分離）。

1. **控除証明書 XML 解析**（`TEG800` 生命保険料 / `TEG810` 地震保険料 / `TEG700` 寄附金）
2. **VC クレーム・申告書フォーム連携**（`sorane-egov-filing` の `DynamicFormSchema` / `iso_to_wareki` / XSD パーサを再利用）
3. **`.xtx` `<DATA>` エンベロープ生成 & JPKI XML-DSig 署名**（`<IT>` / `<CATALOG>` / `<CONTENTS>` 構築 + Pure-Rust XML-DSig 署名）
4. **既存 `ibis_formats::etax` との連携**（SVG 様式プレビュー・Markdown サマリ出力、および e-Tax ソフト WEB 版へのハンドオフ）

---

## 2. `.xtx` `<DATA>` パッケージ構造

```xml
<?xml version="1.0" encoding="UTF-8"?>
<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku"
      xmlns:gen="http://xml.e-tax.nta.go.jp/XSD/general">
  <IT Id="IT">
    <NOZEISHA_ID>1234567890123456</NOZEISHA_ID>
    <NOZEISHA_NM>空音 太郎</NOZEISHA_NM>
    <NOZEISHA_ADR>東京都千代田区1-1-1</NOZEISHA_ADR>
    <TEISYUTSU_DAY><gen:era>5</gen:era><gen:yy>08</gen:yy><gen:mm>12</gen:mm><gen:dd>11</gen:dd></TEISYUTSU_DAY>
    <ZEIMUSHO zeimusho_CD="01101">麹町</ZEIMUSHO>
  </IT>
  <CATALOG Id="CATALOG">
    <RDF:RDF xmlns:RDF="http://www.w3.org/1999/02/22-rdf-syntax-ns#">...</RDF:RDF>
  </CATALOG>
  <CONTENTS Id="CONTENTS">
    <!-- 申告様式 XML（KOA110 等）および添付控除証明書 XML（TEG800 等） -->
  </CONTENTS>
  <Signature xmlns="http://www.w3.org/2000/09/xmldsig#">...</Signature>
</DATA>
```

---

## 3. 既存クレートとの役割分担

| クレート | 役割 |
| :--- | :--- |
| `crates/ibis-formats` (`etax.rs`) | `.etax` / `.xtx` 判定、Markdown / SVG プレビュー（upstream 既存資産） |
| `crates/sorane-egov-filing` | Pure-Rust XML-DSig (`XmlSigner`)、和暦変換 (`iso_to_wareki`)、XSD・動的フォーム IR |
| `crates/sorane-etax` | `.xtx` `<DATA>`/`<IT>`/`<CATALOG>`/`<CONTENTS>` 構築、控除証明書 XML 集計（`TEG800`/`TEG810`/`TEG700`）、確定申告様式（`KOA110`/`SHZ010`/`HOZ600`）生成、署名付き `.xtx` 出力 |

---

## 4. 実装済みの CLI / MCP 導線

- **`sorane-card` CLI**（`crates/ibis-office-shell/src/egov_filing_cli.rs`）:
  - `sorane-card etax-deduction CERT.xml [CERT2.xml ...]`: 控除証明書の解析・合算
  - `sorane-card etax-build MANIFEST.json OUTPUT.xtx [--sign [READER]]`: `.xtx` 生成・JPKI XML-DSig 署名
- **`ibis-doc-service` MCP ツール**（`crates/ibis-doc-service/src/tools_security/egov_filing.rs`）:
  - `app_inspect_etax_deduction`: 控除証明書 XML 解析・合算
  - `app_build_etax_xtx`: `.xtx` `<DATA>` XML 生成
