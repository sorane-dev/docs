# MDBX Webアプリ

soraneDocsのMDBX v1パッケージを静的サイトで開けます。ブラウザー用ランタイムは `www/access-app/` にあります。ビルドにはNode.js 22以降を使います。

```sh
npm ci
npm run build:mdbx
python3 -m http.server --bind 127.0.0.1 -d www 8794
```

`http://127.0.0.1:8794/access-app/` を開くと、合成データの受注台帳が表示されます。自分のパッケージは「MDBXを開く」で選ぶか、同じサイトに配置して `/access-app/?file=./orders.mdbx` を開きます。静的ホスティングではHTML・CSS・JSと `generated/` を含む `access-app/` 一式を配置します。フルWebビルドにもこの手順は組み込まれています。

「保存」はブラウザーのIndexedDBに作業コピーを保存します。「MDBXを保存」はSQLiteを差し替え、設計情報と添付パーツを保持したパッケージをダウンロードします。同じ元ファイルの作業コピーを別タブが先に保存した場合は、再読み込みしてから編集を再開します。ローカルで選んだファイルは、再読み込み後に同じファイルを選び直すと作業を再開できます。

Access由来の設計から、テーブルを直接参照するフォームの見出し、基本コントロールの順序とラベルを取得します。SQLiteの単一列外部キーは、参照先が500行以内の場合に選択欄になります。テーブルは64個まで、パッケージは64 MiBまで（展開後160 MiBまで、設計JSON 8 MiBまで）です。既存行の更新は単一列の主キーがあるテーブルに対応します。

`manifest.startup_form` があるパッケージ（またはヘッダーの「フォームアプリ」切替）では、`eval` や `new Function` を使わないサンドボックス実行系（`www/access-app/access-runtime.mjs`）が動作します。主なマクロ（`OpenForm` / `CloseWindow` / `SetValue` / `RunCode` / `RunMacro` / `OpenQuery` / `GoToControl` / `GoToRecord` / `MessageBox`）、基本VBA（`If` / `Select Case` / `Do Until` / `For` / `Forms!` / `Me!` / `Nz` / `DLookup` / `DCount` / `ADODB` 読込）、単票・帳票フォーム表示、およびローカルフォント読込（`.ttf` / `.otf` / `.ttc` / `.woff2`）に対応します。IndexedDB の容量上限を超えた場合はメモリ上に編集を保持し、「MDBXを保存」で書き出せます。

フォームの `web_events.before_update` はsoraneDocs独自の宣言的な拡張です。現時点の操作は `require_integer_range` で、対象の `field`、両端を含む `min` と `max`、任意の `message` を指定します。検証に失敗するとSQLiteを書き換える前に保存を取り消し、入力を画面に残します。単一列外部キーの親レコードから子テーブルを開くと、親レコードで絞り込み、そのキーを新規入力欄に設定します。保存後は絞り込みを維持して一覧を更新します。

配布するMDBXの内容は、ファイルを取得できる全員が取得できます。編集結果は各ブラウザーに保存されます。

Chromeで保存・競合・再読み込み・ダウンロード・再オープンを確認するには、上記のサーバーを起動した状態で実行します。

```sh
IBIS_CHROME_PATH=/path/to/chrome npm run test:mdbx-browser
```
