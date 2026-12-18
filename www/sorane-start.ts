// SPDX-License-Identifier: AGPL-3.0-only
// Configure the soraneDocs Web start view with civic-friendly guidance and featured samples.
(() => {
  if (new URLSearchParams(location.search).has('host')) return;

  const featuredItems = [
    {
      title: 'Markdown 自動レイアウト・プレゼン ウォークスルー',
      subtitle: 'Mermaid・PlantUML・OMML数式・Callout・カード・縦書きを座標指定なしでネイティブ PPTX 生成',
      name: 'slide-auto-layout-walkthrough.md',
      url: '/samples/slide-auto-layout-walkthrough.md',
      badge: 'スライド',
    },
    {
      title: '技術設計・アーキテクチャ資料ショーケース（YAML / C4 / ADR）',
      subtitle: 'CSPアイコン対応のYAML構成図・ADR・ベンチマーク・ビットフィールド・API契約をネイティブ PPTX 化',
      name: 'tech-architecture-showcase.md',
      url: '/samples/tech-architecture-showcase.md',
      badge: '技術設計',
    },
    {
      title: '動的スライド表現ショーケース（Morph / タグクラウド / ライブクイズ）',
      subtitle: 'バーチャートレース・動的タグクラウド・コード進化Morph・パケット追跡・サンキー・archカメラツアーをテキストから生成',
      name: 'dynamic-motion-showcase.md',
      url: '/samples/dynamic-motion-showcase.md',
      badge: '動的演出',
    },
    {
      title: 'ソフトウェア設計書・仕様書ショーケース（UI定義 / STRIDE / SLO / 要件追跡）',
      subtitle: '赤ピン付き画面モック・ui-spec・API契約・Gherkin・ADR・STRIDE・SLO・RACIをネイティブ DOCX 化＆自動診断',
      name: 'software-spec-showcase.md',
      url: '/samples/software-spec-showcase.md',
      badge: '設計書',
    },
    {
      title: '国際標準・プロトコル仕様ショーケース（IETF / ISO / ASCII図SVG）',
      subtitle: 'BCP 14・terms・bitfield・ascii-art自動SVG・conformance・IANA登録・xml2rfc v3書き出しに対応',
      name: 'standards-protocol-showcase.md',
      url: '/samples/standards-protocol-showcase.md',
      badge: '国際標準',
    },
    {
      title: 'デジタル庁デザインシステム準拠ガイドライン雛形（DS-671.1）',
      subtitle: 'DS番号・Normative/Informative・ドラフト/機密性ラベル・点線付き節見出しを Markdown から自動 DOCX/PDF 整形',
      name: 'dads-ds-guideline-template.md',
      url: '/samples/dads-ds-guideline-template.md',
      badge: 'DADS',
    },
    {
      title: 'Spot 受付名簿テンプレート（JSON 展開・名寄せ）',
      subtitle: 'Sorane Spot の受付フォームから回収した JSON を SORANE.JSONTABLE・FIELDMATCH で一覧・集計',
      name: 'spot-roster-template.sheet.md',
      url: '/samples/spot-roster-template.sheet.md',
      badge: '名簿',
    },
    {
      title: '自治体連携標準 CSV（294列・構造化ビュー）',
      subtitle: '横長の繰り返し列を持つ行政 CSV を文字化けなく開き、項目を整理して閲覧・検索',
      name: 'standard-linkage.csv',
      url: '/samples/standard-linkage.csv',
      badge: 'CSV',
    },
    {
      title: '財務データを読む（XBRL）',
      subtitle: '公開用の合成データで、財務の概要・XML原文・集計用の表を切り替える',
      name: 'financial-report-sample.xbrl',
      url: '/samples/financial-report-sample.xbrl',
      badge: 'XBRL',
    },
    {
      title: '工程表を確認する（Project XML）',
      subtitle: '拡張子が .xml の工程表を開き、日程と進捗をガント図で確認する',
      name: 'project-plan-sample.xml',
      url: '/samples/project-plan-sample.xml',
      badge: '工程表',
    },
    {
      title: 'まちなかの居心地の良さを測る分析ツール',
      subtitle: '複数シートの数式とグラフを含む Excel ブックをブラウザ上でそのまま表示・再計算',
      name: 'urban-comfort-analysis.xlsx',
      url: '/samples/urban-comfort-analysis.xlsx',
      badge: 'XLSX',
    },
    {
      title: '番号利用法（マイナンバー法・抄）',
      subtitle: '平成二十五年法律第二十七号（法令テキストと e-Gov XML の双方向編集・対比）',
      name: 'mynumber-law.lawtext',
      url: '/samples/mynumber-law.lawtext',
      badge: '法令',
    },
    {
      title: 'マイナンバー法改正案の新旧対照条文',
      subtitle: '縦書き条文と罫線表を含む一太郎文書（.jtd）をブラウザでそのまま表示',
      name: 'mynumber-law-2023-comparison.jtd',
      url: '/samples/mynumber-law-2023-comparison.jtd',
      badge: '一太郎',
    },
    {
      title: 'Markdown → DOCX 技術設計書',
      subtitle: '図・表・チェックリストを含むテキストから配布品質の Word 文書を生成',
      name: 'markdown-to-docx-proposal.md',
      url: '/samples/markdown-to-docx-proposal.md',
      badge: 'DOCX',
    },
    {
      title: 'Markdown → PPTX プレゼン設計',
      subtitle: 'テキストとリアルタイム同期しながら PowerPoint スライドを作成',
      name: 'markdown-to-pptx-deck.md',
      url: '/samples/markdown-to-pptx-deck.md',
      badge: 'PPTX',
    },
    {
      title: 'スライドショー アニメーション検証',
      subtitle: '画面切り替えやアニメーションを含む PowerPoint デッキ（23スライド）',
      name: 'anim_stress_test.pptx',
      url: '/samples/anim_stress_test.pptx',
      badge: 'PPTX',
    },
    {
      title: 'Mermaid 構文デモ集',
      subtitle: '業務フローや構成図など 24 種類の図表をテキストから自動描画',
      name: 'mermaid-showcase.md',
      url: '/samples/mermaid-showcase.md',
      badge: '図表',
    },
    {
      title: 'LLM 評価ベンチマーク結果（JSONL）',
      subtitle: '構造化データを自動で「表形式」や「ドキュメント」へ変換して確認・編集',
      name: 'ai-eval-results-sample.jsonl',
      url: '/samples/ai-eval-results-sample.jsonl',
      badge: 'JSONL',
    },
    {
      title: 'ソフトウェア部品構成表（CycloneDX JSON）',
      subtitle: 'ネストした JSON データを自動で複数シートの表計算に展開して閲覧・出力',
      name: 'ibis-office-wasm.sbom.cdx.json',
      url: '/samples/ibis-office-wasm.sbom.cdx.json',
      badge: 'JSON',
    },
    {
      title: 'soraneMark 0.5.0 総合ショーケース（機械可読仕様・AI配信・Lint）',
      subtitle: 'OSCAL・CSAF・SLSA・Akoma Ntoso・Arazzo・OpenSLO・A2A・MCP・AI BOM と gov-accessible Lint を収録',
      name: 'soranemark-v05-showcase.md',
      url: '/samples/soranemark-v05-showcase.md',
      badge: 'Markdown',
    },
  ];

  const startView = {
    listTitle: 'サンプルデータ（クリックして体験）',
    items: [...featuredItems],
    selectAction: {
      label: 'アカウント・クラウド連携（Google / GitHub）',
      action: 'auth-hub',
    },
    panel: {
      heading: 'Excel・CSV・各種データをブラウザだけで安全に開く、整える、書き出す。',
      body: [
        '「開く…」やドラッグ＆ドロップでお手元のファイルを入れると、中身に合わせて表としての編集やデータ整形の選択肢を自動で提示します。処理はすべて端末内で完結し、データが外部へ送信されることはありません。',
      ],
      features: [
        {
          title: 'CSV・JSON・XMLを用途に合わせて表示',
          description: 'CSVの文字コードを判別し、先頭ゼロを保持します。XMLは内容に応じて財務の概要や工程表などを開き、表にできるデータはExcelで保存できます。',
        },
        {
          title: '公開・集計用の自動整形と公開前チェック',
          description: '結合セルの解除、体裁用の空白整理、数値の正規化をワンクリックで修正。個人情報の消し忘れを確認したうえで、公開用の UTF-8 CSV として出力できます。',
        },
        {
          title: 'Word・Excel・PowerPoint・一太郎・PDF もそのまま表示',
          description: '専用ソフトのインストールなしで、既存の業務文書・帳票・スライド・一太郎ファイルをブラウザ上で確認・編集できます。',
        },
      ],
      links: [
        { label: '公式サイト', url: 'https://sorane.dev/' },
        { label: 'デスクトップ版のダウンロード', url: 'https://sorane.dev/apps.html#デスクトップ版のダウンロード' },
        { label: '文書サンプルギャラリー', url: '/gallery/' },
        { label: '照合データセット', url: '/datasets/' },
        { label: '3Dプレビュー', url: './mesh-preview/' },
        { label: 'プライバシー', url: 'https://sorane.dev/privacy' },
        { label: 'ライセンス', url: './license.md' },
        { label: 'GitHub', url: 'https://github.com/sorane-dev/docs' },
      ],
      note: '形式や機能によっては元のアプリと表示・編集が異なる場合があります。大切な文書は原本を残してお使いください。',
    },
  };

  const w = window as Window & {
    soraneStartBase?: typeof startView;
    ibisOfficeOptions?: {
      startView?: typeof startView;
      defaultOpen?: string;
      [key: string]: unknown;
    };
  };
  w.soraneStartBase = startView;
  w.ibisOfficeOptions = {
    ...(w.ibisOfficeOptions || {}),
    startView,
    defaultOpen: w.ibisOfficeOptions?.defaultOpen ?? '/samples/slide-auto-layout-walkthrough.md',
  };
})();
