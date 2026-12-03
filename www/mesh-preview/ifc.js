// SPDX-License-Identifier: AGPL-3.0-only
import { BufferAttribute, BufferGeometry, Color, DoubleSide, DynamicDrawUsage, Mesh, MeshStandardMaterial } from 'three';

export function openIfc(input, maxTriangles, signal) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL('./ifc-worker.js', import.meta.url), { type: 'module' });
    let queryId = 0;
    let pending;
    let loaded = false;
    const failed = (error) => {
      clearTimeout(timeout);
      signal.removeEventListener('abort', abort);
      worker.terminate();
      reject(error);
    };
    const abort = () => failed(new Error('読み込みを中止しました。'));
    const timeout = setTimeout(() => failed(new Error('IFC の形状読み込みが時間上限に達しました。')), 30_000);
    worker.onerror = () => {
      if (!loaded) failed(new Error('IFC 形状エンジンを起動できません。'));
      else {
        worker.terminate();
        pending?.show({ entries: [] });
        pending = undefined;
        loaded = false;
      }
    };
    worker.onmessage = ({ data }) => {
      if (data.kind === 'error') {
        if (data.id === undefined) failed(new Error(data.message));
        else if (pending?.id === data.id) {
          pending.show({ entries: [] });
          pending = undefined;
        }
        return;
      }
      if (data.kind === 'properties') {
        if (pending?.id === data.id) {
          pending.show(data);
          pending = undefined;
        }
        return;
      }
      if (data.kind !== 'mesh') return;
      loaded = true;
      clearTimeout(timeout);
      signal.removeEventListener('abort', abort);
      const geometry = new BufferGeometry();
      const colors = new BufferAttribute(data.colors.slice(), 3).setUsage(DynamicDrawUsage);
      const highlight = new Color(0xffa52a);
      let selected;

      function paintElement(expressId, emphasized) {
        if (expressId === undefined) return;
        let first = data.elementIds.length;
        let last = -1;
        for (let i = 0; i < data.elementIds.length; i++) {
          if (data.elementIds[i] !== expressId) continue;
          first = Math.min(first, i);
          last = i;
          if (emphasized) {
            for (let vertex = i * 3; vertex < i * 3 + 3; vertex++) {
              colors.setXYZ(vertex, highlight.r, highlight.g, highlight.b);
            }
          } else {
            colors.array.set(data.colors.subarray(i * 9, i * 9 + 9), i * 9);
          }
        }
        if (last >= first) {
          colors.addUpdateRange(first * 9, (last - first + 1) * 9);
          colors.needsUpdate = true;
        }
      }
      geometry.setAttribute('position', new BufferAttribute(data.positions, 3));
      geometry.setAttribute('normal', new BufferAttribute(data.normals, 3));
      geometry.setAttribute('color', colors);
      const mesh = new Mesh(geometry, new MeshStandardMaterial({ vertexColors: true, side: DoubleSide }));
      mesh.userData.ifc = {
        schema: data.schema,
        elementIds: data.elementIds,
        elements: data.elements,
        limited: data.limited,
        select(face) {
          const expressId = face == null ? undefined : data.elementIds[face];
          if (expressId !== selected) {
            paintElement(selected, false);
            paintElement(expressId, true);
            selected = expressId;
          }
          return expressId;
        },
        query(expressId, show) {
          if (!loaded || expressId === undefined) { show({ entries: [] }); return; }
          pending = { id: ++queryId, show };
          worker.postMessage({ kind: 'properties', id: queryId, expressId });
        },
        dispose: () => worker.terminate(),
      };
      resolve(mesh);
    };
    if (signal.aborted) { abort(); return; }
    signal.addEventListener('abort', abort, { once: true });
    worker.postMessage({ kind: 'open', input, maxTriangles }, [input]);
  });
}
