# 訴訟・定款認証の委任状を作成する

訴訟委任状と株式会社の定款認証の委任状を、個票データから編集可能な DOCX に差し込み、提出前の確認用 PDF に書き出せます。ここで使う Markdown 様式は、公開書式と手続案内を参照して作成した soraneDocs の試作用です。提出先の指定様式があるときは、その様式に合わせてください。

- 訴訟委任状は、事件番号が未確定のときも当事者・請求などで事件を特定できます。特別の委任は、委任者が確認した事項を記入します。合成データ例では特別の委任を設定していません。 [知財高裁の書式](https://www.courts.go.jp/ip/tetuduki/form/form_teish/index.html)
- 定款認証の例は認証の嘱託だけを委任する発起人一名の例です。定款の作成も委任する場合は、その範囲を明記し、定款の署名者も確認します。発起人ごとに委任状を用意するときは、個票と出力先を発起人ごとに指定します。 [法務省の電子公証Q&A](https://www.moj.go.jp/MINJI/DENSHIKOSHO/denshikosho5.html)

リポジトリのルートで実行します。

```sh
src=docs/samples/legal-mandates
out=$(mktemp -d)
for form in litigation notarial; do
  cargo run --locked -p ibis-formats --bin docx_form -- \
    fill-md "$src/$form.md" "$src/$form.form.yaml" "$src/$form.example.yaml" "$out/$form.docx" || break
  cargo run --locked -p ibis-office-app --bin ibisOffice -- \
    --export pdf --out-dir "$out" "$out/$form.docx" || break
done
printf '%s\n' "$out"
```

委任事項、委任者と代理人、事件や会社の表記、改ページを確認したあと、提出先が求める方法で署名します。この手順で作成する文書は未署名です。紙の原本から作った提出用 PDF と、電子署名済みの PDF は由来を記録して個別に保管します。様式の版管理と差し込み位置の編集は [フォームテンプレートの書式と作り方](../../form-template-ja.md) を参照してください。
