# Mac App Store（MAS）配布 CI パイプライン

`soraneDocs`（Bundle ID: `dev.sorane.docs`）を Mac App Store 向けに App Sandbox 付きでビルド・署名・`.pkg` 化し、App Store Connect へアップロードするための手順です。

---

## 1. 構成ファイル
- [mas.entitlements](../crates/ibis-office-app/macos/mas.entitlements): App Sandbox（`com.apple.security.app-sandbox`）およびユーザー選択ファイル・ネットワーク・印刷権限。
- [bundle-macos.sh](../scripts/bundle-macos.sh): `--mas` 指定時は自己アップデータ（`ibisOfficeUpdater`）を除外し、`LSApplicationCategoryType`（`public.app-category.productivity`）付与、プロビジョニングプロファイル同梱、Sandbox 署名、および `productbuild` による `.pkg` 生成を行います。
- [mas-release.yml](../.github/workflows/mas-release.yml): Mac App Store 用 CI。統合ブランチの更新と手動実行に対応します。

---

## 2. GitHub Actions Secrets に登録する資材

Apple Developer Connection / App Store Connect で以下を発行し、リポジトリの **Settings → Secrets and variables → Actions** へ登録してください。

| Secret 名 | 内容 | 取得方法 |
| :--- | :--- | :--- |
| `MAS_APP_CERT_P12_BASE64` | **Apple Distribution**（または 3rd Party Mac Developer Application）証明書の `.p12` を base64 化した文字列 | `base64 -i mas-app.p12 \| pbcopy` |
| `MAS_APP_CERT_PASSWORD` | 上記 `.p12` のエクスポートパスワード | |
| `MAS_INSTALLER_CERT_P12_BASE64` | **Mac Installer Distribution**（または 3rd Party Mac Developer Installer）証明書の `.p12` を base64 化した文字列 | `base64 -i mas-installer.p12 \| pbcopy` |
| `MAS_INSTALLER_CERT_PASSWORD` | 上記 `.p12` のエクスポートパスワード | |
| `MAS_PROVISIONING_PROFILE_BASE64` | `dev.sorane.docs` 用の Mac App Store Provisioning Profile（`.provisionprofile`）を base64 化した文字列 | `base64 -i Docs.provisionprofile \| pbcopy` |
| `ASC_API_KEY_ID` | App Store Connect API Key ID | App Store Connect → ユーザーとアクセス → 統合 |
| `ASC_API_ISSUER_ID` | App Store Connect Issuer ID（UUID） | 同上 |
| `ASC_API_KEY_P8_BASE64` | ダウンロードした `AuthKey_*.p8` を base64 化した文字列 | `base64 -i AuthKey_XXXX.p8 \| pbcopy` |

---

## 3. 実行方法
1. **ドライラン検証（署名なしでも実行可能）**:
   - GitHub Actions → **Mac App Store CI** → `Run workflow`（`upload: false`）
   - `--mas` バンドル・Sandbox Entitlements・`ibisOfficeUpdater` 非同梱・`Info.plist` を検証します。
2. **App Store Connect へ提出**:
   - Secrets 登録後、`upload: true`（必要なら `build_number` 指定）で実行すると、`Docs-mas.pkg` を生成して `xcrun altool --upload-app` で提出します。


## 4. TestFlight の自動更新と配信確認

`sorane` にネイティブアプリのソース、依存関係、バージョン、対象のビルドスクリプトまたはリリースワークフローを push すると、対象プラットフォームの CI が署名、アップロードまで実行します。iOS / iPadOS 版は [iOS App Store CI](../.github/workflows/ios-release.yml) が担当します。同一プラットフォームで更新が重なった場合は、実行中のビルドを完了させ、待機中のものは最新の更新にまとめます。ビルド番号には各ワークフローの実行番号を使います。

アップロード後、CI は App Store Connect API で同じプラットフォーム、バージョン、ビルド番号を照合します。GitHub Actions の実行サマリーに内部・外部テストの状態と有効期限が表示されます。処理エラーや輸出コンプライアンスの回答待ちはジョブの失敗として表示します。Apple 側の処理が20分を超えた場合は、[TestFlight status](../.github/workflows/testflight-status.yml) を手動実行すると、再アップロードせずに両 OS の有効期限内のビルドを確認できます。

内部テスターに新しいビルドを自動で届けるには、App Store Connect の内部テストグループに対象者を追加し、自動配信を有効にします。`IN_BETA_TESTING` はその区分でテスト中、`READY_FOR_BETA_TESTING` はテストを開始できる状態です。外部テストには外部グループへの追加と、必要に応じて TestFlight App Review が必要です。[Apple のビルド状態一覧](https://developer.apple.com/help/app-store-connect/reference/app-uploads/app-build-statuses/)

### 輸出コンプライアンスの回答を次回以降のビルドに反映する

既存のビルドで `MISSING_EXPORT_COMPLIANCE` と表示された場合は、App Store Connect の TestFlight で該当ビルドを開き、暗号化に関する質問に回答するか、Apple の承認済み書類を関連付けます。[Apple の手順](https://developer.apple.com/help/app-store-connect/test-a-beta-version/provide-export-compliance-information-for-beta-builds/)

今後のビルドには、配信者がプラットフォームごとに確認した回答を GitHub Actions のリポジトリ設定から反映できます。

| プラットフォーム | Variable（非免除暗号の使用） | Secret（Apple 発行の承認コードがある場合） |
| --- | --- | --- |
| macOS | `MAS_USES_NON_EXEMPT_ENCRYPTION` | `MAS_ENCRYPTION_COMPLIANCE_CODE` |
| iOS / iPadOS | `IOS_USES_NON_EXEMPT_ENCRYPTION` | `IOS_ENCRYPTION_COMPLIANCE_CODE` |

確認した回答に応じて Variable に `true`（非免除の暗号を使用）または `false`（暗号を使用しない、または免除対象の暗号のみ）を設定します。CI は署名前の Info.plist に対応する真偽値を書き込みます。両方とも未設定なら申告項目を追加しません。設定変更だけで新しいビルドを作る場合は、対象の CI を `upload: true` で手動実行します。[Apple のキーの説明](https://developer.apple.com/documentation/bundleresources/information-property-list/itsappusesnonexemptencryption)
