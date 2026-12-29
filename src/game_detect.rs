use std::fs;
use std::path::{Path, PathBuf};

fn has_installed_game_markers(game_root: &Path, data_dir: &Path) -> bool {
    if !data_dir.is_dir() {
        return false;
    }
    // Require actual game installation markers so uninstalled/moved remnant folders
    // containing only `_jp_patch_backup` are never mistaken for an active install.
    let has_install = game_root.join("Shadowrun.exe").is_file() || data_dir.join("Managed").is_dir();
    if !has_install {
        return false;
    }
    data_dir.join("resources.assets").is_file()
        || data_dir.join("resources.assets.jp_old").is_file()
        || data_dir
            .join("_jp_patch_backup")
            .join("resources.assets")
            .is_file()
}

/// Validates that a directory is a valid Shadowrun Returns installation folder
/// (either the game root containing `Shadowrun_Data`, or `Shadowrun_Data` itself).
/// Recognizes interrupted swaps (`.jp_old`) and backups while rejecting uninstalled remnants.
pub fn normalize_game_dir(input: &Path) -> Option<PathBuf> {
    let sub_data = input.join("Shadowrun_Data");
    if has_installed_game_markers(input, &sub_data) {
        return Some(input.to_path_buf());
    }
    if input
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("Shadowrun_Data"))
        .unwrap_or(false)
    {
        if let Some(parent) = input.parent() {
            if has_installed_game_markers(parent, input) {
                return Some(parent.to_path_buf());
            }
        }
    }
    None
}

/// Attempts to locate Shadowrun Returns across Steam libraries, Epic Games, and GOG default folders.
pub fn detect_game_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    for steam_root in [
        r"C:\Program Files (x86)\Steam",
        r"C:\Program Files\Steam",
        r"D:\Steam",
        r"D:\SteamLibrary",
    ] {
        let root = PathBuf::from(steam_root);
        candidates.push(root.join("steamapps").join("common").join("Shadowrun Returns"));

        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(content) = fs::read_to_string(&vdf) {
            for lib in parse_vdf_paths(&content) {
                candidates.push(
                    PathBuf::from(lib)
                        .join("steamapps")
                        .join("common")
                        .join("Shadowrun Returns"),
                );
            }
        }
    }

    for drive in 'C'..='Z' {
        candidates.push(PathBuf::from(format!(
            "{drive}:\\SteamLibrary\\steamapps\\common\\Shadowrun Returns"
        )));
        candidates.push(PathBuf::from(format!(
            "{drive}:\\Steam\\steamapps\\common\\Shadowrun Returns"
        )));
        candidates.push(PathBuf::from(format!(
            "{drive}:\\Program Files\\Epic Games\\ShadowrunReturns"
        )));
        candidates.push(PathBuf::from(format!(
            "{drive}:\\Epic Games\\ShadowrunReturns"
        )));
        candidates.push(PathBuf::from(format!(
            "{drive}:\\GOG Games\\Shadowrun Returns"
        )));
    }

    for cand in candidates {
        if let Some(valid) = normalize_game_dir(&cand) {
            return Some(valid);
        }
    }
    None
}

fn parse_vdf_paths(vdf: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in vdf.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("\"path\"") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('"').collect();
        if parts.len() >= 4 {
            let unescaped = parts[3].replace("\\\\", "\\");
            if !unescaped.is_empty() {
                out.push(unescaped);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_parse_vdf_paths() {
        let sample = r#"
        "libraryfolders"
        {
            "0"
            {
                "path"		"C:\\Program Files (x86)\\Steam"
            }
            "1"
            {
                "path"		"D:\\SteamLibrary"
            }
        }
        "#;
        let paths = parse_vdf_paths(sample);
        assert_eq!(paths, vec![r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
    }

    #[test]
    fn test_normalize_recognizes_interrupted_jp_old_and_backup() {
        let tmp = TempDir::new().unwrap();
        let data = tmp.path().join("Shadowrun_Data");
        fs::create_dir_all(&data).unwrap();
        fs::write(tmp.path().join("Shadowrun.exe"), b"exe").unwrap();
        assert!(normalize_game_dir(tmp.path()).is_none());

        fs::write(data.join("resources.assets.jp_old"), b"x").unwrap();
        assert_eq!(normalize_game_dir(tmp.path()), Some(tmp.path().to_path_buf()));
        fs::remove_file(data.join("resources.assets.jp_old")).unwrap();

        fs::create_dir_all(data.join("_jp_patch_backup")).unwrap();
        fs::write(data.join("_jp_patch_backup").join("resources.assets"), b"x").unwrap();
        assert_eq!(normalize_game_dir(tmp.path()), Some(tmp.path().to_path_buf()));
    }

    #[test]
    fn test_normalize_rejects_uninstalled_remnant_dir() {
        let tmp = TempDir::new().unwrap();
        let bk = tmp.path().join("Shadowrun_Data").join("_jp_patch_backup");
        fs::create_dir_all(&bk).unwrap();
        fs::write(bk.join("resources.assets"), b"old backup").unwrap();
        // No Shadowrun.exe and no Managed/ folder -> must NOT be detected as an active install
        assert!(normalize_game_dir(tmp.path()).is_none());
    }
}
