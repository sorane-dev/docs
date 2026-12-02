// SPDX-License-Identifier: AGPL-3.0-only
import { BufferAttribute, BufferGeometry, DoubleSide, Mesh, MeshStandardMaterial } from 'three';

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
        pending?.show([]);
        pending = undefined;
        loaded = false;
      }
    };
    worker.onmessage = ({ data }) => {
      if (data.kind === 'error') {
        if (data.id === undefined) failed(new Error(data.message));
        else if (pending?.id === data.id) {
          pending.show([]);
          pending = undefined;
        }
        return;
      }
      if (data.kind === 'properties') {
        if (pending?.id === data.id) {
          pending.show(data.entries);
          pending = undefined;
        }
        return;
      }
      if (data.kind !== 'mesh') return;
      loaded = true;
      clearTimeout(timeout);
      signal.removeEventListener('abort', abort);
      const geometry = new BufferGeometry();
      geometry.setAttribute('position', new BufferAttribute(data.positions, 3));
      geometry.setAttribute('normal', new BufferAttribute(data.normals, 3));
      geometry.setAttribute('color', new BufferAttribute(data.colors, 3));
      const mesh = new Mesh(geometry, new MeshStandardMaterial({ vertexColors: true, side: DoubleSide }));
      mesh.userData.ifc = {
        schema: data.schema,
        elements: data.elements,
        limited: data.limited,
        query(face, show) {
          const expressId = data.elementIds[face];
          if (!loaded || expressId === undefined) { show([]); return; }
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
