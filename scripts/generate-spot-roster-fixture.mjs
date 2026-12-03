// SPDX-License-Identifier: AGPL-3.0-only
// Synthetic input for the Markdown workbook import regression.
import { formatSpotRosterSheetMd } from '../www/spot/export.ts';

const count = Number(process.argv[2]);
const records = Array.from({ length: count }, (_, index) => {
  const number = index + 1;
  return {
    envelope_id: `env-${number}`,
    source: 'relay',
    payload: {
      answers: {
        name: [100, 999, 1000].includes(number) ? '高橋 一郎' : '山田 太郎',
        shelter: number === 1000 ? '第二中' : '第一小',
      },
      verification: { trust_status: number === 1000 ? 'verified' : 'unverified' },
    },
  };
});
process.stdout.write(formatSpotRosterSheetMd(records));
