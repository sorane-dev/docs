// SPDX-License-Identifier: AGPL-3.0-only
import { ShapeUtils, Vector2 } from 'three';

const GML = new Set(['http://www.opengis.net/gml', 'http://www.opengis.net/gml/3.2']);
const XLINK = 'http://www.w3.org/1999/xlink';
const CITY = /^https?:\/\/www\.opengis\.net\/citygml\/[123]\.0$/;
const BUILDING = /^https?:\/\/www\.opengis\.net\/citygml\/building\/[123]\.0$/;
const LOD = /^lod([12])(?:Solid|MultiSolid|MultiSurface|Geometry)$/;
const SURFACES = new Set([
  'Solid', 'MultiSolid', 'CompositeSolid', 'Shell', 'exterior', 'interior',
  'MultiSurface', 'CompositeSurface', 'OrientableSurface',
  'surfaceMember', 'surfaceMembers', 'solidMember', 'solidMembers', 'baseSurface',
]);
const MAX_RING_VERTICES = 8192;

const isGml = (node, name) => GML.has(node.namespaceURI) && node.localName === name;

function gmlId(node) {
  for (const namespace of GML) {
    const id = node.getAttributeNS(namespace, 'id');
    if (id) return id;
  }
  return null;
}

function is6697(name) {
  return /^(?:EPSG:|urn:ogc:def:crs:EPSG:[^:]*:|https?:\/\/www\.opengis\.net\/def\/crs\/EPSG\/0\/)6697$/i.test(name);
}

function inherited(node, attribute) {
  for (let element = node; element; element = element.parentElement) {
    const value = element.getAttribute(attribute);
    if (value !== null) return value;
  }
  return null;
}

function localProjection() {
  let origin;
  let eastScale;
  let northScale;
  return (lat, lon, elevation) => {
    if (![lat, lon, elevation].every(Number.isFinite) || Math.abs(lat) > 90 || Math.abs(lon) > 180) {
      return null;
    }
    if (!origin) {
      origin = [lat, lon, elevation];
      // JGD2011 uses GRS80. Linearize horizontal coordinates at the first
      // accepted point and retain the source orthometric heights as Y.
      const phi = lat * Math.PI / 180;
      const e2 = 0.0066943800229;
      const d = 1 - e2 * Math.sin(phi) ** 2;
      const a = 6378137;
      eastScale = a * Math.cos(phi) / Math.sqrt(d) * Math.PI / 180;
      northScale = a * (1 - e2) / (d ** 1.5) * Math.PI / 180;
    }
    if (Math.abs(lat - origin[0]) > 0.25 || Math.abs(lon - origin[1]) > 0.25) return null;
    return [(lon - origin[1]) * eastScale, elevation - origin[2], (origin[0] - lat) * northScale];
  };
}

function samePoint(a, b) {
  return a && a.every((value, i) => value === b[i]);
}

function readRing(boundary, defaultCrs, project) {
  const ring = [...boundary.children].find((node) => isGml(node, 'LinearRing'));
  if (!ring) return null;
  const list = [...ring.children].find((node) => isGml(node, 'posList'));
  const coordinates = list ? [list] : [...ring.children].filter((node) => isGml(node, 'pos'));
  const points = [];
  for (const coordinate of coordinates) {
    const crs = inherited(coordinate, 'srsName') ?? defaultCrs;
    const dims = inherited(coordinate, 'srsDimension');
    if (!is6697(crs) || (dims !== null && dims !== '3')) return null;
    const values = coordinate.textContent.trim().split(/\s+/, MAX_RING_VERTICES * 3 + 4);
    if (values.length % 3 || (!list && values.length !== 3)) return null;
    for (let i = 0; i < values.length; i += 3) {
      const point = project(Number(values[i]), Number(values[i + 1]), Number(values[i + 2]));
      if (!point) return null;
      if (!samePoint(points.at(-1), point)) points.push(point);
      if (points.length > MAX_RING_VERTICES) return null;
    }
  }
  if (points.length < 4 || !samePoint(points[0], points.at(-1))) return null;
  return points.slice(0, -1);
}

function normalOf(points) {
  const normal = [0, 0, 0];
  for (let i = 0; i < points.length; i++) {
    const a = points[i], b = points[(i + 1) % points.length];
    normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
    normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
    normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
  }
  return normal;
}

function triangulate(rings) {
  const normal = normalOf(rings[0]);
  const abs = normal.map(Math.abs);
  const axis = abs.indexOf(Math.max(...abs));
  if (abs[axis] < 1e-9) return null;
  const u = (axis + 1) % 3, v = (axis + 2) % 3;
  const projected = rings.map((ring) => ring.map((point) => new Vector2(point[u], point[v])));
  const vertices = rings.flat();
  const faces = ShapeUtils.triangulateShape(projected[0], projected.slice(1));
  if (!faces.length) return null;
  for (const face of faces) {
    const [a, b, c] = face.map((i) => vertices[i]);
    const area = (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u]);
    if (area * normal[axis] < 0) [face[1], face[2]] = [face[2], face[1]];
  }
  return { faces, vertices };
}

function meshOf(polygon, defaultCrs, project) {
  const exterior = [...polygon.children].find((node) => isGml(node, 'exterior'));
  if (!exterior) return null;
  const interiors = [...polygon.children].filter((node) => isGml(node, 'interior'));
  const rings = [exterior, ...interiors].map((ring) => readRing(ring, defaultCrs, project));
  return rings.every(Boolean) ? triangulate(rings) : null;
}

function polygons(roots, ids) {
  const found = [];
  const visited = new Set();
  const stack = [...roots].reverse();
  let unresolved = 0;
  while (stack.length) {
    const node = stack.pop();
    if (visited.has(node)) continue;
    visited.add(node);
    if (isGml(node, 'Polygon')) {
      found.push(node);
      continue;
    }
    const href = node.getAttributeNS(XLINK, 'href');
    if (href !== null) {
      const linked = href.startsWith('#') && ids.get(href.slice(1));
      if (linked && GML.has(linked.namespaceURI)) stack.push(linked);
      else unresolved++;
      continue;
    }
    for (let i = node.children.length - 1; i >= 0; i--) {
      const child = node.children[i];
      if (isGml(child, 'Polygon') || (GML.has(child.namespaceURI) && SURFACES.has(child.localName))) {
        stack.push(child);
      }
    }
  }
  return { found, unresolved };
}

function lodRoots(building) {
  const levels = { 1: [], 2: [] };
  const add = (node) => {
    if (!BUILDING.test(node.namespaceURI)) return;
    const level = LOD.exec(node.localName)?.[1];
    if (level) levels[level].push(node);
  };
  for (const property of building.children) {
    add(property);
    if (BUILDING.test(property.namespaceURI) && property.localName === 'boundedBy') {
      for (const surface of property.children) {
        for (const geometry of surface.children) add(geometry);
      }
    }
  }
  return levels;
}

function buildingAttributes(node) {
  const entries = [['種別', node.localName]];
  const id = gmlId(node);
  if (id) entries.push(['gml:id', id]);
  const fields = new Map([
    ['name', '名称'], ['measuredHeight', '計測高さ'],
    ['storeysAboveGround', '地上階数'], ['usage', '用途コード'],
    ['yearOfConstruction', '建築年'],
  ]);
  for (const property of node.children) {
    const name = fields.get(property.localName);
    if (!name || (!GML.has(property.namespaceURI) && !BUILDING.test(property.namespaceURI))) continue;
    const value = property.textContent.trim().slice(0, 512);
    const units = property.getAttribute('uom');
    if (value) entries.push([name, units ? value + ' ' + units : value]);
  }
  return entries;
}

export function cityGmlAttributesAt(ranges, face) {
  if (!Number.isInteger(face) || face < 0) return null;
  let low = 0, high = ranges.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    if (ranges[mid].end <= face) low = mid + 1;
    else high = mid;
  }
  const range = ranges[low];
  return range && range.start <= face ? range.entries : null;
}

export function readCityGml(text, maxTriangles) {
  if (/<!DOCTYPE/i.test(text)) throw new Error('DOCTYPE を含む CityGML は開けません。');
  const doc = new DOMParser().parseFromString(text, 'application/xml');
  const root = doc.documentElement;
  if (root.localName !== 'CityModel' || !CITY.test(root.namespaceURI)) {
    throw new Error('CityGML の CityModel が見つかりません。');
  }
  const envelope = [...root.children].flatMap((node) => [...node.children])
    .find((node) => isGml(node, 'Envelope'));
  const defaultCrs = envelope?.getAttribute('srsName') ?? root.getAttribute('srsName');
  if (defaultCrs && !is6697(defaultCrs)) {
    throw new Error('CityGML は EPSG:6697 の建物に対応しています。');
  }

  const ids = new Map();
  const buildings = [];
  for (const node of root.getElementsByTagName('*')) {
    const id = gmlId(node);
    if (id) ids.set(id, ids.has(id) ? null : node);
    if (BUILDING.test(node.namespaceURI) && ['Building', 'BuildingPart'].includes(node.localName)) {
      buildings.push(node);
    }
  }
  const project = localProjection();
  const positions = [];
  const counts = { 1: 0, 2: 0 };
  const emitted = new Set();
  const attributeRanges = [];
  let skipped = 0;
  let limited = false;
  for (const building of buildings) {
    const start = positions.length / 9;
    const roots = lodRoots(building);
    for (const lod of [2, 1]) {
      const lodFaces = polygons(roots[lod], ids);
      skipped += lodFaces.unresolved;
      let accepted = false;
      for (const polygon of lodFaces.found) {
        if (emitted.has(polygon)) { accepted = true; continue; }
        const mesh = meshOf(polygon, defaultCrs, project);
        if (!mesh) { skipped++; continue; }
        if (positions.length / 9 + mesh.faces.length > maxTriangles) {
          limited = true;
          break;
        }
        for (const face of mesh.faces) {
          for (const index of face) positions.push(...mesh.vertices[index]);
        }
        emitted.add(polygon);
        accepted = true;
      }
      if (accepted) counts[lod]++;
      if (accepted || limited) break;
    }
    const end = positions.length / 9;
    if (end > start) attributeRanges.push({ start, end, entries: buildingAttributes(building) });
    if (limited) break;
  }
  if (!positions.length) {
    throw new Error('EPSG:6697 の LOD1・LOD2 建物の面を読み込めませんでした。');
  }
  return { positions: new Float32Array(positions), counts, polygons: emitted.size, skipped, limited, attributeRanges };
}
