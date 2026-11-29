// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  corporateAliasKey,
  derivePersonBlindAlias,
  isValidCorporateNumber,
  normalizeAddress,
  normalizeBirthDate,
  normalizeJapaneseOrgName,
} from '../../www/spot/alias-resolver.js';

test('Japanese corporate number check-digit and org name normalization', () => {
  // Digital Agency: 8000012010038, National Tax Agency: 7000012050002
  assert.equal(isValidCorporateNumber('8000012010038'), true);
  assert.equal(isValidCorporateNumber('７００００−１２０５−０００２'), true);
  assert.equal(isValidCorporateNumber('8000012010039'), false);
  assert.equal(corporateAliasKey('８００００-１２０１-００３８'), 'corp:jp:8000012010038');

  assert.equal(normalizeJapaneseOrgName('（株）髙橋商事'), normalizeJapaneseOrgName('㈱高橋商事'));
  assert.equal(normalizeJapaneseOrgName('(有) 齋藤工業'), normalizeJapaneseOrgName('有限会社斉藤工業'));
});

test('Japanese era birthDate and address variant normalization', () => {
  assert.equal(normalizeBirthDate('昭和60年5月3日'), '1985-05-03');
  assert.equal(normalizeBirthDate('S60.05.03'), '1985-05-03');
  assert.equal(normalizeBirthDate('令和元年5月1日'), '2019-05-01');
  assert.equal(normalizeBirthDate('20190501'), '2019-05-01');
  assert.throws(() => normalizeBirthDate('2023-02-30'), /Invalid calendar date/);

  assert.equal(
    normalizeAddress('東京都千代田区霞が関一丁目２番３号'),
    normalizeAddress('東京都千代田区霞が関1-2-3'),
  );
  assert.equal(
    normalizeAddress('大阪府大阪市北区梅田二十三丁目四番五号'),
    '大阪府大阪市北区梅田23-4-5',
  );
});

test('derivePersonBlindAlias produces identical blind key across Basic 4 Info variants and isolates tenants', async () => {
  const pepperA = 'tenant-a-secret-pepper-256bit-key';
  const pepperB = 'tenant-b-secret-pepper-256bit-key';

  const v1 = await derivePersonBlindAlias(
    {
      name: '髙橋　太郎',
      birthDate: '昭和60年5月3日',
      address: '東京都千代田区霞が関一丁目２番３号',
      sex: '男',
    },
    pepperA,
  );
  const v2 = await derivePersonBlindAlias(
    {
      name: '高橋太郎',
      birthDate: 'S60.05.03',
      address: '東京都千代田区霞が関1-2-3',
      sex: 'M',
    },
    pepperA,
  );
  assert.ok(v1.aliasKey.startsWith('person:blind:'));
  assert.equal(v1.aliasKey, v2.aliasKey);

  // Different tenant pepper yields completely unrelated blind alias
  const vOtherTenant = await derivePersonBlindAlias(
    {
      name: '高橋太郎',
      birthDate: '1985-05-03',
      address: '東京都千代田区霞が関1-2-3',
      sex: '1',
    },
    pepperB,
  );
  assert.notEqual(v1.aliasKey, vOtherTenant.aliasKey);
});
