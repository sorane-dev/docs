// SPDX-License-Identifier: AGPL-3.0-only
import {
  Box3, BufferAttribute, BufferGeometry, Color, DirectionalLight, DoubleSide, HemisphereLight, LoadingManager,
  Matrix4, Mesh, MeshStandardMaterial, PerspectiveCamera, Scene, Vector3, WebGLRenderer,
} from 'three';
import { OrbitControls } from './vendor/examples/jsm/controls/OrbitControls.js';
import { DRACOLoader } from './vendor/examples/jsm/loaders/DRACOLoader.js';
import { GLTFLoader } from './vendor/examples/jsm/loaders/GLTFLoader.js';
import { OBJLoader } from './vendor/examples/jsm/loaders/OBJLoader.js';
import { STLLoader } from './vendor/examples/jsm/loaders/STLLoader.js';
import { localAxes, unpackTile } from './plateau.js';
import { readCityGml } from './citygml.js';

const SAMPLE = 'https://assets.cms.plateau.reearth.io/assets/3f/e07412-5455-40c0-9f64-2ac43086a209/13101_chiyoda-ku_pref_2025_citygml_1_op_bldg_3dtiles_13101_chiyoda-ku_lod1/data/data11.b3dm';
const MAX_BYTES = 32 * 1024 * 1024;
const MAX_TRIANGLES = 250_000;
const viewport = document.querySelector('#viewport');
const file = document.querySelector('#file');
const sample = document.querySelector('#sample');
const reset = document.querySelector('#reset');
const status = document.querySelector('#status');

function dispose(root) {
  const resources = new Set();
  root.traverse((object) => {
    if (object.geometry) resources.add(object.geometry);
    if (!object.material) return;
    for (const material of [object.material].flat()) {
      for (const value of Object.values(material)) {
        if (value?.isTexture) resources.add(value);
      }
      resources.add(material);
    }
  });
  for (const resource of resources) resource.dispose();
}

function renderer() {
  const renderer = new WebGLRenderer({ antialias: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  viewport.append(renderer.domElement);
  const scene = new Scene();
  scene.background = new Color(0x151e2a);
  const camera = new PerspectiveCamera(42, 1, 0.01, 100);
  const controls = new OrbitControls(camera, renderer.domElement);
  const light = new DirectionalLight(0xffffff, 2);
  light.position.set(1, 2, 1);
  scene.add(light, new HemisphereLight(0xd8e9ff, 0x52617d, 1.6));
  const draw = () => renderer.render(scene, camera);
  controls.addEventListener('change', draw);
  new ResizeObserver(() => {
    const width = viewport.clientWidth;
    const height = viewport.clientHeight;
    if (!width || !height) return;
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    camera.updateProjectionMatrix();
    draw();
  }).observe(viewport);

  let current;
  return {
    show(object, bounds) {
      const size = bounds.getSize(new Vector3()).length();
      const center = bounds.getCenter(new Vector3());
      const fieldOfView = Math.atan(Math.min(camera.aspect, 1) * Math.tan(camera.fov * Math.PI / 360));
      const distance = size / (2 * Math.sin(fieldOfView)) * 1.12;
      camera.near = size / 1000;
      camera.far = distance * 25;
      camera.updateProjectionMatrix();
      controls.minDistance = size / 10;
      controls.maxDistance = distance * 10;
      controls.target.copy(center);
      camera.position.copy(center).addScaledVector(new Vector3(1, 0.72, 1.15).normalize(), distance);
      if (current) {
        scene.remove(current);
        dispose(current);
      }
      current = object;
      scene.add(current);
      controls.update();
      controls.saveState();
      draw();
    },
    reset: () => controls.reset(),
  };
}

const localAssets = new LoadingManager();
localAssets.setURLModifier((url) => {
  if (/^(blob|data):/i.test(url)) return url;
  throw new Error('外部参照を含む GLB はプレビューできません。');
});
const draco = new DRACOLoader()
  .setDecoderPath(new URL('./vendor/examples/jsm/libs/draco/gltf/', import.meta.url).href)
  .setWorkerLimit(1);
const gltfLoader = new GLTFLoader(localAssets).setDRACOLoader(draco);
gltfLoader.register(() => ({ name: 'CESIUM_RTC' }));

async function loadMesh(input, extension) {
  if (!input.byteLength || input.byteLength > MAX_BYTES) {
    throw new Error('32 MiB以下のファイルを選んでください。');
  }
  if (extension === 'gml' || extension === 'citygml') {
    const { positions, ...summary } = readCityGml(new TextDecoder().decode(input), MAX_TRIANGLES);
    const geometry = new BufferGeometry();
    geometry.setAttribute('position', new BufferAttribute(positions, 3));
    geometry.computeVertexNormals();
    const mesh = new Mesh(geometry, new MeshStandardMaterial({ color: 0xb5cbe3, side: DoubleSide }));
    mesh.userData.cityGml = summary;
    return mesh;
  }
  if (extension === 'obj') return new OBJLoader().parse(new TextDecoder().decode(input));
  if (extension === 'stl') {
    return new Mesh(new STLLoader().parse(input), new MeshStandardMaterial({ color: 0xb5cbe3 }));
  }
  if (extension !== 'glb' && extension !== 'b3dm') {
    throw new Error('CityGML・B3DM・GLB・OBJ・STLを選んでください。');
  }
  const { glb, center } = extension === 'b3dm' ? unpackTile(input) : { glb: input };
  if (new TextDecoder().decode(glb.slice(0, 4)) !== 'glTF') throw new Error('GLB ヘッダーが不正です。');
  const result = await gltfLoader.parseAsync(glb, '');
  if (extension === 'b3dm') {
    const axes = localAxes(center ?? result.parser.json.extensions?.CESIUM_RTC?.center);
    if (axes) {
      const orientation = new Matrix4().set(
        ...axes[0], 0, ...axes[1], 0, ...axes[2], 0, 0, 0, 0, 1,
      );
      result.scene.applyMatrix4(orientation.multiply(new Matrix4().makeRotationX(Math.PI / 2)));
    }
  }
  return result.scene;
}

function geometrySummary(root) {
  let count = 0;
  root.traverse((object) => {
    if (object.isMesh && object.geometry) {
      const vertices = object.geometry.index?.count ?? object.geometry.getAttribute('position')?.count ?? 0;
      count += Math.floor(vertices / 3) * (object.isInstancedMesh ? object.count : 1);
    }
  });
  if (!(count > 0 && count <= MAX_TRIANGLES)) {
    throw new Error('三角形を描画できません。プレビューの上限は25万面です。');
  }
  const bounds = new Box3().setFromObject(root, true);
  const size = bounds.getSize(new Vector3()).length();
  if (!Number.isFinite(size) || size <= 0) throw new Error('モデルの座標範囲が不正です。');
  return { count: Math.floor(count), bounds };
}

async function setup() {
  const view = renderer();
  reset.addEventListener('click', view.reset);
  let generation = 0;
  let request;
  async function open(name, read) {
    const id = ++generation;
    request?.abort();
    request = new AbortController();
    status.textContent = name + ' を読み込んでいます…';
    let mesh;
    try {
      mesh = await loadMesh(await read(request.signal), name.split('.').pop().toLowerCase());
      if (generation !== id) return;
      const { count, bounds } = geometrySummary(mesh);
      const city = mesh.userData.cityGml;
      view.show(mesh, bounds);
      mesh = undefined;
      reset.disabled = false;
      status.textContent = name + ' · ' + count.toLocaleString('ja-JP') + ' 三角形';
      if (city) {
        status.textContent += ` · LOD2 ${city.counts[2]}／LOD1 ${city.counts[1]} 建物・建物部分`;
        if (city.skipped) status.textContent += ` · 未読込の面・参照 ${city.skipped} 件`;
        if (city.limited) status.textContent += ' · 表示上限に達しました';
      }
    } catch (error) {
      if (generation === id) status.textContent = '開けませんでした。' + (error instanceof Error ? error.message : String(error));
    } finally {
      if (mesh) dispose(mesh);
    }
  }
  file.addEventListener('change', () => {
    const picked = file.files?.[0];
    if (!picked) return;
    void open(picked.name, () => {
      if (picked.size > MAX_BYTES) throw new Error('32 MiB以下のファイルを選んでください。');
      return picked.arrayBuffer();
    });
    file.value = '';
  });
  sample.addEventListener('click', () => void open('PLATEAU 千代田区 LOD1 — data11.b3dm', async (signal) => {
    const response = await fetch(SAMPLE, { signal });
    if (!response.ok || Number(response.headers.get('Content-Length')) > MAX_BYTES) {
      throw new Error('PLATEAU からサンプルを取得できませんでした。');
    }
    return response.arrayBuffer();
  }));
}

setup().catch(() => {
  file.disabled = true;
  sample.disabled = true;
  status.textContent = 'この環境では WebGL 2 を利用できません。';
});
