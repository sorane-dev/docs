// SPDX-License-Identifier: AGPL-3.0-only
import { copyFile, mkdir } from 'node:fs/promises';

const source = new URL('../node_modules/three/', import.meta.url);
const target = new URL('../www/mesh-preview/vendor/', import.meta.url);
const files = [
  'LICENSE',
  'build/three.module.js',
  'build/three.core.js',
  'examples/jsm/controls/OrbitControls.js',
  'examples/jsm/loaders/GLTFLoader.js',
  'examples/jsm/loaders/DRACOLoader.js',
  'examples/jsm/loaders/OBJLoader.js',
  'examples/jsm/loaders/STLLoader.js',
  'examples/jsm/utils/BufferGeometryUtils.js',
  'examples/jsm/utils/SkeletonUtils.js',
  'examples/jsm/libs/draco/gltf/draco_wasm_wrapper.js',
  'examples/jsm/libs/draco/gltf/draco_decoder.wasm',
];
for (const file of files) {
  const output = new URL(file, target);
  await mkdir(new URL('./', output), { recursive: true });
  await copyFile(new URL(file, source), output);
}
