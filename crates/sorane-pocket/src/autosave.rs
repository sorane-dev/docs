// SPDX-License-Identifier: AGPL-3.0-only
//! Lightweight autosave & crash recovery for Markdown/Text documents on battery-powered devices.

use std::path::{Path, PathBuf};

fn fnv1a_hex(s: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn autosave_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("sorane-pocket/autosave");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/state/sorane-pocket/autosave");
        }
    }
    std::env::temp_dir().join("sorane-pocket-autosave")
}

fn backup_paths(dir: &Path, original: &Path) -> (PathBuf, PathBuf) {
    let key = fnv1a_hex(&original.to_string_lossy());
    (dir.join(format!("{key}.meta")), dir.join(format!("{key}.bak")))
}

pub fn write_text_backup_in(dir: &Path, original: &Path, content: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (meta, bak) = backup_paths(dir, original);
    std::fs::write(&meta, original.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    std::fs::write(&bak, content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn write_text_backup(original: &Path, content: &str) -> Result<(), String> {
    write_text_backup_in(&autosave_dir(), original, content)
}

pub fn clear_backup_in(dir: &Path, original: &Path) {
    let (meta, bak) = backup_paths(dir, original);
    let _ = std::fs::remove_file(meta);
    let _ = std::fs::remove_file(bak);
}

pub fn clear_backup(original: &Path) {
    clear_backup_in(&autosave_dir(), original);
}

pub fn read_backup_in(dir: &Path, original: &Path) -> Option<String> {
    let (meta, bak) = backup_paths(dir, original);
    let saved_path = std::fs::read_to_string(&meta).ok()?;
    if saved_path != original.to_string_lossy() {
        return None;
    }
    std::fs::read_to_string(&bak).ok()
}

pub fn read_backup(original: &Path) -> Option<String> {
    read_backup_in(&autosave_dir(), original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_and_clear_backup() {
        let dir = std::env::temp_dir().join(format!("sorane_pocket_bak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let orig = PathBuf::from("/tmp/example-note.md");

        write_text_backup_in(&dir, &orig, "# Draft\nAutosaved").unwrap();
        assert_eq!(
            read_backup_in(&dir, &orig).as_deref(),
            Some("# Draft\nAutosaved")
        );

        clear_backup_in(&dir, &orig);
        assert!(read_backup_in(&dir, &orig).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
