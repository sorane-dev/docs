// SPDX-License-Identifier: AGPL-3.0-only
import { IfcAPI, IFCOPENINGELEMENT, IFCOPENINGSTANDARDCASE, IFCSPACE, IFCSPATIALZONE } from './vendor/ifc/web-ifc-api.js';
import { Matrix3, Matrix4, Vector3 } from './vendor/build/three.module.js';

const engine = new IfcAPI();
let model = null;
const contextElements = new Set([IFCOPENINGELEMENT, IFCOPENINGSTANDARDCASE, IFCSPACE, IFCSPATIALZONE]);

function readMesh(maxTriangles) {
  const positions = [];
  const normals = [];
  const colors = [];
  const elementIds = [];
  const seen = new Set();
  const point = new Vector3();
  const normal = new Vector3();
  let limited = false;
  engine.StreamAllMeshes(model, (mesh) => {
    if (limited || contextElements.has(engine.GetLineType(model, mesh.expressID))) return;
    for (let part = 0; part < mesh.geometries.size(); part++) {
      const placed = mesh.geometries.get(part);
      const geometry = engine.GetGeometry(model, placed.geometryExpressID);
      try {
        const vertexData = engine.GetVertexArray(geometry.GetVertexData(), geometry.GetVertexDataSize());
        const indexData = engine.GetIndexArray(geometry.GetIndexData(), geometry.GetIndexDataSize());
        if (!indexData.length || indexData.length % 3 || vertexData.length % 6) continue;
        if (elementIds.length + indexData.length / 3 > maxTriangles) {
          limited = true;
          break;
        }
        const transform = new Matrix4().fromArray(placed.flatTransformation);
        const normalMatrix = new Matrix3().getNormalMatrix(transform);
        const inverted = transform.determinant() < 0;
        const color = placed.hasColor ? [placed.color.x, placed.color.y, placed.color.z] : [0.47, 0.62, 0.78];
        for (let i = 0; i < indexData.length; i += 3) {
          const indices = [indexData[i], indexData[i + 1], indexData[i + 2]];
          if (indices.some((index) => index >= vertexData.length / 6)) continue;
          if (inverted) [indices[1], indices[2]] = [indices[2], indices[1]];
          for (const index of indices) {
            const offset = index * 6;
            point.fromArray(vertexData, offset).applyMatrix4(transform);
            normal.fromArray(vertexData, offset + 3).applyNormalMatrix(normalMatrix);
            positions.push(point.x, point.y, point.z);
            normals.push(normal.x, normal.y, normal.z);
            colors.push(...color);
          }
          elementIds.push(mesh.expressID);
          seen.add(mesh.expressID);
        }
      } finally {
        geometry.delete();
      }
    }
  });
  if (!elementIds.length) throw new Error('描画できる IFC 部材がありません。');
  return {
    positions: new Float32Array(positions),
    normals: new Float32Array(normals),
    colors: new Float32Array(colors),
    elementIds: new Uint32Array(elementIds),
    schema: engine.GetModelSchema(model),
    elements: seen.size,
    limited,
  };
}

function valueOf(field) {
  const value = field?.value ?? field;
  return ['string', 'number', 'boolean'].includes(typeof value) ? String(value).slice(0, 300) : '';
}

async function properties(expressId) {
  const row = engine.GetLine(model, expressId);
  if (!row) throw new Error('部材の属性を読み込めません。');
  const part = {
    type: engine.GetNameFromTypeCode(row.type),
    globalId: valueOf(row.GlobalId),
    name: valueOf(row.Name),
  };
  const entries = [
    ['IFC型', part.type],
    ['GlobalId', part.globalId],
    ['名前', part.name],
    ['説明', valueOf(row.Description)],
    ['部材種別', valueOf(row.ObjectType)],
    ['タグ', valueOf(row.Tag)],
  ].filter(([, value]) => value);
  const psets = await engine.properties.getPropertySets(model, expressId, false, false);
  for (const set of psets.slice(0, 8)) {
    for (const ref of (set.HasProperties ?? []).slice(0, 12)) {
      const property = engine.GetLine(model, ref.value);
      const name = valueOf(property?.Name);
      const value = valueOf(property?.NominalValue);
      if (name && value) entries.push([[valueOf(set.Name), name].filter(Boolean).join(' / '), value]);
    }
  }
  return { part, entries };
}

self.onmessage = async ({ data }) => {
  try {
    if (data.kind === 'open') {
      engine.SetWasmPath(new URL('./vendor/ifc/', import.meta.url).href, true);
      await engine.Init(undefined, true);
      model = engine.OpenModel(new Uint8Array(data.input), {
        COORDINATE_TO_ORIGIN: true, MEMORY_LIMIT: 256 * 1024 * 1024,
      });
      if (model < 0 || !engine.IsModelOpen(model)) throw new Error('IFC モデルを開けません。');
      const result = readMesh(data.maxTriangles);
      const { positions, normals, colors, elementIds } = result;
      self.postMessage({ kind: 'mesh', ...result }, [
        positions.buffer, normals.buffer, colors.buffer, elementIds.buffer,
      ]);
    } else if (data.kind === 'properties') {
      const result = await properties(data.expressId);
      self.postMessage({ kind: 'properties', id: data.id, ...result });
    }
  } catch (error) {
    if (data.kind === 'open' && model !== null && model >= 0 && engine.IsModelOpen(model)) {
      engine.CloseModel(model);
    }
    self.postMessage({ kind: 'error', id: data.id, message: error instanceof Error ? error.message : String(error) });
  }
};
