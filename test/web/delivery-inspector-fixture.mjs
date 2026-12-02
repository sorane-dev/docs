// SPDX-License-Identifier: AGPL-3.0-only
// The browser test exercises the real WASM. The bridge tests supply a format result.
export async function inspectDeliveryFixture(_bytes, _name, mime) {
  return {
    detected: 'fixture',
    mime_type: mime || 'application/octet-stream',
    rejection: null,
    recipients: { did: [], corporate_number: [], alias: [], name: [] },
  };
}
