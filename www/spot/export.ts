// SPDX-License-Identifier: AGPL-3.0-only
// Export decrypted Spot records to TSV (for soraneDocs Raw sheet paste) and UTF-8 BOM CSV.

export interface SpotDecryptedRecord {
  envelope_id: string;
  source: string;
  payload: Record<string, unknown>;
}

function sanitizeTsvCell(value: string): string {
  return value.replace(/[\t\r\n]+/g, ' ');
}

function escapeCsvCell(value: string): string {
  if (/[",\r\n]/.test(value)) {
    return `"${value.replace(/"/g, '""')}"`;
  }
  return value;
}

export function formatSpotTsv(records: SpotDecryptedRecord[]): string {
  return records
    .map((rec) => {
      const submittedAt = typeof rec.payload.submitted_at === 'string' ? rec.payload.submitted_at : '';
      const json = sanitizeTsvCell(JSON.stringify(rec.payload));
      return `${sanitizeTsvCell(rec.envelope_id)}\t${sanitizeTsvCell(submittedAt)}\t${json}`;
    })
    .join('\n');
}

export function formatSpotCsv(records: SpotDecryptedRecord[]): string {
  const answerKeys: string[] = [];
  const seen = new Set<string>();
  for (const rec of records) {
    const answers = rec.payload.answers;
    if (answers && typeof answers === 'object' && !Array.isArray(answers)) {
      for (const key of Object.keys(answers as Record<string, unknown>)) {
        if (!seen.has(key)) {
          seen.add(key);
          answerKeys.push(key);
        }
      }
    }
  }

  const header = ['record_id', 'submitted_at', 'source', 'trust_status', ...answerKeys];
  const lines = [header.map(escapeCsvCell).join(',')];
  for (const rec of records) {
    const submittedAt = typeof rec.payload.submitted_at === 'string' ? rec.payload.submitted_at : '';
    const verification =
      rec.payload.verification && typeof rec.payload.verification === 'object' && !Array.isArray(rec.payload.verification)
        ? (rec.payload.verification as Record<string, unknown>)
        : {};
    const trustStatus = typeof verification.trust_status === 'string' ? verification.trust_status : '';
    const answers =
      rec.payload.answers && typeof rec.payload.answers === 'object' && !Array.isArray(rec.payload.answers)
        ? (rec.payload.answers as Record<string, unknown>)
        : {};
    const row = [
      rec.envelope_id,
      submittedAt,
      rec.source,
      trustStatus,
      ...answerKeys.map((k) => {
        const val = answers[k];
        return val === null || val === undefined ? '' : String(val);
      }),
    ];
    lines.push(row.map(escapeCsvCell).join(','));
  }
  return `\uFEFF${lines.join('\r\n')}\r\n`;
}

export interface SpotRosterFieldDef {
  id: string;
  label: string;
}

const DEFAULT_ROSTER_FIELDS: SpotRosterFieldDef[] = [
  { id: 'name', label: '氏名' },
  { id: 'birth_date', label: '生年月日' },
  { id: 'phone', label: '携帯電話番号' },
  { id: 'address', label: '住所' },
  { id: 'shelter', label: '拠点' },
  { id: 'needs', label: '要配慮事項' },
  { id: 'input_helper', label: '入力補助者' },
  { id: 'group_id', label: 'グループID' },
];

function sanitizeMdCell(value: string): string {
  return value.replace(/[\r\n]+/g, ' ').replace(/\|/g, '\\|');
}

function columnLetters(zeroBasedIndex: number): string {
  let n = zeroBasedIndex + 1;
  let out = '';
  while (n > 0) {
    const rem = (n - 1) % 26;
    out = String.fromCharCode(65 + rem) + out;
    n = Math.floor((n - 1) / 26);
  }
  return out;
}

// A plain `=...` cell is scalar on Markdown workbook import. A one-cell
// spill marker declares a dynamic formula with no cached spill values yet.
function spillFormula(formula: string, anchor: string): string {
  const encoded = JSON.stringify({ formula, spill: anchor })
    .replace(/[|<>]/g, (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, '0')}`)
    .replace(/--/g, '-\\u002d');
  return `<!-- xlsx-formula:${encoded} -->`;
}

/**
 * Build a ready-to-open `.sheet.md` workbook (`Raw` + `一覧` + `突合・抽出` + `集計`)
 * populated with decrypted Spot records for soraneDocs.
 */
export function formatSpotRosterSheetMd(
  records: SpotDecryptedRecord[],
  fields: SpotRosterFieldDef[] = DEFAULT_ROSTER_FIELDS,
): string {
  const activeFields = fields.length > 0 ? fields : DEFAULT_ROSTER_FIELDS;
  const rawRows = records.map((rec) => {
    const submittedAt = typeof rec.payload.submitted_at === 'string' ? rec.payload.submitted_at : '';
    // Escape '|' inside JSON as \u007c so it remains valid JSON while keeping Markdown table rows intact.
    const safeJson = JSON.stringify(rec.payload).replace(/\|/g, '\\u007c');
    return `| ${sanitizeMdCell(rec.envelope_id)} | ${sanitizeMdCell(submittedAt)} | ${safeJson} |`;
  });

  const listHeaders = ['記録ID', ...activeFields.map((f) => sanitizeMdCell(f.label)), '本人確認', '提出時刻'];
  const listPaths = [
    'record_id',
    ...activeFields.map((f) => `answers.${f.id}`),
    'verification.trust_status',
    'submitted_at',
  ];
  const lastCol = columnLetters(listHeaders.length - 1);
  // Raw has one header row; the list also has a row with JSON paths.
  const rosterRows = Math.max(records.length, 1);
  const rawIds = `Raw!A2:A${rosterRows + 1}`;
  const rawJson = `Raw!C2:C${rosterRows + 1}`;
  const listRange = (column: string) => `一覧!${column}3:${column}${rosterRows + 2}`;
  const formulaRow = [
    spillFormula(`=FILTER(${rawIds},${rawIds}<>"","")`, 'A3'),
    spillFormula(`=SORANE.JSONTABLE(FILTER(${rawJson},${rawJson}<>"",""),B2:${lastCol}2)`, 'B3'),
    ...Array.from({ length: Math.max(0, listHeaders.length - 2) }, () => ''),
  ];

  const nameIdx = activeFields.findIndex((f) => f.id === 'name');
  const names = listRange(columnLetters(nameIdx >= 0 ? nameIdx + 1 : 1));
  const shelterIdx = activeFields.findIndex((f) => f.id === 'shelter');
  const trustCol = columnLetters(activeFields.length + 1);

  const lines: string[] = [
    '---',
    'ibis-workbook: true',
    '---',
    '',
    '<!-- ibis-sheet: Raw -->',
    '',
    '# Raw',
    '',
    '| record_id | source_ts | payload_json |',
    '| --- | --- | --- |',
    ...rawRows,
    '',
    '<!-- ibis-sheet: 一覧 -->',
    '',
    '# 一覧',
    '',
    `| ${listHeaders.join(' | ')} |`,
    `| ${listHeaders.map(() => '---').join(' | ')} |`,
    `| ${listPaths.join(' | ')} |`,
    `| ${formulaRow.join(' | ')} |`,
    '',
    '<!-- ibis-sheet: 突合・抽出 -->',
    '',
    '# 突合・抽出',
    '',
    '| 対象氏名 | 基準氏名 | 判定 |',
    '| --- | --- | ---: |',
    `| ${[
      spillFormula(`=FILTER(${names},${names}<>"","")`, 'A2'),
      '高橋 一郎',
      spillFormula('=IF(A2="","",SORANE.FIELDMATCH(A2#,B2,"name"))', 'C2'),
    ].join(' | ')} |`,
  ];

  if (shelterIdx >= 0) {
    const shelters = listRange(columnLetters(shelterIdx + 1));
    const trust = listRange(trustCol);
    // COUNTIF(S) takes a scalar criterion in Sorane. Map it over the site list.
    lines.push(
      '',
      '<!-- ibis-sheet: 集計 -->',
      '',
      '# 集計',
      '',
      '| 拠点 | 人数 | 本人確認済 |',
      '| --- | ---: | ---: |',
      `| ${[
        spillFormula(`=UNIQUE(FILTER(${shelters},${shelters}<>"",""))`, 'A2'),
        spillFormula(`=MAP(A2#,LAMBDA(site,IF(site="","",COUNTIF(${shelters},site))))`, 'B2'),
        spillFormula(`=MAP(A2#,LAMBDA(site,IF(site="","",COUNTIFS(${shelters},site,${trust},"verified"))))`, 'C2'),
      ].join(' | ')} |`,
    );
  }

  return `${lines.join('\n')}\n`;
}

/** How long a download's object URL stays alive after the click. */
export const DOWNLOAD_URL_LIFETIME_MS = 60_000;

/**
 * Save `blob` as `filename`. The object URL is revoked only after a delay:
 * some browsers (Firefox, Safari) start reading the URL after `click()`
 * returns, so revoking it at once can cancel the download.
 */
export function downloadBlob(blob: Blob, filename: string, lifetimeMs = DOWNLOAD_URL_LIFETIME_MS): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.rel = 'noopener';
  a.style.display = 'none';
  document.body.append(a);
  try {
    a.click();
  } finally {
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), lifetimeMs);
  }
}
