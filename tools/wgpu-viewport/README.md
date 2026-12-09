# wgpu 3D viewport experiment

One Rust renderer and one WGSL shader draw a GLB in a native winit window or
a browser canvas. The default scene is a synthetic fixture with two intersecting
boxes. The reader accepts embedded triangle meshes up to 64 MiB and 1 million
expanded triangles, with node transforms, vertex normals and base or vertex
colors. It centers and scales the scene to fit, so the section coordinate uses
normalized scene units. Textures, animation and source-format metadata are
outside the scope of this probe.

Drag to orbit, scroll to zoom, press C to toggle the X section plane, use [ and ]
to move it, R to reset, or P to export a PNG. In the browser, click the canvas to give it
keyboard focus.

This standalone tool provides repeatable measurements for GPU composition, selection
and capture. The app's IFC previews are implemented separately in
[`crates/ibis-wgpu-viewport`](../../crates/ibis-wgpu-viewport) and the Web workspace.

Run the following commands from this directory.

## Native

```sh
cargo run --locked
cargo run --locked --release -- /path/to/model.glb
cargo run --locked --release -- --benchmark /path/to/model.glb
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
under the canvas. Put a test GLB in the ignored `data/` directory and open
<http://localhost:8796/?model=data/model.glb>. Append `&benchmark=1` to run the
same benchmark as the native command. The Web probe uses WebGPU.

## Benchmark

The camera orbits for 30 warmup frames and 120 measured frames. The second half
of the measured frames moves an X clipping plane. The result reports the p50
and p95 intervals between presented redraws and the wall time of the draw call,
including surface acquisition and presentation. The wall time can include
waiting for a drawable. These measurements exclude GLB decoding, GPU timestamps,
and display latency.

For the real-data run, the existing
[CityGML and IFC readers](https://github.com/sorane-dev/docs/tree/b50862b61474aba467334470deb2ae68ec8e51b4/www/mesh-preview)
were used to generate Three.js meshes. The Three.js GLTFExporter exported those
meshes to binary glTF. For CityGML, the GLB contains positions and a flat base
color, and the Rust reader derives the triangle normals. The IFC GLBs preserve
positions, normals and vertex colors. The original samples and derived GLBs
are kept outside Git.

- [PLATEAU Edogawa 2025, building mesh 53394649](https://assets.cms.plateau.reearth.io/assets/e6/75f5f9-3352-4d80-a79c-3a2421f75d5a/13123_edogawa-ku_pref_2025_citygml_1_op/udx/bldg/53394649_bldg_6697_op.gml)
  used 4,500 LOD1 and 50 LOD2 buildings or building parts.
- [Duplex Apartment IFC](https://github.com/buildingsmart-community/Community-Sample-Test-Files/blob/7ddf57a201f88a0c213d5322b02ed15e94a60a40/IFC%202.3.0.1%20%28IFC%202x3%29/Duplex%20Apartment/Duplex_A_20110907.ifc)
  produced 215 mesh-bearing elements.
- [Schependomlaan IFC](https://github.com/buildingsmart-community/Community-Sample-Test-Files/blob/31eb1dd0a0406fb9ebf0ebd823b48e1ec95afc08/IFC%202.3.0.1%20%28IFC%202x3%29/Schependomlaan/Design%20model%20IFC/IFC%20Schependomlaan.ifc)
  produced 3,504 mesh-bearing elements.

The Apple M3 run used 1600 × 1040 physical pixels. Each range is the observed p95 frame intervals in milliseconds at that
resolution across two or more runs.

| Model | Triangles | Metal p95 (ms) | Chrome WebGPU p95 (ms) |
| --- | ---: | ---: | ---: |
| Duplex Apartment | 26,774 | 17.12–17.13 | 17.00–17.30 |
| Edogawa | 86,664 | 17.08–17.21 | 17.10–17.90 |
| Schependomlaan | 261,321 | 16.78–17.08 | 17.00–18.30 |

On an Ubuntu ARM64 VM using Mesa llvmpipe and X11 at 800 × 520, the Vulkan
run presented both Edogawa and Schependomlaan. The p95 frame intervals were
19.32 and 49.34 ms respectively. Windows passed the x86_64 MSVC target check.

## IFC selection experiment

Click an IFC part to highlight it and inspect its IFC type, Express ID,
GlobalId, name and other available basic attributes. In the native probe the
window title shows the identity and the terminal prints the attributes. The
browser displays them below the canvas. A click uses the nearest surface
remaining after the same section plane used for drawing.

For the two IFC samples above, the conversion grouped the existing IFC worker's
triangles by their source Express ID and exported each group as a GLB mesh
node. Node extras carry the source identity. In Three.js, set
`mesh.userData.ibisIfc` before GLTFExporter so the value ends up in
`node.extras.ibisIfc`. It contains `expressId`, `globalId`, `type` and, when
available, `name`, `tag`, `description` and `objectType`. The same Express ID
can appear on several nodes when their attributes agree. Basic IFC attributes travel with the GLB. The original IFC supplies the
property sets when opened alongside the GLB.

For a manual check with the converted models, click the center of the canvas
and repeat after pressing C. Duplex changes from exterior wall #5498 to party
wall #4465. Schependomlaan changes from roof covering #860975 to floor slab
#603896. The browser check compared the selected IDs and basic attributes of
71 distinct parts with IfcOpenShell reading the original IFC files.


## Original IFC properties and PNG

Install the optional IFC reader from this directory before querying property
sets. The same web-ifc dependency handles the source in a browser worker and
in a local Node process launched by the native probe.

```sh
npm ci --ignore-scripts
cargo run --locked --release -- --ifc /path/to/source.ifc --png /path/to/view.png /path/to/model.glb
```

For the Web build put both inputs in `data/` and open
<http://localhost:8796/?model=data/model.glb&ifc=data/source.ifc>. Select a part
to query the original file. Both the Express ID and GlobalId must match.
The viewer lists readable scalar, list and enumerated properties from
occurrence and type property sets. On the desktop it prints them to the
terminal.

Press C, select a part, then press P. The same renderer draws the current
camera, section and part highlight into the PNG. The output uses the viewport's
physical pixel size, up to 4096 pixels per side. PNG text metadata includes
the section X coordinate and the selected Express ID and GlobalId when present.
The native probe saves to `--png` (default `viewport.png`) and preserves a file
already at that path. The browser downloads `viewport.png`.

For Schependomlaan, the center click after C selects slab #603896. Its
`Pset_SlabCommon` contains `LoadBearing: true` and `IsExternal: false`. Duplex
selects party wall #4465 and retrieves `Pset_WallCommon` from the source IFC.

## macOS GPUI composition experiment

From the repository root, initialize the three pinned submodules:

```sh
git submodule update --init forks/gpui-pre forks/gpui-pre-apple forks/gpui-pre-macos
```

Then run from `tools/wgpu-viewport`:

```sh
WGPU_BACKEND=metal cargo run --locked --release --manifest-path gpui-composition/Cargo.toml
WGPU_BACKEND=metal cargo run --locked --release --manifest-path gpui-composition/Cargo.toml -- \
  --benchmark data/schependomlaan-selection.glb
```

The GPUI window uses the same renderer and WGSL as the winit window and the
browser. It draws to an offscreen BGRA texture, waits for the texture readback,
then displays the bytes through the public `Window::paint_image` API. Click
**Section off** to activate the section, click an IFC part to log its Express
ID, and drag to orbit. **Toggle overlay** places a GPUI panel over the image and
blocks clicks behind it. Resizing recomputes the physical pixel dimensions
from the GPUI layout and its scale factor. The probe caches the last frame at rest.

A macOS check dispatched mouse events through GPUI and rendered the resulting
GPUI scene to an image. With Schependomlaan, clipping and a center click
selected slab #603896. The overlay drew above the viewport and consumed a
click without changing selection. Dragging changed the rendered camera.
Resizing at 2× changed the render target
from 1600 × 1042 to 1440 × 920. The check used GPUI event injection and
offscreen capture. macOS system input and on-screen capture remain open.

Both probes used a 30-frame warmup and the same 120-frame orbit and section
sequence in three runs per model on an Apple M3 Retina display. The winit
viewport measured 1600 × 1040 physical pixels and the GPUI viewport measured
1600 × 1042.

| Model | Triangles | winit frame interval p95 | GPUI frame interval p95 | GPUI render + readback p95 | GPUI image + atlas upload p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Duplex Apartment | 26,774 | 17.02–17.12 ms | 17.33–17.52 ms | 5.01–5.10 ms | 1.89–1.98 ms |
| Schependomlaan | 261,321 | 17.07–17.10 ms | 17.36–17.62 ms | 7.33–8.26 ms | 1.97–2.13 ms |

These are wall times. The GPUI draw waits on the UI thread, allocates temporary
targets and copies about 6.4 MiB of pixel data per updated frame before the
atlas upload. The last column ends when `paint_image` returns. It excludes
GPUI's final Metal composition and display latency. Similar frame intervals
at 60 Hz leave the UI-thread cost visible. A repeat with the final locked GPUI
build produced 17.04 ms frame interval p95 and 7.37 ms render plus readback
p95 for Schependomlaan. Larger windows, document editing
alongside the viewport and additional monitors need their own measurements.

## 3D integration plan

1. **Share the scene and renderer.** Keep the camera, depth test, section
   plane, picking, highlight and snapshot in Rust/WGSL. Keep the window,
   input routing, device/surface lifetime and UI in each host. Treat GLB as
   the experiment's transport. The product scene needs explicit units, source
   coordinates and a local origin, plus stable source identifiers for
   selection. Keep IFC properties in the source reader, keyed by document and
   source identity. The external Node process used by this experiment is a
   verification aid.
2. **Open local IFC as a 3D tab or a full-screen viewer inside the app.**
   Keep the source IFC associated with its inspection view across navigation
   and reuse the editor’s existing picture insertion command for PNG capture.
   On the Web, mount an HTML canvas inside the current page and use the
   workspace tab to control its visibility, focus and size. The existing
   prototype already binds a supplied canvas. Try WebGPU on a usable adapter
   and use the existing Three.js/WebGL viewer on initialization failure.
   Qualify Android Chrome and iPhone/iPad Safari with touch, tab changes,
   orientation and background/foreground transitions.
   For the native Android and iOS apps, first evaluate a full-screen viewer
   within the current Activity or view controller. An Android Surface and
   an iOS Metal layer are candidates for the native wgpu target. Check
   surface recreation, memory limits and return to the original document.
   The independent desktop winit window remains the benchmark baseline and
   a possible detached view. Windows/D3D12 and Linux Vulkan on hardware
   remain desktop release gates.
3. **Use CPU composition for static previews and bounded experiments.** It
   allows ordinary GPUI layout, overlays and input routing. For a native
   interactive viewport composited inside the GPUI document area, require asynchronous producer/consumer
   synchronization and bounded buffering. Test scrolling and clipping,
   popup priority, pointer capture, keyboard focus, resize and monitor scale
   changes alongside an active document. Compare UI-thread and input latency
   with the independent window before enabling continuous composition.
4. **Keep native GPU composition behind a platform adapter.** The pinned
   macOS renderer accepts two-plane full-range YCbCr through `paint_surface`.
   Zed's current implementation at
   [ce4f6196](https://github.com/zed-industries/zed/blob/ce4f6196546f5df075a4a82d6b4a7481c6e30f60/crates/gpui_apple/src/metal_renderer.rs#L1176)
   does the same. The [BGRA PR](https://github.com/zed-industries/zed/pull/61291)
   closed without merging. Continue the
   [existing upstream surface discussion](https://github.com/zed-industries/zed/discussions/64849)
   if embedded performance requires it. Confirm color format, device
   compatibility, producer completion before sampling and consumer completion
   before reuse. Each backend needs the corresponding lifetime contract.
5. **Stage support for larger and georeferenced data.** Use local CityGML or
   terrain next to validate units, local origins and shared rendering. Keep
   streamed PLATEAU tiles and point clouds on their existing paths until the
   renderer supports incremental upload, spatial indexing, LOD and bounded
   GPU memory. Treat model editing and round-trip export as separate work.
