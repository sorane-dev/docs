# sorane-pocket

Lightweight **Slint** UI edition (`320×170`) of **soraneDocs** targeting handheld/embedded Linux devices such as the M5Stack Cardputer Zero.

## Modules

- `src/main.rs`: Application entry point and Slint event loop.
- `src/office.rs` / `src/doc.rs`: Compact document/spreadsheet navigation and editing backed by `ibis-formats` / `ibis-doc-model`.
- `src/ime.rs`: Compact Japanese input method handling.
- `src/autosave.rs`: Safe periodic autosave.
- `ui/app.slint`: Slint UI layout.

## Building

See [Cardputer Zero Guide](../../docs/cardputer-zero.md) and `crates/sorane-pocket/packaging/cardputer-zero/build-cardputer-zero.sh`.
