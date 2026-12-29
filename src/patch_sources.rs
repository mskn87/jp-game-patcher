use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use tempfile::TempDir;
use walkdir::WalkDir;
use zip::ZipArchive;

use crate::unity_assets::{is_valid_mo_magic, validate_tex_payload};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Safety limits against corrupted archives / zip bombs
const MAX_SINGLE_ENTRY_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB per file
const MAX_TOTAL_READ_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB total extracted in memory

#[derive(Debug, Clone)]
pub struct FontKitSummary {
    pub tex_count: usize,
    pub font_m2_count: usize,
}

#[derive(Debug, Clone)]
pub struct TranslationSummary {
    pub code_name: String,
}

#[derive(Debug, Clone)]
pub enum ClassifiedSource {
    FontKit(FontKitSummary),
    TranslationPack(TranslationSummary),
}

#[derive(Debug)]
pub struct LoadedFontKit {
    pub textures: HashMap<String, Vec<u8>>,
    pub monobehaviours_m2: HashMap<usize, Vec<u8>>,
}

#[derive(Debug)]
pub struct LoadedTranslationPack {
    pub code_name: String,
    pub code_script: Vec<u8>,
    pub deadmanswitch_mo: Vec<u8>,
    pub seattle_mo: Vec<u8>,
}

/// Parses `resources_00003.-2` -> Some(3) (1-based index).
pub fn parse_m2_index(filename: &str) -> Option<usize> {
    let lower = filename.to_ascii_lowercase();
    if !lower.ends_with(".-2") {
        return None;
    }
    let stem = &filename[..filename.len() - 3];
    let num_part = stem.rsplit('_').next()?;
    let idx: usize = num_part.parse().ok()?;
    if idx >= 1 {
        Some(idx)
    } else {
        None
    }
}

fn read_bounded<R: Read>(mut reader: R, label: &str, total_budget: &mut u64) -> Result<Vec<u8>, String> {
    let cap = MAX_SINGLE_ENTRY_BYTES.min(*total_budget);
    let mut buf = Vec::new();
    let mut limited = reader.by_ref().take(cap.saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("ファイル読み込み失敗 ({label}): {e}"))?;
    if (buf.len() as u64) > MAX_SINGLE_ENTRY_BYTES {
        return Err(format!(
            "ファイルサイズが上限 (64 MB) を超えています: {label}"
        ));
    }
    if (buf.len() as u64) > *total_budget {
        return Err(
            "アーカイブの合計読み込みサイズが上限 (256 MB) を超えました。正しいパッチファイルか確認してください。"
                .to_string(),
        );
    }
    *total_budget -= buf.len() as u64;
    Ok(buf)
}

/// Extracts `.rar` / `.7z` archives using Windows built-in `tar.exe` (libarchive).
fn extract_archive_with_bsdtar(archive_path: &Path) -> Result<TempDir, String> {
    let tmp = TempDir::new().map_err(|e| format!("一時フォルダ作成失敗: {e}"))?;
    let mut cmd = Command::new("tar");
    cmd.arg("-xf").arg(archive_path).arg("-C").arg(tmp.path());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().map_err(|e| {
        format!(
            "アーカイブ解凍ツール (tar) を起動できませんでした: {e}\n手動で解凍してフォルダを選択してください。"
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "アーカイブの自動解凍に失敗しました ({})。\n手動で解凍してフォルダを選択してください。\n詳細: {}",
            archive_path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            stderr.trim()
        ));
    }
    Ok(tmp)
}

/// Collects `(normalized_rel_path, bytes)` entries from a directory, `.zip`, or `.rar`/`.7z`
/// with strict size caps against corrupted/malicious archives.
fn read_source_entries<F>(source: &Path, mut filter: F) -> Result<Vec<(String, Vec<u8>)>, String>
where
    F: FnMut(&str) -> bool,
{
    if !source.exists() {
        return Err(format!("指定されたパスが見つかりません: {}", source.display()));
    }

    let mut budget = MAX_TOTAL_READ_BYTES;

    if source.is_dir() {
        let mut results = Vec::new();
        for entry in WalkDir::new(source).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(source)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            if filter(&rel) {
                let f = File::open(entry.path())
                    .map_err(|e| format!("ファイルを開けません ({rel}): {e}"))?;
                let bytes = read_bounded(f, &rel, &mut budget)?;
                results.push((rel, bytes));
            }
        }
        return Ok(results);
    }

    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "zip" {
        let f = File::open(source).map_err(|e| format!("ZIPファイルを開けません: {e}"))?;
        let mut archive =
            ZipArchive::new(BufReader::new(f)).map_err(|e| format!("ZIP形式の解析に失敗: {e}"))?;
        let mut results = Vec::new();
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| format!("ZIPエントリ読み込み失敗: {e}"))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().replace('\\', "/");
            if filter(&name) {
                if entry.size() > MAX_SINGLE_ENTRY_BYTES {
                    return Err(format!(
                        "ZIP内ファイルサイズが上限 (64 MB) を超えています: {name}"
                    ));
                }
                let bytes = read_bounded(entry, &name, &mut budget)?;
                results.push((name, bytes));
            }
        }
        return Ok(results);
    }

    if ext == "rar" || ext == "7z" {
        let tmp = extract_archive_with_bsdtar(source)?;
        return read_source_entries(tmp.path(), filter);
    }

    Err(format!(
        "非対応のファイル形式です (.{ext})。フォルダ、.zip、または .rar を選択してください。"
    ))
}

fn filename_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn parse_font_kit_entries(entries: &[(String, Vec<u8>)]) -> Result<LoadedFontKit, String> {
    let mut textures = HashMap::new();
    let mut monobehaviours_m2 = HashMap::new();

    for (rel, bytes) in entries {
        let fname = filename_of(rel).to_string();
        let lower = fname.to_ascii_lowercase();
        if lower.ends_with(".tex") {
            validate_tex_payload(&fname, bytes)?;
            textures.insert(fname, bytes.clone());
        } else if let Some(idx) = parse_m2_index(&fname) {
            monobehaviours_m2.insert(idx, bytes.clone());
        }
    }

    if textures.is_empty() || monobehaviours_m2.is_empty() {
        return Err(format!(
            "有効なフォントキット (SR_JPFontKIT_20161225) が見つかりません（検出: .tex={}件, .-2={}件）",
            textures.len(),
            monobehaviours_m2.len()
        ));
    }

    Ok(LoadedFontKit {
        textures,
        monobehaviours_m2,
    })
}

fn parse_translation_entries(entries: &[(String, Vec<u8>)]) -> Result<LoadedTranslationPack, String> {
    let mut code_00003: Option<(String, Vec<u8>)> = None;
    let mut code_00002: Option<(String, Vec<u8>)> = None;
    let mut dms_mo: Option<(i32, Vec<u8>)> = None;
    let mut seattle_mo: Option<(i32, Vec<u8>)> = None;

    for (rel, bytes) in entries {
        let fname = filename_of(rel).to_ascii_lowercase();
        let rel_lower = rel.to_ascii_lowercase();

        if fname == "code_00003.txt" && is_valid_mo_magic(bytes) {
            code_00003 = Some(("code_00003.txt".to_string(), bytes.clone()));
        } else if fname == "code_00002.txt" && is_valid_mo_magic(bytes) {
            code_00002 = Some(("code_00002.txt".to_string(), bytes.clone()));
        } else if fname == "deadmanswitch.mo" && is_valid_mo_magic(bytes) {
            let prio = if rel_lower.contains("/fr/") { 2 } else { 1 };
            if dms_mo.as_ref().map(|(p, _)| prio > *p).unwrap_or(true) {
                dms_mo = Some((prio, bytes.clone()));
            }
        } else if fname == "seattle.mo" && is_valid_mo_magic(bytes) {
            let prio = if rel_lower.contains("/fr/") { 2 } else { 1 };
            if seattle_mo.as_ref().map(|(p, _)| prio > *p).unwrap_or(true) {
                seattle_mo = Some((prio, bytes.clone()));
            }
        }
    }

    let (code_name, code_script) = code_00003
        .or(code_00002)
        .ok_or_else(|| "翻訳パック内に有効な code_00003.txt（または code_00002.txt）が見つかりません".to_string())?;
    let deadmanswitch_mo = dms_mo
        .map(|(_, b)| b)
        .ok_or_else(|| "翻訳パック内に deadmanswitch.mo が見つかりません".to_string())?;
    let seattle_mo = seattle_mo
        .map(|(_, b)| b)
        .ok_or_else(|| "翻訳パック内に seattle.mo が見つかりません".to_string())?;

    Ok(LoadedTranslationPack {
        code_name,
        code_script,
        deadmanswitch_mo,
        seattle_mo,
    })
}

pub fn load_font_kit(source: &Path) -> Result<LoadedFontKit, String> {
    let entries = read_source_entries(source, |rel| {
        let fname = filename_of(rel).to_ascii_lowercase();
        fname.ends_with(".tex") || fname.ends_with(".-2")
    })?;
    parse_font_kit_entries(&entries)
}

pub fn inspect_font_kit(source: &Path) -> Result<FontKitSummary, String> {
    let loaded = load_font_kit(source)?;
    Ok(FontKitSummary {
        tex_count: loaded.textures.len(),
        font_m2_count: loaded.monobehaviours_m2.len(),
    })
}

pub fn load_translation_pack(source: &Path) -> Result<LoadedTranslationPack, String> {
    let entries = read_source_entries(source, |rel| {
        let fname = filename_of(rel).to_ascii_lowercase();
        fname == "code_00003.txt"
            || fname == "code_00002.txt"
            || fname == "deadmanswitch.mo"
            || fname == "seattle.mo"
    })?;
    parse_translation_entries(&entries)
}

pub fn inspect_translation_pack(source: &Path) -> Result<TranslationSummary, String> {
    let loaded = load_translation_pack(source)?;
    Ok(TranslationSummary {
        code_name: loaded.code_name,
    })
}

/// Classifies a dropped file/folder in a SINGLE archive extraction pass (avoids double RAR extraction).
pub fn inspect_dropped_source(source: &Path) -> Result<ClassifiedSource, String> {
    // Only extract/read files relevant to either pack
    let entries = read_source_entries(source, |rel| {
        let fname = filename_of(rel).to_ascii_lowercase();
        fname.ends_with(".tex")
            || fname.ends_with(".-2")
            || fname == "code_00003.txt"
            || fname == "code_00002.txt"
            || fname == "deadmanswitch.mo"
            || fname == "seattle.mo"
    })?;

    // Check translation pack first (smaller / unambiguous .mo signatures), then font kit
    if let Ok(tr) = parse_translation_entries(&entries) {
        return Ok(ClassifiedSource::TranslationPack(TranslationSummary {
            code_name: tr.code_name,
        }));
    }
    if let Ok(fk) = parse_font_kit_entries(&entries) {
        return Ok(ClassifiedSource::FontKit(FontKitSummary {
            tex_count: fk.textures.len(),
            font_m2_count: fk.monobehaviours_m2.len(),
        }));
    }

    Err(format!(
        "ドロップされた項目からフォントキット・翻訳パックのいずれも確認できませんでした: {}",
        source.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_m2_index() {
        assert_eq!(parse_m2_index("resources_00003.-2"), Some(3));
        assert_eq!(parse_m2_index("resources_00040.-2"), Some(40));
        assert_eq!(parse_m2_index("resources_00000.-2"), None);
        assert_eq!(parse_m2_index("LargeNormalCN1x_0.tex"), None);
    }

    #[test]
    fn test_read_bounded_rejects_oversized_stream() {
        let data = vec![0u8; 1024];
        let mut budget = 512u64;
        let res = read_bounded(&data[..], "oversized.bin", &mut budget);
        assert!(res.is_err());
    }
}
