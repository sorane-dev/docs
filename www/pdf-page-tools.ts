// SPDX-License-Identifier: AGPL-3.0-only

import { downloadBytes } from './local-file.js';

type PdfPageApi = {
  pdf_page_rotations(bytes: Uint8Array): Uint16Array;
  pdf_merge_files(files: Uint8Array[]): Uint8Array;
  pdf_transform_pages(bytes: Uint8Array, pages: Uint32Array, rotation?: number): Uint8Array;
};

export function parsePdfPageRange(text: string, count: number): Uint32Array {
  const pages: number[] = [];
  for (const part of text.split(',')) {
    const match = /^(\d+)(?:\s*-\s*(\d+))?$/.exec(part.trim());
    if (!match) throw new Error('Invalid page range');
    const start = Number(match[1]);
    const end = match[2] ? Number(match[2]) : start;
    if (start < 1 || end < start || end > count) throw new Error('Page out of range');
    for (let page = start; page <= end; page++) pages.push(page);
  }
  return Uint32Array.from(pages);
}

export function showPdfPageTools(api: PdfPageApi, japanese: boolean): void {
  const active = document.querySelector<HTMLDialogElement>('#pdf-page-tools');
  if (active?.open) return;
  const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const tr = (ja: string, en: string) => japanese ? ja : en;
  const dialog = document.createElement('dialog');
  dialog.id = 'pdf-page-tools';
  dialog.setAttribute('aria-labelledby', 'pdf-page-tools-title');
  dialog.style.cssText = 'width:min(34rem,calc(100% - 2rem));max-height:85vh;margin:auto;padding:1.35rem;border:1px solid #cbd5e1;border-radius:14px;background:white;color:#172033;font:15px/1.5 system-ui;box-shadow:0 20px 60px #15243850';
  const style = document.createElement('style');
  style.textContent = `
    #pdf-page-tools::backdrop { background: #19243780; }
    #pdf-page-tools header { display:flex; justify-content:space-between; gap:1rem; align-items:center; }
    #pdf-page-tools h2 { font-size:1.2rem; }
    #pdf-page-tools fieldset { display:grid; gap:.8rem; border:0; margin:1rem 0; }
    #pdf-page-tools label { display:grid; gap:.3rem; }
    #pdf-page-tools input, #pdf-page-tools select, #pdf-page-tools textarea, #pdf-page-tools button {
      font:inherit; padding:.35rem .5rem; color:inherit; border:1px solid #a7b5c7; border-radius:6px; background:#f8fafc;
    }
    #pdf-page-tools :is(input, select, textarea, button):focus-visible { outline:3px solid #18508a; outline-offset:2px; }
    #pdf-page-tools button:disabled { opacity:.48; }
    #pdf-page-tools button[type=submit] { background:#294c80;color:white;border-color:#294c80; }
    #pdf-page-tools ol { padding-left:1.5em; max-height:11rem; overflow:auto; }
    #pdf-page-tools li { padding:.15rem 0; overflow-wrap:anywhere; }
    #pdf-page-tools li button, #pdf-page-tools output button { margin:.2rem .35rem .2rem 0; }
    #pdf-page-tools p { margin-top:.5rem; }
  `;
  const header = document.createElement('header');
  const title = document.createElement('h2');
  title.id = 'pdf-page-tools-title';
  title.textContent = tr('PDF ページ操作', 'PDF Page Tools');
  const button = (label: string, action: () => void) => {
    const element = document.createElement('button');
    element.type = 'button';
    element.textContent = label;
    element.addEventListener('click', action);
    return element;
  };
  header.append(title, button(tr('閉じる', 'Close'), () => dialog.close()));
  const form = document.createElement('form');
  const fields = document.createElement('fieldset');
  const operation = document.createElement('select');
  operation.add(new Option(tr('結合', 'Merge'), 'merge'));
  operation.add(new Option(tr('分割・抽出', 'Split or extract'), 'split'));
  operation.add(new Option(tr('回転', 'Rotate'), 'rotate'));
  const fileInput = document.createElement('input');
  fileInput.type = 'file';
  fileInput.accept = '.pdf,application/pdf';
  fileInput.multiple = true;
  const order = document.createElement('ol');
  order.setAttribute('aria-label', tr('結合順', 'Merge order'));
  const range = document.createElement('textarea');
  range.rows = 3;
  const rotation = document.createElement('select');
  rotation.add(new Option(tr('右へ90度', '90° clockwise'), '90'));
  rotation.add(new Option('180°', '180'));
  rotation.add(new Option(tr('左へ90度', '90° counterclockwise'), '-90'));
  const label = (text: string, input: HTMLElement) => {
    const element = document.createElement('label');
    element.append(document.createTextNode(text), input);
    return element;
  };
  const rangeLabel = label(tr('ページ範囲', 'Page ranges'), range);
  const rotationLabel = label(tr('回転角度', 'Rotation'), rotation);
  const generate = document.createElement('button');
  generate.type = 'submit';
  generate.textContent = tr('PDF を作成', 'Create PDF');
  fields.append(label(tr('操作', 'Operation'), operation), label(tr('PDF ファイル', 'PDF files'), fileInput),
    order, rangeLabel, rotationLabel, generate);
  const note = document.createElement('p');
  note.textContent = tr(
    '結果は別ファイルとして保存できます。元の電子署名は出力で無効になります。',
    'Save results as new files. Existing digital signatures are invalidated in the output.',
  );
  const status = document.createElement('p');
  status.setAttribute('role', 'status');
  const outputs = document.createElement('output');
  form.append(fields, status, outputs);
  dialog.append(style, header, note, form);
  let files: File[] = [];
  function refresh() {
    const mode = operation.value;
    order.hidden = mode !== 'merge';
    rangeLabel.hidden = mode === 'merge';
    rotationLabel.hidden = mode !== 'rotate';
    rangeLabel.style.display = rangeLabel.hidden ? 'none' : '';
    rotationLabel.style.display = rotationLabel.hidden ? 'none' : '';
    range.placeholder = mode === 'split'
      ? tr('例：1-3、次の行に 4-6。1行につき1ファイル。', 'Example: 1-3, then 4-6 on the next line. One file per line.')
      : tr('例：1-3,5。空欄なら全ページ。', 'Example: 1-3,5. Leave empty for all pages.');
    generate.disabled = files.length < (mode === 'merge' ? 2 : 1);
    order.replaceChildren();
    files.forEach((file, index) => {
      const row = document.createElement('li');
      row.append(document.createTextNode(file.name + ' '));
      for (const offset of [-1, 1]) {
        const adjacent = index + offset;
        const move = button(offset < 0 ? tr('上へ', 'Move up') : tr('下へ', 'Move down'), () => {
          [files[adjacent], files[index]] = [files[index], files[adjacent]];
          resetOutput();
          refresh();
          order.children[adjacent]?.querySelectorAll('button')[offset < 0 ? 0 : 1]?.focus();
        });
        move.disabled = adjacent < 0 || adjacent >= files.length;
        row.append(move);
      }
      order.append(row);
    });
  }
  function resetOutput() {
    status.textContent = '';
    outputs.replaceChildren();
  }
  operation.addEventListener('change', () => {
    fileInput.multiple = operation.value === 'merge';
    fileInput.value = '';
    files = [];
    resetOutput();
    refresh();
  });
  fileInput.addEventListener('change', () => {
    files = Array.from(fileInput.files ?? []);
    resetOutput();
    refresh();
  });
  range.addEventListener('input', resetOutput);
  rotation.addEventListener('change', resetOutput);

  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    fields.disabled = true;
    resetOutput();
    status.textContent = tr('PDF を処理中…', 'Processing PDFs…');
    try {
      const mode = operation.value;
      const inputs = await Promise.all(files.map(async (file) => new Uint8Array(await file.arrayBuffer())));
      if (!dialog.open) return;
      if (mode === 'merge') {
        const merged = api.pdf_merge_files(inputs);
        outputs.append(button(tr('結合した PDF を保存', 'Save merged PDF'),
          () => downloadBytes('merged.pdf', 'application/pdf', merged)));
      } else {
        const source = inputs[0];
        const stem = files[0].name.replace(/\.pdf$/i, '');
        const pageCount = api.pdf_page_rotations(source).length;
        const groups = range.value.trim() || (mode === 'rotate' ? `1-${pageCount}` : '');
        const lines = groups.split(/\r?\n/).filter((group) => group.trim());
        const selections = mode === 'rotate' ? [lines.join(',')] : lines;
        if (!selections.length) throw new Error(tr('ページ範囲を入力してください。', 'Enter a page range.'));
        const angle = mode === 'rotate' ? Number(rotation.value) : undefined;
        for (const [index, group] of selections.entries()) {
          let pages: Uint32Array;
          try {
            pages = parsePdfPageRange(group, pageCount);
          } catch {
            throw new Error(tr(`1〜${pageCount} のページ範囲を指定してください。`, `Enter a valid page range between 1 and ${pageCount}.`));
          }
          const result = api.pdf_transform_pages(source, pages, angle);
          const name = mode === 'rotate' ? `${stem}-rotated.pdf` : `${stem}-part-${index + 1}.pdf`;
          outputs.append(button(tr(`${name} を保存`, `Save ${name}`), () => downloadBytes(name, 'application/pdf', result)));
        }
      }
      status.textContent = tr('保存するファイルを選んでください。', 'Choose which result to save.');
    } catch (error) {
      outputs.replaceChildren();
      status.textContent = tr('PDF を処理できませんでした。', 'Could not process the PDF.') + ' ' + String(error);
    } finally {
      fields.disabled = false;
    }
  });
  dialog.addEventListener(
    'close',
    () => {
      dialog.remove();
      if (previousFocus?.isConnected) previousFocus.focus();
    },
    { once: true },
  );
  refresh();
  document.body.append(dialog);
  dialog.showModal();
}
