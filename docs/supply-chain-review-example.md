# Linux AppImage の SBOM・CBOM レビュー

同じ配布形式の CI 成果物を2版選び、依存関係と暗号資産の差分を ibisOffice で確認する。
実例では [旧版の CI](https://github.com/sorane-dev/docs/actions/runs/45313339537) と
[新版の CI](https://github.com/sorane-dev/docs/actions/runs/45341383033) を使った。
CI 成果物には保存期限があるため、期限後は取得可能な別の2版を選ぶ。

```sh
gh run download 45313339537 -R sorane-dev/docs -n desktop-ci-linux-x64 -D before
gh run download 45341383033 -R sorane-dev/docs -n desktop-ci-linux-x64 -D after
(cd before && shasum -a 256 -c SHA256SUMS)
(cd after && shasum -a 256 -c SHA256SUMS)

# OSV-Scanner v2.7.1。検出ありの終了コード 1 も許容する。
for release in before after; do
  rc=0
  osv-scanner scan source --format json -L "$release/linux-x64-appimage.sbom.cdx.json" \
    >"$release/osv.json" || rc=$?
  [ "$rc" -le 1 ] || exit "$rc"
  jq -e '.results | type == "array"' "$release/osv.json" >/dev/null || exit 1
done

ibisOffice --export sbom-review \
  --old-sbom before/linux-x64-appimage.sbom.cdx.json --old-scan before/osv.json \
  --new-sbom after/linux-x64-appimage.sbom.cdx.json --new-scan after/osv.json \
  --out-file dependency-review.xlsx
ibisOffice --export cbom-compare \
  --old-sbom before/linux-x64-appimage.cbom.cdx.json \
  --new-sbom after/linux-x64-appimage.cbom.cdx.json --out-file crypto-changes.xlsx
```

署名付きの版を入手した場合は、[フォークの運用手順](fork-workflow.md)に沿って
AppImage の署名付きビルド来歴も検証する。スキャン時点のアドバイザリと判断を再現
できるよう、両版の BOM、OSV JSON、スキャン日時とツールのバージョンを保存する。

`dependency-review.xlsx` の `Findings` に担当者、期限、判断、判断理由、証拠を
記入して保存する。次の OSV JSON を「ファイル → 脆弱性レビューを更新…」で読み込むと、
エコシステム、パッケージ、OSV ID が一致した行の記入内容を引き継いだ新しいブックが開く。
別名で保存して、記入内容と再確認フラグを確認する。

2026-11-24 の比較では、両版でスキャナーが認識した PURL 付きパッケージは772件ずつで、
31件のパッケージ・バージョン・アドバイザリの組み合わせが15パッケージで一致した。
新版では AppImage の同梱ファイル201件と直接 ELF 依存名9件が目録に加わり、
暗号資産の記載は3件から17件に増えた。BOM に初めて現れた項目を読む際は、
生成時の収集範囲と実際の製品変更をそれぞれ確認する。

このスキャンで確認できる範囲は、OSV が照合できたパッケージとバージョン。
OS パッケージや共有ライブラリのアドバイザリには別途識別情報が必要で、
検出を評価する際は、該当コードへの到達性と配布形態を確認する。

## デスクトップ更新の暗号境界

デスクトップ CBOM は、対象の Cargo グラフに更新機能が含まれる場合に、更新マニフェストの
Ed25519 検証とダウンロードファイルの SHA-256 照合を記録する。
HTTPS 取得は実行環境の `curl` に委譲するため、TLS バックエンド、交渉された
プロトコル、証明書ストアは実行環境で確認する。自動更新の有効化条件は
[デスクトップ更新の手順](sorane-desktop-updates.md)を参照。

## 対象プラットフォームと CI の検証

| 対象 | 照合する CI 成果物 | 同梱物の検証 |
| --- | --- | --- |
| Linux x64 | AppImage | 展開したファイルと直接 ELF 依存名を収集し、別ランナーで AppImage のハッシュと署名付き来歴を検証 |
| macOS arm64 | `soraneDocs.app` の ZIP | 実行ファイルと更新ヘルパーを含む ZIP の全ファイルとシンボリックリンクを照合 |
| Windows x64 | ibisOffice の ZIP | 実行ファイルと更新ヘルパーを含む ZIP の全ファイルを照合 |
| iOS arm64 | デバイス向け `IbisOffice.app` の ZIP | 実行ファイルと `Info.plist` を含む ZIP の全ファイルを照合 |
| Android arm64 | APK | マニフェスト、DEX、arm64 共有ライブラリを含む APK の全ファイルを照合 |
| WASM | リリースビルドの `www/pkg` の ZIP | エディター、HEIC モジュール、生成された JS を収集し、マニフェストに沿ってエディターの全チャンクと再結合結果を照合 |

いずれも CI 成果物を別ランナーにダウンロードし、CycloneDX 1.6 のスキーマ、
参照整合性、ソースコミット、パッケージの SHA-256 を確認する。
ZIP と APK では格納された各ファイルの SHA-256 とシンボリックリンクのリンク先も
両 BOM と突き合わせる。Windows・macOS は同梱 ibisOffice で両 BOM を XLSX に変換して確認する。
WASM の成果物はブラウザー向けモジュールと JS の CI リリースビルドで、Worker や配信サイト全体の
インベントリは別途必要になる。ZIP／APK のネイティブライブラリの実行時解決先も別途確認する。

macOS の CI 成果物はアドホック署名、Windows は未署名。
モバイルの成果物は CI ビルドであり、ストアの配信物と照合する場合はその配信物を入力とする。

## 公開ファイルとの照合

Flatpak は、公開先から取得したバンドルと同じビルドの SBOM／CBOM を同じ
ディレクトリに置いて照合する。Linux 側に Flatpak と OSTree が必要。
検証コマンドは一時 OSTree リポジトリにバンドルを取り込み、アプリを実行せずに
アーキテクチャ、宣言されたランタイム、収録ファイルを確認する。ランタイム自体の
構成とバージョン解決は別途確認する。

```sh
python3 -m pip install 'jsonschema==4.23.0'
python3 scripts/verify-build-boms.py flatpak-x64 downloaded-x64 "$source_sha"
python3 scripts/verify-build-boms.py flatpak-arm64 downloaded-arm64 "$source_sha"
```

Web は、公開したビルドの CI ZIP と両 BOM を入力とし、実際に配信される
`pkg/` のファイルを再取得して全 SHA-256 を照合する。

```sh
python3 scripts/verify-build-boms.py wasm downloaded-web "$source_sha" \
  --public-web-base https://docs.sorane.dev
```

2026-11-24 に [上流 v0.8.9](https://github.com/ibisjp/ibis-office/releases/tag/v0.8.9)
から公開 Flatpak 2種を取得し、添付の SHA-256 と照合して OSTree へ展開した。
両方とも `org.freedesktop.Platform//24.08` を宣言し、アプリの同梱物は各20件だった。
この Release に BOM は添付されていない。
[フォークの Flatpak CI](https://github.com/sorane-dev/docs/actions/runs/45345837385)
にも同じバージョン名の成果物があるため、照合にはバージョン名と併せて
ハッシュとソースコミットを使用する。

本番 Web のマニフェストに載っている4チャンクと Brotli 版を取得し、いずれからも
SHA-256 `5b449e836986a3fec7ce3b5be40361fb94188947dd14f625e649167144b8ed62`
の WASM を復元できた。上流 v0.8.9 の Web ZIP と既存フォーク CI の WASM は
どちらも異なる SHA-256 だった。公開検証を通すには、実際にデプロイしたビルドの
ZIP と BOM を成果物として保存し、デプロイ後の照合入力に渡す。

### デプロイする Web ビルドの BOM を保存する

配信に使うビルドを実行するときに、`IBIS_WEB_BOM_DIR` で新規ディレクトリを
指定する。ビルド直後の `www/pkg/` を ZIP に保存し、その ZIP の SBOM／CBOM、
ソース情報、チェックサムを同じ場所に書き出す。Web CI も同じ処理を使う。

```sh
IBIS_WEB_BOM_DIR=target/web-deployment-bom scripts/build-web.sh --release
```

このビルドの `www/` を配信し、配信後に保存済みの記録を使って照合する。

```sh
evidence=target/web-deployment-bom
source_sha=$(jq -r .source_sha "$evidence/build-info.json")
(cd "$evidence" && shasum -a 256 -c SHA256SUMS)
python3 scripts/verify-build-boms.py wasm "$evidence" "$source_sha" \
  --public-web-base https://docs.sorane.dev
python3 scripts/verify-build-boms.py wasm "$evidence" "$source_sha" \
  --public-web-base https://docs.sorane.dev
```

## 暗号危殆化（PQC 移行）レビュー台帳・実物突合・横断検索

CBOM に対する NIST IR 8547 / CNSA 2.0 / CRYPTREC 基準のオフライン分類・HNDL（Harvest Now, Decrypt Later）優先度判定・版間引き継ぎレビュー台帳、および実物 PKI ファイル（X.509 / MTC / CAdES / PEM / Sigstore 等）との突き合わせを CLI・デスクトップ UI から実行できる。

```sh
# 1. PQC 移行リスク分類・HNDL 優先度付きレビュー台帳 XLSX を生成
ibisOffice --export cbom-migration after/linux-x64-appimage.cbom.cdx.json \
  --out-file crypto-migration-ledger.xlsx

# 2. 実物 PKI ファイルから CycloneDX 1.6 CBOM ドラフト JSON を生成
ibisOffice --export cbom-draft server-cert.cer \
  --out-file observed-draft.cdx.json

# 3. 申告 CBOM と実物 PKI ファイルの乖離チェック XLSX を生成
ibisOffice --export cbom-reconcile \
  --old-sbom after/linux-x64-appimage.cbom.cdx.json server-cert.cer \
  --out-file crypto-reconcile.xlsx

# 4. 複数ビルドの CBOM を横断して量子危殆化・PQC 資産を SQLite 集計
cargo run --locked -p ibis-formats --example sbom_build_search -- \
  --crypto quantum-vulnerable cross-build-crypto.xlsx \
  before/linux-x64-appimage.cbom.cdx.json after/linux-x64-appimage.cbom.cdx.json
```

デスクトップ版では、CBOM を開いた状態の **ファイル** メニューから「PQC移行レビュー台帳を作成…」「実物PKIファイルと乖離チェック…」を実行でき、担当者や移行方針を記入した台帳は「CBOM移行台帳を新版で更新…」で次版 CBOM へ引き継げる。

## SARIF / OpenVEX / CSAF 2.0 / 静的トリアージ連携

```sh
# 1. SARIF v2.1.0 スキャン結果から版間引き継ぎ可能なレビュー台帳 XLSX を生成
ibisOffice --export sarif-review scan.sarif --out-file sarif-review.xlsx

# 2. レビュー済み SBOM/OSV 台帳 XLSX から OpenVEX v0.2.0 JSON を書き出し
ibisOffice --export openvex reviewed-findings.xlsx --out-file vex.openvex.json

# 3. 不審な OOXML / CSV / PDF を開く前に静的トリアージ（JSON / Markdown）
ibisOffice --export static-triage untrusted.docx --out-file triage.md
```

MCP ツールからは `app_export_sarif_review`・`app_refresh_sarif_review`・`app_export_openvex`・`app_get_static_triage` を利用でき、ライブラリ層では SPDX 2.3 / 3.0 JSON-LD 正規化および OASIS CSAF 2.0 アドバイザリの Markdown / XLSX 変換にも対応している。

### PQC 移行支援・サプライチェーンリスク監査 API（`ibis_formats::sbom_review`）

移行レビュー台帳の更新は、旧台帳と新しい CBOM の「同じ資産」に同じ `bom-ref` が付くことが前提です。参照がない資産も新規台帳では評価できますが、行順から参照は作りません。参照が欠ける場合や旧台帳の `unreferenced-N` が仮参照か区別できない場合は、自動更新を止めます。元の台帳を保存し、安定した参照を持つ CBOM で台帳を作り直して、必要なレビュー内容を目視で引き継いでください。

- **PQC 移行支援**: `analyze_crypto_dependency_paths` / `crypto_agility_xlsx`（CBOM × SBOM 依存パス＆鍵長・署名サイズ影響分析）、`audit_signed_documents_xlsx`（PDF / OOXML / CMS の PQC 再署名監査台帳）、`cbom_from_tls_scan`（`testssl.sh` JSON / `sslscan` XML → CycloneDX 1.6 CBOM）、`pqc_milestone_progress_markdown`（NIST IR 8547 / CNSA 2.0 達成率レポート）。
- **サプライチェーンリスク監査**: `audit_slsa_provenance` / `slsa_audit_xlsx`（in-toto / Sigstore 来歴 × SBOM × 成果物ダイジェスト監査）、`diff_lockfiles_markdown`（`Cargo.lock` / `package-lock.json` 差分＋タイポスクワット検知）、`audit_github_workflow_sarif`（GitHub Actions 静的セキュリティ監査 → SARIF v2.1.0）、`triage_license_and_export_xlsx`（ライセンス＆暗号輸出規制トリアージ XLSX）。
