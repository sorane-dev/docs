# Apple 配布・TestFlight パイプライン（Mac App Store 版は廃止）

> [!NOTE]
> **Mac App Store（MAS）版は廃止しました。** macOS デスクトップ版は、App Sandbox 制約なしでフル機能（MCP サーバー・CLI・Vault 横断・Passkey PRF 等）を提供するため、Developer ID 署名＋Apple 公証による**直接配布**へ一本化しています。手順は [fork-workflow.md の「macOS 直接配布」](fork-workflow.md#macos-直接配布) を参照してください。

---

## 1. 現行の Apple ビルド・配布構成

- **macOS デスクトップ（直接配布）**: [desktop-ci.yml](../.github/workflows/desktop-ci.yml) + [bundle-macos.sh](../scripts/bundle-macos.sh)
  - GitHub Actions の GA ランナー **`macos-26`**（Xcode 26）上でビルド・Developer ID 署名・Apple 公証・ZIP 検証を行います。
- **iOS / iPadOS（App Store / TestFlight）**: [ios-release.yml](../.github/workflows/ios-release.yml) + [build-ios.sh](../scripts/build-ios.sh)
  - App Store Connect の現行 SDK 要件（2026年4月28日以降 **Xcode 26 / iOS 26 SDK 以上**）に合わせ、既定で GA ランナー **`macos-26`** を使用します。
  - **2027年4月以降**は Apple が **Xcode 27 / iOS 27 SDK 以上**（および最小対応 iOS 15 以上・`UIScene` ライフサイクル）を必須化するため、手動実行の `runner` 入力から `xcode-27` も選択可能です。

---

## 2. iOS App Store 向け GitHub Actions Secrets

リポジトリの **Settings → Secrets and variables → Actions** に以下を登録します（`MAS_APP_CERT_*` は既存の Apple Distribution 証明書シークレットをそのまま流用します）。

| Secret 名 | 内容 | 取得方法 |
| :--- | :--- | :--- |
| `MAS_APP_CERT_P12_BASE64` | **Apple Distribution** 証明書の `.p12` を base64 化した文字列 | `base64 -i apple-dist.p12 \| pbcopy` |
| `MAS_APP_CERT_PASSWORD` | 上記 `.p12` のエクスポートパスワード | |
| `IOS_PROVISIONING_PROFILE_BASE64` | `dev.sorane.docs` 用の iOS App Store Provisioning Profile（`.mobileprovision`）を base64 化した文字列 | `base64 -i Docs.mobileprovision \| pbcopy` |
| `ASC_API_KEY_ID` | App Store Connect API Key ID | App Store Connect → ユーザーとアクセス → 統合 |
| `ASC_API_ISSUER_ID` | App Store Connect Issuer ID（UUID） | 同上 |
| `ASC_API_KEY_P8_BASE64` | ダウンロードした `AuthKey_*.p8` を base64 化した文字列 | `base64 -i AuthKey_XXXX.p8 \| pbcopy` |

---

## 3. TestFlight の自動更新と配信確認（iOS / iPadOS）

`sorane` にネイティブアプリのソース、依存関係、バージョン、`scripts/build-ios.sh` または [iOS App Store CI](../.github/workflows/ios-release.yml) を push すると、署名と App Store Connect へのアップロードまで自動実行します。更新が重なった場合は、実行中のビルドを完了させ、待機中のものは最新の更新にまとめます。ビルド番号には各ワークフローの実行番号を使います。

アップロード後、CI は App Store Connect API で同じプラットフォーム、バージョン、ビルド番号を照合します。GitHub Actions の実行サマリーに内部・外部テストの状態と有効期限が表示されます。処理エラーや輸出コンプライアンスの回答待ちはジョブの失敗として表示します。Apple 側の処理が20分を超えた場合は、[TestFlight status](../.github/workflows/testflight-status.yml) を手動実行すると、再アップロードせずに iOS の有効期限内のビルドを確認できます。

内部テスターに新しいビルドを自動で届けるには、App Store Connect の内部テストグループに対象者を追加し、自動配信を有効にします。`IN_BETA_TESTING` はその区分でテスト中、`READY_FOR_BETA_TESTING` はテストを開始できる状態です。外部テストには外部グループへの追加と、必要に応じて TestFlight App Review が必要です。[Apple のビルド状態一覧](https://developer.apple.com/help/app-store-connect/reference/app-uploads/app-build-statuses/)

### 輸出コンプライアンスの回答を次回以降のビルドに反映する

既存のビルドで `MISSING_EXPORT_COMPLIANCE` と表示された場合は、App Store Connect の TestFlight で該当ビルドを開き、暗号化に関する質問に回答するか、Apple の承認済み書類を関連付けます。[Apple の手順](https://developer.apple.com/help/app-store-connect/test-a-beta-version/provide-export-compliance-information-for-beta-builds/)

今後のビルドには、配信者が確認した回答を GitHub Actions のリポジトリ設定から反映できます。

| プラットフォーム | Variable（非免除暗号の使用） | Secret（Apple 発行の承認コードがある場合） |
| --- | --- | --- |
| iOS / iPadOS | `IOS_USES_NON_EXEMPT_ENCRYPTION` | `IOS_ENCRYPTION_COMPLIANCE_CODE` |

確認した回答に応じて Variable に `true`（非免除の暗号を使用）または `false`（暗号を使用しない、または免除対象の暗号のみ）を設定します。CI は署名前の Info.plist に対応する真偽値を書き込みます。両方とも未設定なら申告項目を追加しません。設定変更だけで新しいビルドを作る場合は、[iOS App Store CI](../.github/workflows/ios-release.yml) を `upload: true` で手動実行します。[Apple のキーの説明](https://developer.apple.com/documentation/bundleresources/information-property-list/itsappusesnonexemptencryption)
