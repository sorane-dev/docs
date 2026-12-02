# wgpu 3D viewport experiment

One Rust renderer and one WGSL shader draw the bundled GLB in a native winit
window or a browser canvas. The GLB is a synthetic fixture with two intersecting
boxes. The scene reader handles the vertex data, node transforms and flat
material colors needed by that fixture.

Drag to orbit, scroll to zoom, press C to toggle the X section plane, use [ and ]
to move it, or press R to reset. In the browser, click the canvas to give it
keyboard focus.

Run the following commands from this directory.

## Native

```sh
cargo run --locked
```

The window title shows the backend and the current section. The pixel test uses
an offscreen target. It compares rendered pixels with the triangles submitted
in both orders, then checks the effect of orbiting and moving the section plane.

```sh
cargo test --locked -- --ignored --nocapture
```

Set `WGPU_BACKEND=metal` on macOS or `WGPU_BACKEND=vulkan` on Linux to pick a
specific backend.

## Browser

Use the project's Rust toolchain and wasm-bindgen CLI 0.2.128.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir pkg --out-name viewport \
  target/wasm32-unknown-unknown/release/ibis-wgpu-viewport.wasm
python3 -m http.server 8796 --bind 127.0.0.1
```

Open <http://localhost:8796/> in a browser with WebGPU and check the status
under the canvas. This probe uses WebGPU. The ibisOffice Web viewer uses its
existing Three.js/WebGL path.
