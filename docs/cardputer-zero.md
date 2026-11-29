# soraneDocs Pocket (`sorane-pocket`) for M5Stack Cardputer Zero

`sorane-pocket` is a lightweight 320×170 subset edition of **soraneDocs**, built with **Slint** (software renderer) on top of soraneDocs's UI-independent pure-Rust document crates (`ibis-doc-service`, `ibis-formats`, `ibis-pdf`, `ibis-jtd`, `ibis-odf`).

## Why a Separate Frontend?

M5Stack Cardputer Zero runs full Debian / Raspberry Pi OS (`aarch64`) on a Raspberry Pi Compute Module 0 (RP3A0 / Cortex-A53 1 GHz, 512 MiB LPDDR2), but its hardware differs significantly from desktop Linux:

1. **GPU**: Broadcom VideoCore IV supports up to **OpenGL ES 2.0** and has **no Vulkan support**, whereas full `ibis-office-app` (GPUI + `wgpu`) targets Vulkan / GLES 3.0+.
2. **Display**: 1.9" IPS LCD at **320×170** pixels.
3. **Input**: 46-key physical matrix keyboard with **no touch screen or pointer**.
4. **Memory**: **512 MiB** shared RAM.

`sorane-pocket` avoids GPUI/`wgpu` completely by using Slint's CPU software renderer (`renderer-software`) with either `winit` (Wayland/APPLaunch or X11) or `linuxkms` (direct DRM/KMS + `libinput`), and enforces a default 16 MiB file-size guard (`SORANE_POCKET_MAX_MB`).

## Supported Formats & Editing Modes

- **View & Search**: `.md`, `.markdown`, `.txt`, `.docx`, `.xlsx`, `.csv`, `.pptx`, `.pdf`, `.jtd`/`.jtt`, `.odt`/`.ods`/`.odp`, `.hwp`/`.hwpx`, `.wpd`, `.uot`, `.epub`
- **Spreadsheet Editor (`.xlsx`, `.xlsm`, `.xlsb`)**: 4×6 cell grid + formula bar (`=SUM(...)` recalculation via `ibis-calc`), sheet switching, undo, and native `.xlsx` save.
- **Word Processor Editor (`.docx`, `.docm`)**: Paragraph/heading list, inline paragraph text editing, new paragraph insertion, undo, and native `.docx` save.
- **Presentation Editor (`.pptx`, `.pptm`, `.ppsx`)**: Slide switcher, shape text & speaker notes editing, slide insertion, undo, and native `.pptx` save.
- **Markdown / Text Editor (`.md`, `.txt`)**: Direct multi-line editing and save (other read-only formats can export a `.pocket.md` sidecar on pressing `e`).

## Keyboard Controls (46-key friendly)

### File Browser
- `↑` / `↓` or `k` / `j`: Move selection
- `Enter`: Open directory or document (`.xlsx` opens directly in Sheet Editor)
- `Backspace` / `←` / `h`: Parent directory
- `n`: Create a new `note-N.md` and open in Editor
- `q` / `Esc`: Quit

### Document Viewer
- `↑` / `↓` or `k` / `j`: Scroll line by line
- `PgUp` / `PgDn` or `u` / `d` / `Space`: Page scroll
- `←` / `→` or `h` / `l`: Previous / Next section (PDF page, PPTX slide, XLSX sheet, or Markdown chunk)
- `/`: Open inline search (`Enter` to jump, `n` for next hit, `Esc` to close)
- `e`: Switch to Editor (DOCX/PPTX/XLSX native editor, Markdown editor, or `.pocket.md` sidecar)
- `Esc` / `Backspace` / `q`: Back to Browser

### Sheet Editor (XLSX)
- `↑` / `↓` / `←` / `→` (or `k`/`j`/`h`/`l`): Move active cell
- `Enter` or `e`: Edit cell value / formula in formula bar (`Enter` to commit & recalculate, `Esc` to cancel)
- `[` / `]`: Previous / Next sheet
- `u`: Undo
- `s` or `Ctrl+S`: Save `.xlsx`
- `Esc` / `q`: Back to Browser

### DOCX & PPTX Editors
- `↑` / `↓` (or `k` / `j`): Select paragraph (DOCX) or shape / speaker notes (PPTX)
- `←` / `→` (or `h` / `l`): Previous / Next slide (PPTX)
- `Enter` or `e`: Edit selected text (`Enter` to commit, `Esc` to cancel)
- `n` / `a`: Insert new paragraph (DOCX) or add slide (PPTX)
- `u`: Undo
- `s` or `Ctrl+S`: Save `.docx` / `.pptx`
- `Esc` / `q`: Back to Browser

## Building & Running

### Desktop 320×170 Simulator (x86_64 Linux)
```bash
cargo run -p sorane-pocket -- [optional_path]
cargo test -p sorane-pocket
```

### Cross-Build & `.deb` Packaging for Cardputer Zero (`arm64`)
```bash
crates/sorane-pocket/packaging/cardputer-zero/build-cardputer-zero.sh
# Or with direct DRM/KMS backend enabled:
crates/sorane-pocket/packaging/cardputer-zero/build-cardputer-zero.sh --linuxkms
```

## Cardputer Zero UX Features

- **Built-in Micro-IME (`Ctrl+J` / `Alt+Space`)**: Romaji-to-Kana/Kanji input engine using the 18px footer as an inline candidate bar (`Space`/`Tab` to convert, `1`–`4` or `Enter` to commit). Works everywhere (including `linuxkms` without Fcitx5) and auto-loads `/usr/share/skk/SKK-JISYO.*` or `~/.config/sorane-pocket/SKK-JISYO*` if present.
- **Unsaved Confirmation & Autosave**: Exiting with unsaved changes prompts `Save changes? [y]Yes [n]No [c]Cancel`. Markdown edits are continuously backed up to `$XDG_STATE_HOME/sorane-pocket/autosave/` and automatically recovered on reopen.
- **Formula Snippet Palette (`Ctrl+P` in cell edit)**: Quick-insert `=SUM(`, `=AVERAGE(`, `=IF(`, `:`, `(`, `)` with `1`–`6` on the 46-key keyboard.
- **Safe Back Shortcut (`Ctrl+[`)**: Avoids triggering APPLaunch's 3-second `Esc` long-press force-quit gesture.
- **HDMI Responsive Layout**: Scales cleanly from 320×170 up to 1080p external displays.

