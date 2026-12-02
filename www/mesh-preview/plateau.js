// SPDX-License-Identifier: AGPL-3.0-only
const signature = (bytes, offset) => String.fromCharCode(...bytes.subarray(offset, offset + 4));

export function unpackTile(buffer) {
  const bytes = new Uint8Array(buffer);
  if (bytes.length < 28 || signature(bytes, 0) !== 'b3dm') {
    throw new Error('B3DM ヘッダーを読み込めません。');
  }
  const view = new DataView(buffer);
  if (view.getUint32(4, true) !== 1 || view.getUint32(8, true) !== bytes.length) {
    throw new Error('B3DM の版またはファイル長が対応範囲外です。');
  }
  const jsonSize = view.getUint32(12, true);
  const binarySize = view.getUint32(16, true);
  const start = 28 + jsonSize + binarySize + view.getUint32(20, true) + view.getUint32(24, true);
  if (jsonSize > 64 * 1024 || start + 12 > bytes.length || signature(bytes, start) !== 'glTF') {
    throw new Error('B3DM に GLB が見つかりません。');
  }
  const glbSize = view.getUint32(start + 8, true);
  if (glbSize < 20 || start + glbSize > bytes.length) {
    throw new Error('B3DM 内の GLB が途中で切れています。');
  }
  const table = jsonSize ? JSON.parse(new TextDecoder().decode(bytes.subarray(28, 28 + jsonSize))) : {};
  let center = table.RTC_CENTER;
  if (center && !Array.isArray(center)) {
    const offset = center.byteOffset;
    if (!Number.isInteger(offset) || offset < 0 || offset + 12 > binarySize) {
      throw new Error('B3DM の RTC_CENTER が不正です。');
    }
    const base = 28 + jsonSize + offset;
    center = [0, 4, 8].map((delta) => view.getFloat32(base + delta, true));
  }
  return { glb: buffer.slice(start, start + glbSize), center };
}

// Convert relative ECEF coordinates into a local Y-up frame whose X axis is east
// and whose negative Z axis is north. Translation is immaterial in a single-tile preview.
export function localAxes(center) {
  if (!Array.isArray(center) || center.length !== 3 || !center.every(Number.isFinite)) return null;
  const [x, y, z] = center;
  const p = Math.hypot(x, y);
  const radius = Math.hypot(p, z);
  if (radius < 6_000_000 || radius > 7_000_000) return null;
  const lon = Math.atan2(y, x);
  const a = 6378137;
  const e2 = 0.00669437999014;
  let lat = Math.atan2(z, p * (1 - e2));
  for (let i = 0; i < 5; i++) {
    const sinLat = Math.sin(lat);
    const n = a / Math.sqrt(1 - e2 * sinLat ** 2);
    lat = Math.atan2(z + e2 * n * sinLat, p);
  }
  const s = Math.sin(lat), c = Math.cos(lat), sl = Math.sin(lon), cl = Math.cos(lon);
  return [
    [-sl, cl, 0],
    [c * cl, c * sl, s],
    [s * cl, s * sl, -c],
  ];
}
