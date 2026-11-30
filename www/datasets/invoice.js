// SPDX-License-Identifier: AGPL-3.0-only

import { invoiceRegistrationStatus, removeInvoiceRegistration, saveInvoiceRegistration } from '../invoice-registration.js';

const file = document.querySelector('#invoice-file');
const remove = document.querySelector('#invoice-remove');
const status = document.querySelector('#invoice-status');

async function update(task) {
  file.disabled = true;
  remove.disabled = true;
  status.textContent = '登録データを確認中…';
  let detail = '';
  try {
    await task?.();
  } catch (error) {
    detail = `${error.message} · `;
  }
  try {
    const snapshot = await invoiceRegistrationStatus();
    status.textContent = detail + (snapshot ? `登録済み · 基準日 ${snapshot}` : '未登録');
    remove.disabled = !snapshot;
  } catch (error) {
    status.textContent = error.message;
  } finally {
    file.disabled = false;
  }
}

file.addEventListener('change', () => {
  const selected = file.files[0];
  file.value = '';
  if (selected) void update(() => saveInvoiceRegistration(selected));
});
remove.addEventListener('click', () => update(removeInvoiceRegistration));
await update();
