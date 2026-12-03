// SPDX-License-Identifier: AGPL-3.0-only
import {
  Box3, Color, DirectionalLight, HemisphereLight, Matrix4, PerspectiveCamera, Raycaster, Scene,
  Vector2, Vector3, WebGLCoordinateSystem, WebGLRenderer, WebGPUCoordinateSystem,
} from 'three';
import { OrbitControls } from './vendor/examples/jsm/controls/OrbitControls.js';
import { openIfc } from './ifc.js';

const MAX_TRIANGLES = 300_000;
const viewport = document.querySelector('#viewport');
const status = document.querySelector('#status');
const reset = document.querySelector('#reset');
const properties = document.querySelector('#properties');

function webGl(mesh, camera) {
  const renderer = new WebGLRenderer({ antialias: true });
  const scene = new Scene();
  scene.background = new Color(0x2c3649);
  const light = new DirectionalLight(0xffffff, 2);
  light.position.set(1, 2, 1);
  scene.add(mesh, light, new HemisphereLight(0xd8e9ff, 0x52617d, 1.6));
  let lastWidth = 0;
  let lastHeight = 0;
  let lastScale = 0;
  return {
    name: 'WebGL',
    canvas: renderer.domElement,
    draw(width, height, scale) {
      if (width !== lastWidth || height !== lastHeight || scale !== lastScale) {
        renderer.setDrawingBufferSize(width, height, scale);
        [lastWidth, lastHeight, lastScale] = [width, height, scale];
      }
      renderer.render(scene, camera);
    },
    dispose() { renderer.dispose(); renderer.forceContextLoss(); },
  };
}

async function webGpu(mesh, camera) {
  if (!navigator.gpu) return null;
  const { default: init, MeshViewport } = await import('../pkg/mesh-viewport/ibis_wgpu_viewport.js');
  await init();
  const canvas = document.createElement('canvas');
  const attributes = mesh.geometry.attributes;
  const gpu = await MeshViewport.create(
    canvas, attributes.position.array, attributes.normal.array, attributes.color.array,
    mesh.userData.ifc.elementIds,
  );
  const matrix = new Matrix4();
  const uniform = new Float32Array(16);
  return {
    name: 'WebGPU',
    canvas,
    draw(width, height, scale, selected) {
      matrix.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse).toArray(uniform);
      gpu.draw(Math.floor(width * scale), Math.floor(height * scale), uniform, selected ?? 0);
    },
    dispose() { gpu.free(); },
  };
}

function showProperties(id, entries = []) {
  properties.replaceChildren();
  properties.hidden = id === undefined;
  if (id === undefined) return;
  const part = document.createElement('strong');
  part.textContent = `部材 #${id}`;
  properties.append(part);
  for (const [name, value] of entries) {
    const row = document.createElement('div');
    row.textContent = `${name}　${value}`;
    properties.append(row);
  }
}

async function openModel(input) {
  const aborter = new AbortController();
  window.addEventListener('pagehide', () => aborter.abort(), { once: true });
  const mesh = await openIfc(input, MAX_TRIANGLES, aborter.signal);
  const info = mesh.userData.ifc;
  const bounds = new Box3().setFromObject(mesh);
  const diameter = bounds.getSize(new Vector3()).length();
  if (!Number.isFinite(diameter) || diameter <= 0) {
    info.dispose();
    throw new Error('表示できる IFC 形状がありません。');
  }

  // A local center keeps the view stable even when the IFC has a large site offset.
  mesh.geometry.translate(...bounds.getCenter(new Vector3()).negate().toArray());
  const camera = new PerspectiveCamera(42, 1, diameter / 1000, diameter * 100);
  const controls = new OrbitControls(camera, viewport);
  controls.minDistance = diameter / 10;
  controls.maxDistance = diameter * 16;
  const raycaster = new Raycaster();
  let backend;
  let selected;
  let pointerOrigin;

  function useBackend(next) {
    backend?.dispose();
    backend = next;
    viewport.replaceChildren(next.canvas);
    viewport.dataset.renderer = next.name;
    camera.coordinateSystem = next.name === 'WebGPU' ? WebGPUCoordinateSystem : WebGLCoordinateSystem;
    status.textContent = `${info.schema} · ${info.elements} 部材${info.limited ? '（一部表示）' : ''}`;
  }

  function draw() {
    const width = viewport.clientWidth;
    const height = viewport.clientHeight;
    if (!width || !height) return;
    camera.aspect = width / height;
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
    const scale = Math.min(devicePixelRatio, 2, 4096 / Math.max(width, height));
    try {
      backend.draw(width, height, scale, selected);
    } catch (error) {
      if (backend.name !== 'WebGPU') throw error;
      useBackend(webGl(mesh, camera));
      draw();
    }
  }

  try { backend = await webGpu(mesh, camera); }
  catch { /* The WebGL renderer covers unavailable or disallowed WebGPU. */ }
  // useBackend also replaces a failed context with a fresh DOM canvas.
  const initial = backend;
  backend = undefined;
  useBackend(initial ?? webGl(mesh, camera));
  const aspect = viewport.clientWidth / Math.max(1, viewport.clientHeight);
  const halfFov = Math.atan(Math.max(0.25, Math.min(aspect, 1)) * Math.tan(camera.fov * Math.PI / 360));
  const distance = diameter / (2 * Math.sin(halfFov)) * 1.12;
  camera.position.copy(new Vector3(1, 0.72, 1.15).normalize()).multiplyScalar(distance);
  controls.update();
  controls.saveState();
  controls.addEventListener('change', draw);
  reset.disabled = false;
  reset.addEventListener('click', () => controls.reset());
  viewport.addEventListener('pointerdown', (event) => {
    if (event.isPrimary && event.button === 0) pointerOrigin = [event.clientX, event.clientY];
  });
  viewport.addEventListener('pointercancel', () => { pointerOrigin = undefined; });
  viewport.addEventListener('pointerup', (event) => {
    if (!pointerOrigin || !event.isPrimary) return;
    const moved = Math.hypot(event.clientX - pointerOrigin[0], event.clientY - pointerOrigin[1]);
    pointerOrigin = undefined;
    if (moved > 5) return;
    const rect = viewport.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    raycaster.setFromCamera(new Vector2(
      (event.clientX - rect.x) / rect.width * 2 - 1,
      1 - (event.clientY - rect.y) / rect.height * 2,
    ), camera);
    selected = info.select(raycaster.intersectObject(mesh)[0]?.faceIndex);
    showProperties(selected);
    const part = selected;
    info.query(part, ({ entries }) => {
      if (part === selected) showProperties(part, entries);
    });
    draw();
  });
  const resize = new ResizeObserver(draw);
  resize.observe(viewport);
  window.addEventListener('pagehide', () => {
    resize.disconnect();
    controls.dispose();
    backend.dispose();
    info.dispose();
    mesh.geometry.dispose();
    mesh.material.dispose();
  }, { once: true });
  draw();
}

function openFromParent(event) {
  if (event.source !== parent || event.origin !== location.origin || event.data?.type !== 'sorane-open-ifc'
      || !(event.data.input instanceof ArrayBuffer)) return;
  window.removeEventListener('message', openFromParent);
  window.addEventListener('dragover', (drag) => {
    if (drag.dataTransfer?.types.includes('Files')) drag.preventDefault();
  });
  window.addEventListener('drop', (drop) => {
    if (!drop.dataTransfer?.types.includes('Files')) return;
    drop.preventDefault();
    parent.dispatchEvent(new DragEvent('drop', { dataTransfer: drop.dataTransfer }));
  });
  openModel(event.data.input).catch((error) => {
    status.textContent = error instanceof Error ? error.message : String(error);
  });
}
window.addEventListener('message', openFromParent);
