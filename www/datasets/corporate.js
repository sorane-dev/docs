// SPDX-License-Identifier: AGPL-3.0-only
import { corporateRegistrationStatus, registerCorporate, removeCorporate } from '../corporate-registration.js';

const register = document.querySelector('#corporate-register');
const remove = document.querySelector('#corporate-remove');
const status = document.querySelector('#corporate-status');

async function update(task) {
  register.disabled = true;
  remove.disabled = true;
  status.textContent = '法人番号・商号データを確認中…';
  let error;
  try {
    await task?.();
  } catch (exception) {
    error = exception.message;
  }
  try {
    const current = await corporateRegistrationStatus();
    const label = current
      ? `登録済み · ${current.snapshot_date} · ${current.rows.toLocaleString('ja-JP')}件${current.assets.addresses ? ' · 所在地あり' : ' · 所在地は更新で追加'}`
      : '未登録';
    status.textContent = error ? `${error} · ${label}` : label;
    remove.disabled = !current;
  } catch (exception) {
    status.textContent = exception.message;
  } finally {
    register.disabled = false;
  }
}

register.addEventListener('click', () => update(registerCorporate));
remove.addEventListener('click', () => update(removeCorporate));
await update();
