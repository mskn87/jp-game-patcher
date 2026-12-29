use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::game_lang;
use crate::patch_sources::{load_font_kit, load_translation_pack};
use crate::unity_assets::{AssetReplacements, RepackStats, SerializedFileV9};

const BACKUP_DIR_NAME: &str = "_jp_patch_backup";
const BACKUP_TMP_DIR_NAME: &str = "_jp_patch_backup.tmp";
const BACKUP_META_NAME: &str = "backup_meta.json";

/// Distinguishes between "read failed / unknown", "registry value was absent", and "explicit original value".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OriginalLanguageState {
    #[default]
    Unknown,
    Absent,
    Present(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupMeta {
    pub tool_version: String,
    pub created_at_unix: u64,
    pub original_resources_sha256: String,
    pub original_resources_size: u64,
    pub original_dms_sha256: Option<String>,
    pub original_seattle_sha256: Option<String>,
    pub patched_resources_sha256: String,
    pub patched_resources_size: Option<u64>,
    pub patched_dms_sha256: Option<String>,
    pub patched_seattle_sha256: Option<String>,
    pub had_original_dms_mo: bool,
    pub had_original_seattle_mo: bool,
    pub original_language: OriginalLanguageState,
    pub language_setting_modified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchStatus {
    NotInstalled,
    Unpatched,
    PatchedWithBackup,
    BackupExistsModified,
    Interrupted,
}

#[derive(Debug, Clone)]
pub struct ApplyResult {
    pub stats: RepackStats,
    pub backup_created: bool,
    pub code_source_name: String,
    pub language_auto_configured: bool,
}

/// How `restore_backup_with_action` handles a live `resources.assets` whose SHA-256 matches
/// neither the original backup nor the last patch applied by this tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalResourcesAction {
    /// Abort without overwriting so external changes are never silently lost.
    AbortIfModified,
    /// Move the externally modified `resources.assets` to `resources.assets.external_<ts>.bak` before restoring.
    StashAndRestore,
    /// Overwrite the externally modified `resources.assets` directly (e.g., to recover a corrupted file).
    OverwriteWithoutStash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePreflight {
    pub resources_externally_modified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreResult {
    pub stashed_external_resources: Option<PathBuf>,
}

/// Abstracted language preference storage so all production language paths are unit-tested without touching real HKCU.
trait LanguageStore {
    fn read(&self) -> Result<Option<String>, String>;
    fn set_jp(&self) -> Result<(), String>;
    fn restore(&self, state: &OriginalLanguageState) -> Result<(), String>;
}

struct Win32LanguageStore;

impl LanguageStore for Win32LanguageStore {
    fn read(&self) -> Result<Option<String>, String> {
        game_lang::read_shadowrun_language()
    }

    fn set_jp(&self) -> Result<(), String> {
        game_lang::set_shadowrun_language_jp()
    }

    fn restore(&self, state: &OriginalLanguageState) -> Result<(), String> {
        match state {
            OriginalLanguageState::Unknown => Ok(()),
            OriginalLanguageState::Absent => game_lang::restore_shadowrun_language(None),
            OriginalLanguageState::Present(v) => {
                game_lang::restore_shadowrun_language(Some(v.as_str()))
            }
        }
    }
}

pub fn data_dir(game_root: &Path) -> PathBuf {
    game_root.join("Shadowrun_Data")
}

pub fn backup_dir(game_root: &Path) -> PathBuf {
    data_dir(game_root).join(BACKUP_DIR_NAME)
}

pub fn resources_path(game_root: &Path) -> PathBuf {
    data_dir(game_root).join("resources.assets")
}

fn resources_old_path(game_root: &Path) -> PathBuf {
    data_dir(game_root).join("resources.assets.jp_old")
}

fn resources_tmp_path(game_root: &Path) -> PathBuf {
    data_dir(game_root).join("resources.assets.jp_tmp")
}

pub fn dms_cn_mo_path(game_root: &Path) -> PathBuf {
    data_dir(game_root)
        .join("StreamingAssets")
        .join("ContentPacks")
        .join("dead_man_switch")
        .join("data")
        .join("loc")
        .join("cn")
        .join("deadmanswitch.mo")
}

pub fn seattle_cn_mo_path(game_root: &Path) -> PathBuf {
    data_dir(game_root)
        .join("StreamingAssets")
        .join("ContentPacks")
        .join("seattle")
        .join("data")
        .join("loc")
        .join("cn")
        .join("seattle.mo")
}

fn swap_old_path(dst: &Path) -> PathBuf {
    dst.with_extension(format!(
        "{}.jp_swap_old",
        dst.extension().and_then(|s| s.to_str()).unwrap_or("bak")
    ))
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let f = File::open(path)
        .map_err(|e| format!("ハッシュ計算のため開けません ({}): {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(1024 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("ハッシュ計算読み込み失敗: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

pub fn load_backup_meta(game_root: &Path) -> Option<BackupMeta> {
    let meta_path = backup_dir(game_root).join(BACKUP_META_NAME);
    let text = fs::read_to_string(meta_path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_backup_meta_atomic(bk_dir: &Path, meta: &BackupMeta) -> Result<(), String> {
    let meta_json =
        serde_json::to_string_pretty(meta).map_err(|e| format!("メタデータ生成失敗: {e}"))?;
    let tmp = bk_dir.join(format!("{BACKUP_META_NAME}.tmp"));
    let dst = bk_dir.join(BACKUP_META_NAME);
    fs::write(&tmp, meta_json).map_err(|e| format!("メタデータ一時書き込み失敗: {e}"))?;
    replace_file_safely(&tmp, &dst)
        .map_err(|e| format!("バックアップ管理情報の保存に失敗: {e}"))?;
    Ok(())
}

/// Replaces `dst` with `src` safely on Windows (handles existing `dst`, rejects directory targets).
fn replace_file_safely(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.is_dir() {
        return Err(format!(
            "配置先がディレクトリのため上書きできません ({})",
            dst.display()
        ));
    }
    if !dst.exists() {
        fs::rename(src, dst)
            .map_err(|e| format!("ファイル配置失敗 ({}): {e}", dst.display()))?;
        return Ok(());
    }
    let old = swap_old_path(dst);
    if old.exists() {
        let _ = fs::remove_file(&old);
    }
    fs::rename(dst, &old).map_err(|e| {
        format!(
            "既存ファイルの退避に失敗 ({} — ゲーム起動中または権限不足の可能性があります): {e}",
            dst.display()
        )
    })?;
    if let Err(e) = fs::rename(src, dst) {
        let _ = fs::rename(&old, dst);
        return Err(format!("新ファイルの配置に失敗 ({}): {e}", dst.display()));
    }
    let _ = fs::remove_file(&old);
    Ok(())
}

fn absent_marker_path(dst: &Path) -> PathBuf {
    dst.with_extension(format!(
        "{}.jp_absent",
        dst.extension().and_then(|s| s.to_str()).unwrap_or("bak")
    ))
}

/// Swaps `src` into `dst`, keeping either the previous live file at `stash_old`
/// OR a `.jp_absent` marker containing `pending_sha` if `dst` did not exist pre-commit (Review5 #2).
fn swap_keeping_stash(
    src: &Path,
    dst: &Path,
    stash_old: &Path,
    pending_sha: &str,
) -> Result<bool, String> {
    if dst.is_dir() {
        return Err(format!(
            "配置先がディレクトリのため上書きできません ({})",
            dst.display()
        ));
    }
    let absent_marker = absent_marker_path(dst);
    let _ = fs::remove_file(stash_old);
    let _ = fs::remove_file(&absent_marker);

    let had_prev = if dst.exists() {
        fs::rename(dst, stash_old).map_err(|e| {
            format!(
                "既存ファイルの退避に失敗 ({} — ゲーム起動中または権限不足の可能性があります): {e}",
                dst.display()
            )
        })?;
        true
    } else {
        fs::write(&absent_marker, pending_sha.as_bytes())
            .map_err(|e| format!("退避マーカー作成失敗 ({}): {e}", absent_marker.display()))?;
        false
    };
    if let Err(e) = fs::rename(src, dst) {
        if had_prev {
            let _ = fs::rename(stash_old, dst);
        } else {
            let _ = fs::remove_file(&absent_marker);
        }
        return Err(format!("新ファイルの配置に失敗 ({}): {e}", dst.display()));
    }
    Ok(had_prev)
}

/// Restores a single file from its pre-commit `stash_old` (or removes `dst` if it did not exist pre-commit).
fn rollback_stashed_file(
    dst: &Path,
    stash_old: &Path,
    had_prev: bool,
    label: &str,
) -> Result<(), String> {
    let absent_marker = absent_marker_path(dst);
    if had_prev {
        if !stash_old.is_file() {
            return Err(format!("ロールバック用の退避ファイルが見つかりません ({label})"));
        }
        if dst.is_file() {
            fs::remove_file(dst)
                .map_err(|e| format!("ロールバック時の {label} 削除失敗: {e}"))?;
        }
        fs::rename(stash_old, dst)
            .map_err(|e| format!("ロールバック時の {label} 戻し失敗: {e}"))?;
    } else {
        remove_file_strict_if_exists(dst, label)?;
        let _ = fs::remove_file(&absent_marker);
    }
    Ok(())
}

/// Meta-aware recovery for a single committed target file (Review4 #1):
/// Never deletes a `.jp_old` stash until confirming `live` matches the committed hash in `backup_meta.json`.
fn recover_committed_file(
    live: &Path,
    old: &Path,
    expected_sha: Option<&str>,
    label: &str,
) -> Result<bool, String> {
    let absent_marker = absent_marker_path(live);

    if !live.is_file() && old.is_file() {
        fs::rename(old, live)
            .map_err(|e| format!("中断された {label} の復旧に失敗しました: {e}"))?;
        let _ = fs::remove_file(&absent_marker);
        return Ok(true);
    }

    if live.is_file() && old.is_file() {
        let live_matches_meta = match expected_sha {
            Some(exp) if !exp.is_empty() => sha256_file(live).map(|s| s == exp).unwrap_or(false),
            _ => false,
        };
        if live_matches_meta {
            // Commit already persisted to backup_meta.json; safe to clean up pre-commit stash
            let _ = fs::remove_file(old);
            let _ = fs::remove_file(&absent_marker);
            return Ok(false);
        } else {
            // Uncommitted new file from interrupted commit -> roll back to pre-commit stash!
            fs::remove_file(live)
                .map_err(|e| format!("未完了の {label} 削除に失敗しました: {e}"))?;
            fs::rename(old, live)
                .map_err(|e| format!("中断前の {label} へのロールバックに失敗しました: {e}"))?;
            let _ = fs::remove_file(&absent_marker);
            return Ok(true);
        }
    }

    if absent_marker.is_file() {
        if live.is_file() {
            let live_sha = sha256_file(live)?;
            let live_matches_meta = match expected_sha {
                Some(exp) if !exp.is_empty() => live_sha == exp,
                _ => false,
            };
            if live_matches_meta {
                // Commit already persisted; remove stale marker.
                let _ = fs::remove_file(&absent_marker);
                return Ok(false);
            }
            // Review5 #2: Only delete `live` if the marker proves `live` is our own uncommitted staged file.
            let marker_sha = fs::read_to_string(&absent_marker)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            if marker_sha.as_deref() == Some(live_sha.as_str()) {
                fs::remove_file(live)
                    .map_err(|e| format!("未完了の {label} 削除に失敗しました: {e}"))?;
                let _ = fs::remove_file(&absent_marker);
                return Ok(true);
            }
            // Otherwise `live` was placed externally; preserve it and clear only the stale marker.
            let _ = fs::remove_file(&absent_marker);
            return Ok(false);
        }
        let _ = fs::remove_file(&absent_marker);
    }

    Ok(false)
}

/// Recovers from an interrupted previous swap in strict metadata-first order (Review4 #1).
pub fn recover_interrupted_swap(game_root: &Path) -> Result<bool, String> {
    let mut recovered = false;

    // 1. Recover backup_meta.json FIRST so subsequent file recovery knows the committed hashes
    let bk_dir = backup_dir(game_root);
    let meta_live = bk_dir.join(BACKUP_META_NAME);
    let meta_old = swap_old_path(&meta_live);
    let meta_tmp = bk_dir.join(format!("{BACKUP_META_NAME}.tmp"));
    if !meta_live.is_file() && meta_old.is_file() {
        fs::rename(&meta_old, &meta_live)
            .map_err(|e| format!("中断された {BACKUP_META_NAME} の復旧に失敗しました: {e}"))?;
        recovered = true;
    } else if meta_live.is_file() && meta_old.is_file() {
        let _ = fs::remove_file(&meta_old);
    }
    if meta_tmp.is_file() {
        let _ = fs::remove_file(&meta_tmp);
    }

    let meta = load_backup_meta(game_root);
    let expected_res_sha = meta.as_ref().map(|m| {
        if m.patched_resources_sha256.is_empty() {
            m.original_resources_sha256.as_str()
        } else {
            m.patched_resources_sha256.as_str()
        }
    });
    let expected_dms_sha = meta.as_ref().and_then(|m| {
        if m.patched_resources_sha256.is_empty() {
            m.original_dms_sha256.as_deref()
        } else {
            m.patched_dms_sha256.as_deref()
        }
    });
    let expected_sea_sha = meta.as_ref().and_then(|m| {
        if m.patched_resources_sha256.is_empty() {
            m.original_seattle_sha256.as_deref()
        } else {
            m.patched_seattle_sha256.as_deref()
        }
    });

    // 2. Recover resources.assets using committed metadata hash
    if recover_committed_file(
        &resources_path(game_root),
        &resources_old_path(game_root),
        expected_res_sha,
        "resources.assets",
    )? {
        recovered = true;
    }

    // 3. Recover .mo files using committed metadata hashes
    let dms_live = dms_cn_mo_path(game_root);
    let dms_old = dms_live.with_extension("mo.jp_old");
    if recover_committed_file(&dms_live, &dms_old, expected_dms_sha, "deadmanswitch.mo")? {
        recovered = true;
    }
    if recover_committed_file(
        &dms_live,
        &swap_old_path(&dms_live),
        expected_dms_sha,
        "deadmanswitch.mo",
    )? {
        recovered = true;
    }

    let sea_live = seattle_cn_mo_path(game_root);
    let sea_old = sea_live.with_extension("mo.jp_old");
    if recover_committed_file(&sea_live, &sea_old, expected_sea_sha, "seattle.mo")? {
        recovered = true;
    }
    if recover_committed_file(
        &sea_live,
        &swap_old_path(&sea_live),
        expected_sea_sha,
        "seattle.mo",
    )? {
        recovered = true;
    }

    // 4. Clean up orphaned staging temp files/dirs
    let tmp_res = resources_tmp_path(game_root);
    if tmp_res.is_file() {
        let _ = fs::remove_file(&tmp_res);
    }
    let tmp_dms = dms_live.with_extension("mo.jp_tmp");
    if tmp_dms.is_file() {
        let _ = fs::remove_file(&tmp_dms);
    }
    let tmp_sea = sea_live.with_extension("mo.jp_tmp");
    if tmp_sea.is_file() {
        let _ = fs::remove_file(&tmp_sea);
    }
    let tmp_bk = data_dir(game_root).join(BACKUP_TMP_DIR_NAME);
    if tmp_bk.is_dir() {
        let _ = fs::remove_dir_all(&tmp_bk);
    }

    Ok(recovered)
}

/// Fast UI status check (accurately detects interrupted swaps, meta interrupts, and Steam verify reverts).
pub fn quick_patch_status(game_root: &Path) -> PatchStatus {
    let live_res = resources_path(game_root);
    let old_res = resources_old_path(game_root);
    let bk_dir = backup_dir(game_root);
    let bk_res = bk_dir.join("resources.assets");
    let meta_live = bk_dir.join(BACKUP_META_NAME);
    let meta_old = swap_old_path(&meta_live);

    if !live_res.is_file() {
        if old_res.is_file() || bk_res.is_file() {
            return PatchStatus::Interrupted;
        }
        return PatchStatus::NotInstalled;
    }

    if !meta_live.is_file() && meta_old.is_file() {
        return PatchStatus::Interrupted;
    }

    if !bk_res.is_file() {
        return PatchStatus::Unpatched;
    }

    let Some(meta) = load_backup_meta(game_root) else {
        return PatchStatus::BackupExistsModified;
    };

    if meta.patched_resources_sha256.is_empty() {
        return PatchStatus::BackupExistsModified;
    }

    let Ok(live_len) = fs::metadata(&live_res).map(|m| m.len()) else {
        return PatchStatus::BackupExistsModified;
    };

    if !dms_cn_mo_path(game_root).is_file() || !seattle_cn_mo_path(game_root).is_file() {
        return PatchStatus::BackupExistsModified;
    }

    if let Some(patched_len) = meta.patched_resources_size {
        if live_len == patched_len {
            PatchStatus::PatchedWithBackup
        } else {
            PatchStatus::BackupExistsModified
        }
    } else {
        PatchStatus::BackupExistsModified
    }
}

/// Verifies every file inside `_jp_patch_backup` against `BackupMeta` (structure + SHA-256).
fn verify_backup_integrity(game_root: &Path, meta: &BackupMeta) -> Result<(), String> {
    let bk_dir = backup_dir(game_root);
    let bk_res = bk_dir.join("resources.assets");
    if !bk_res.is_file() {
        return Err("バックアップ内の resources.assets が欠損しています。".to_string());
    }
    SerializedFileV9::parse(&bk_res)
        .map_err(|e| format!("バックアップ内の resources.assets が破損しています: {e}"))?;
    let actual_res_sha = sha256_file(&bk_res)?;
    if actual_res_sha != meta.original_resources_sha256 {
        return Err(
            "バックアップの resources.assets の SHA-256 整合性確認に失敗しました（ファイルが破損または改変されています）。"
                .to_string(),
        );
    }

    if meta.had_original_dms_mo {
        let bk_dms = bk_dir.join("deadmanswitch.mo");
        if !bk_dms.is_file() {
            return Err("バックアップ内の deadmanswitch.mo が欠損しています。".to_string());
        }
        if let Some(ref expected) = meta.original_dms_sha256 {
            let actual = sha256_file(&bk_dms)?;
            if actual != *expected {
                return Err(
                    "バックアップ内の deadmanswitch.mo の SHA-256 整合性確認に失敗しました。"
                        .to_string(),
                );
            }
        }
    }

    if meta.had_original_seattle_mo {
        let bk_seattle = bk_dir.join("seattle.mo");
        if !bk_seattle.is_file() {
            return Err("バックアップ内の seattle.mo が欠損しています。".to_string());
        }
        if let Some(ref expected) = meta.original_seattle_sha256 {
            let actual = sha256_file(&bk_seattle)?;
            if actual != *expected {
                return Err(
                    "バックアップ内の seattle.mo の SHA-256 整合性確認に失敗しました。"
                        .to_string(),
                );
            }
        }
    }

    Ok(())
}

/// Atomically creates the initial clean backup BEFORE modifying any live game file.
fn create_initial_backup(game_root: &Path, lang_store: &dyn LanguageStore) -> Result<BackupMeta, String> {
    let live_res = resources_path(game_root);
    SerializedFileV9::parse(&live_res).map_err(|e| {
        format!(
            "現在の resources.assets の構造検証に失敗したためバックアップを作成できません: {e}"
        )
    })?;

    let orig_res_sha = sha256_file(&live_res)?;
    let orig_res_size = fs::metadata(&live_res)
        .map_err(|e| format!("resources.assets のサイズ取得失敗: {e}"))?
        .len();

    let tmp_bk = data_dir(game_root).join(BACKUP_TMP_DIR_NAME);
    if tmp_bk.exists() {
        fs::remove_dir_all(&tmp_bk)
            .map_err(|e| format!("前回の一時バックアップフォルダ削除失敗: {e}"))?;
    }
    fs::create_dir_all(&tmp_bk)
        .map_err(|e| format!("バックアップフォルダを作成できません: {e}"))?;

    let res = (|| -> Result<BackupMeta, String> {
        let bk_res = tmp_bk.join("resources.assets");
        fs::copy(&live_res, &bk_res)
            .map_err(|e| format!("resources.assets のバックアップに失敗しました: {e}"))?;
        let copied_sha = sha256_file(&bk_res)?;
        if copied_sha != orig_res_sha {
            return Err("バックアップコピー後の resources.assets ハッシュが一致しません".to_string());
        }

        let dms_live = dms_cn_mo_path(game_root);
        let (had_dms, orig_dms_sha) = if dms_live.is_file() {
            let sha = sha256_file(&dms_live)?;
            fs::copy(&dms_live, tmp_bk.join("deadmanswitch.mo"))
                .map_err(|e| format!("deadmanswitch.mo のバックアップに失敗しました: {e}"))?;
            (true, Some(sha))
        } else {
            (false, None)
        };

        let seattle_live = seattle_cn_mo_path(game_root);
        let (had_seattle, orig_seattle_sha) = if seattle_live.is_file() {
            let sha = sha256_file(&seattle_live)?;
            fs::copy(&seattle_live, tmp_bk.join("seattle.mo"))
                .map_err(|e| format!("seattle.mo のバックアップに失敗しました: {e}"))?;
            (true, Some(sha))
        } else {
            (false, None)
        };

        // Strictly distinguish read error (Unknown) vs absent value (Absent) vs present value (Present)
        let original_language = match lang_store.read() {
            Ok(Some(v)) => OriginalLanguageState::Present(v),
            Ok(None) => OriginalLanguageState::Absent,
            Err(_) => OriginalLanguageState::Unknown,
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let meta = BackupMeta {
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            created_at_unix: now,
            original_resources_sha256: orig_res_sha,
            original_resources_size: orig_res_size,
            original_dms_sha256: orig_dms_sha,
            original_seattle_sha256: orig_seattle_sha,
            patched_resources_sha256: String::new(),
            patched_resources_size: None,
            patched_dms_sha256: None,
            patched_seattle_sha256: None,
            had_original_dms_mo: had_dms,
            had_original_seattle_mo: had_seattle,
            original_language,
            language_setting_modified: false,
        };

        save_backup_meta_atomic(&tmp_bk, &meta)?;
        fs::rename(&tmp_bk, backup_dir(game_root))
            .map_err(|e| format!("バックアップフォルダの確定に失敗しました: {e}"))?;
        Ok(meta)
    })();

    if res.is_err() && tmp_bk.exists() {
        let _ = fs::remove_dir_all(&tmp_bk);
    }
    res
}

/// Refuses to overwrite/delete a live `.mo` file if it was externally added or modified (Review3 #2 & Review4 #2).
fn verify_live_mo_unmodified(
    live_path: &Path,
    orig_sha: Option<&str>,
    patched_sha: Option<&str>,
    label: &str,
) -> Result<(), String> {
    if !live_path.is_file() {
        return Ok(());
    }
    let live_sha = sha256_file(live_path)?;
    if orig_sha == Some(live_sha.as_str()) {
        return Ok(());
    }
    if patched_sha == Some(live_sha.as_str()) {
        return Ok(());
    }
    Err(format!(
        "{label} がバックアップ作成後またはパッチ適用後に外部から追加・変更されています（他MOD等のファイルを誤って削除・上書きしないため処理を中止しました）。"
    ))
}

fn remove_file_strict_if_exists(path: &Path, label: &str) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{label} の削除に失敗しました ({}): {e}", path.display())),
    }
}

fn restore_single_mo(
    bk_path: &Path,
    live_path: &Path,
    had_original: bool,
    expected_sha: Option<&str>,
    label: &str,
) -> Result<(), String> {
    if had_original {
        if !bk_path.is_file() {
            return Err(format!("バックアップ内の {label} が見つかりません"));
        }
        if let Some(parent) = live_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("復元先フォルダを作成できません ({}): {e}", parent.display()))?;
        }
        let tmp = live_path.with_extension("mo.jp_restore_tmp");
        fs::copy(bk_path, &tmp)
            .map_err(|e| format!("{label} の復元一時ファイル作成失敗: {e}"))?;
        if let Err(e) = replace_file_safely(&tmp, live_path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("{label} の復元に失敗: {e}"));
        }
        if let Some(exp) = expected_sha {
            let actual = sha256_file(live_path)?;
            if actual != exp {
                return Err(format!("{label} の復元後ハッシュ検証に失敗しました"));
            }
        }
    } else {
        remove_file_strict_if_exists(live_path, label)?;
        if live_path.exists() {
            return Err(format!("{label} を削除できませんでした ({})", live_path.display()));
        }
    }
    Ok(())
}

/// Applies the Japanese localization patch safely with transactional backup, SHA-256 checks, and rollback.
pub fn apply_patch<F>(
    game_root: &Path,
    font_kit_path: &Path,
    translation_path: &Path,
    on_progress: F,
) -> Result<ApplyResult, String>
where
    F: FnMut(f32, &str),
{
    apply_patch_with_store(
        game_root,
        font_kit_path,
        translation_path,
        &Win32LanguageStore,
        on_progress,
    )
}

fn apply_patch_with_store<F>(
    game_root: &Path,
    font_kit_path: &Path,
    translation_path: &Path,
    lang_store: &dyn LanguageStore,
    mut on_progress: F,
) -> Result<ApplyResult, String>
where
    F: FnMut(f32, &str),
{
    if recover_interrupted_swap(game_root)? {
        on_progress(0.01, "前回中断されたファイル状態を自動復旧しました...");
    }

    let live_res = resources_path(game_root);
    let bk_dir = backup_dir(game_root);
    let bk_res = bk_dir.join("resources.assets");

    if !live_res.is_file() && !bk_res.is_file() {
        return Err(format!(
            "resources.assets が見つかりません: {}",
            live_res.display()
        ));
    }

    on_progress(0.03, "フォントキットと翻訳ファイルを読み込み中...");
    let font_kit = load_font_kit(font_kit_path)?;
    let trans = load_translation_pack(translation_path)?;

    // Never silently overwrite an existing backup
    let (mut meta, backup_created) = if bk_dir.exists() {
        on_progress(0.07, "既存バックアップの SHA-256 整合性を検証中...");
        let mut existing = load_backup_meta(game_root).ok_or_else(|| {
            "既存のバックアップフォルダがありますが管理情報 (backup_meta.json) が見つかりません。元データ保護のため処理を中止しました。"
                .to_string()
        })?;
        verify_backup_integrity(game_root, &existing)?;

        if live_res.is_file() {
            let live_sha = sha256_file(&live_res)?;
            let matches_orig = live_sha == existing.original_resources_sha256;
            let matches_patched = !existing.patched_resources_sha256.is_empty()
                && live_sha == existing.patched_resources_sha256;
            if !matches_orig && !matches_patched {
                return Err(
                    "既存のバックアップが残っていますが、現在の resources.assets がバックアップ作成時とも前回適用時とも一致しません（外部更新・破損の可能性があります）。既存バックアップ保護のため中止しました。先に「元の環境に戻す」を実行するか、ゲームファイルを再確認してください。"
                        .to_string(),
                );
            }
        }
        // Guard externally modified .mo files on re-apply (Review3 #2)
        verify_live_mo_unmodified(
            &dms_cn_mo_path(game_root),
            existing.original_dms_sha256.as_deref(),
            existing.patched_dms_sha256.as_deref(),
            "deadmanswitch.mo",
        )?;
        verify_live_mo_unmodified(
            &seattle_cn_mo_path(game_root),
            existing.original_seattle_sha256.as_deref(),
            existing.patched_seattle_sha256.as_deref(),
            "seattle.mo",
        )?;

        // If no patch has ever been applied with this backup yet, refresh original_language from current state (Review3 #3)
        if existing.patched_resources_sha256.is_empty() && !existing.language_setting_modified {
            existing.original_language = match lang_store.read() {
                Ok(Some(v)) => OriginalLanguageState::Present(v),
                Ok(None) => OriginalLanguageState::Absent,
                Err(_) => OriginalLanguageState::Unknown,
            };
        }
        (existing, false)
    } else {
        on_progress(0.07, "元のゲームファイルを検証・バックアップ中（初回のみ数秒かかります）...");
        let created = create_initial_backup(game_root, lang_store)?;
        (created, true)
    };

    on_progress(0.14, "バックアップ原本の resources.assets を解析中...");
    let parsed = SerializedFileV9::parse(&bk_res)?;

    let replacements = AssetReplacements {
        textures: font_kit.textures,
        monobehaviours_m2: font_kit.monobehaviours_m2,
        code_cn_script: Some(trans.code_script),
    };

    let tmp_res = resources_tmp_path(game_root);
    let _ = fs::remove_file(&tmp_res);

    let stats = match parsed.repack_streaming(&bk_res, &tmp_res, &replacements, |p, msg| {
        on_progress(0.15 + p * 0.68, msg);
    }) {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_file(&tmp_res);
            return Err(e);
        }
    };

    on_progress(0.85, "生成した resources.assets の整合性を自己検証中...");
    if let Err(e) = SerializedFileV9::parse(&tmp_res) {
        let _ = fs::remove_file(&tmp_res);
        return Err(format!("生成後の整合性検証に失敗したため中止しました: {e}"));
    }

    let patched_res_sha = sha256_file(&tmp_res)?;
    let patched_res_size = fs::metadata(&tmp_res)
        .map_err(|e| format!("生成ファイルサイズ取得失敗: {e}"))?
        .len();
    let patched_dms_sha = sha256_bytes(&trans.deadmanswitch_mo);
    let patched_seattle_sha = sha256_bytes(&trans.seattle_mo);

    // Stage .mo temp files BEFORE touching any live file
    on_progress(0.90, "翻訳データ (.mo) の書き込み準備中...");
    let dms_dst = dms_cn_mo_path(game_root);
    let seattle_dst = seattle_cn_mo_path(game_root);
    let dms_tmp = dms_dst.with_extension("mo.jp_tmp");
    let seattle_tmp = seattle_dst.with_extension("mo.jp_tmp");
    let old_res = resources_old_path(game_root);
    let old_dms = dms_dst.with_extension("mo.jp_old");
    let old_seattle = seattle_dst.with_extension("mo.jp_old");

    let stage_result = (|| -> Result<(), String> {
        if let Some(parent) = dms_dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("出力先フォルダ作成失敗 ({}): {e}", parent.display()))?;
        }
        if let Some(parent) = seattle_dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("出力先フォルダ作成失敗 ({}): {e}", parent.display()))?;
        }
        fs::write(&dms_tmp, &trans.deadmanswitch_mo)
            .map_err(|e| format!("deadmanswitch.mo の一時書き出しに失敗: {e}"))?;
        fs::write(&seattle_tmp, &trans.seattle_mo)
            .map_err(|e| format!("seattle.mo の一時書き出しに失敗: {e}"))?;
        Ok(())
    })();

    if let Err(e) = stage_result {
        let _ = fs::remove_file(&tmp_res);
        let _ = fs::remove_file(&dms_tmp);
        let _ = fs::remove_file(&seattle_tmp);
        return Err(e);
    }

    // Record exact pre-commit language state and previous meta snapshot for clean rollback
    let pre_commit_lang = match lang_store.read() {
        Ok(Some(v)) => OriginalLanguageState::Present(v),
        Ok(None) => OriginalLanguageState::Absent,
        Err(_) => OriginalLanguageState::Unknown,
    };
    let prev_meta = meta.clone();

    // Commit phase:
    // 1. Swap the 3 game files while keeping pre-commit stashes (`.jp_old`).
    // 2. Write-Ahead: persist `backup_meta.json` (including `language_setting_modified` intent) BEFORE mutating registry (Review3 #1).
    // 3. Apply language setting to registry (`set_jp`).
    // 4. Clean up `.jp_old` stashes.
    on_progress(0.94, "パッチ適用ファイルを反映中...");
    let mut swapped_res: Option<bool> = None;
    let mut swapped_dms: Option<bool> = None;
    let mut swapped_seattle: Option<bool> = None;
    let mut meta_updated = false;
    let mut modified_lang = false;

    let commit_result = (|| -> Result<bool, String> {
        let had_prev_res = swap_keeping_stash(&tmp_res, &live_res, &old_res, &patched_res_sha)?;
        swapped_res = Some(had_prev_res);

        let had_prev_dms = swap_keeping_stash(&dms_tmp, &dms_dst, &old_dms, &patched_dms_sha)?;
        swapped_dms = Some(had_prev_dms);

        let had_prev_seattle =
            swap_keeping_stash(&seattle_tmp, &seattle_dst, &old_seattle, &patched_seattle_sha)?;
        swapped_seattle = Some(had_prev_seattle);

        // Determine if we intend to auto-configure language (requires known original & pre-commit state)
        let will_set_lang = meta.original_language != OriginalLanguageState::Unknown
            && pre_commit_lang != OriginalLanguageState::Unknown;

        // Write-ahead persist metadata BEFORE mutating the registry so even a hard kill
        // immediately after `set_jp()` still knows to restore the original language (Review3 #1).
        meta.patched_resources_sha256 = patched_res_sha;
        meta.patched_resources_size = Some(patched_res_size);
        meta.patched_dms_sha256 = Some(patched_dms_sha);
        meta.patched_seattle_sha256 = Some(patched_seattle_sha);
        if will_set_lang {
            meta.language_setting_modified = true;
        }
        save_backup_meta_atomic(&bk_dir, &meta)?;
        meta_updated = true;

        let lang_ok = if will_set_lang {
            if lang_store.set_jp().is_ok() {
                modified_lang = true;
                true
            } else {
                // Registry write failed: clear intent flag if it wasn't previously modified
                if !prev_meta.language_setting_modified {
                    meta.language_setting_modified = false;
                    let _ = save_backup_meta_atomic(&bk_dir, &meta);
                }
                false
            }
        } else {
            false
        };

        // Commit succeeded completely: clean up pre-commit stashes & absent markers
        let _ = fs::remove_file(&old_res);
        let _ = fs::remove_file(&old_dms);
        let _ = fs::remove_file(&old_seattle);
        let _ = fs::remove_file(absent_marker_path(&live_res));
        let _ = fs::remove_file(absent_marker_path(&dms_dst));
        let _ = fs::remove_file(absent_marker_path(&seattle_dst));

        Ok(lang_ok)
    })();

    let language_auto_configured = match commit_result {
        Ok(lang_ok) => lang_ok,
        Err(commit_err) => {
            let _ = fs::remove_file(&tmp_res);
            let _ = fs::remove_file(&dms_tmp);
            let _ = fs::remove_file(&seattle_tmp);

            let mut rb_errors = Vec::new();
            if modified_lang {
                if let Err(e) = lang_store.restore(&pre_commit_lang) {
                    rb_errors.push(format!("言語設定ロールバック失敗: {e}"));
                }
            }
            if meta_updated {
                if let Err(e) = save_backup_meta_atomic(&bk_dir, &prev_meta) {
                    rb_errors.push(format!("管理情報ロールバック失敗: {e}"));
                }
            }
            if let Some(had_prev) = swapped_seattle {
                if let Err(e) = rollback_stashed_file(&seattle_dst, &old_seattle, had_prev, "seattle.mo") {
                    rb_errors.push(e);
                }
            }
            if let Some(had_prev) = swapped_dms {
                if let Err(e) = rollback_stashed_file(&dms_dst, &old_dms, had_prev, "deadmanswitch.mo") {
                    rb_errors.push(e);
                }
            }
            if let Some(had_prev) = swapped_res {
                if let Err(e) = rollback_stashed_file(&live_res, &old_res, had_prev, "resources.assets") {
                    rb_errors.push(e);
                }
            }

            if rb_errors.is_empty() {
                return Err(format!(
                    "{commit_err}（変更はすべて適用前の状態へロールバックしました）"
                ));
            } else {
                return Err(format!(
                    "{commit_err}\n（ロールバック中にもエラーが発生しました: {}。バックアップは保持されています）",
                    rb_errors.join(" / ")
                ));
            }
        }
    };

    on_progress(1.0, "日本語化パッチの適用が完了しました！");

    Ok(ApplyResult {
        stats,
        backup_created,
        code_source_name: trans.code_name,
        language_auto_configured,
    })
}

/// Checks whether live `resources.assets` was modified externally (matches neither original nor last patched SHA-256).
fn is_resources_externally_modified(game_root: &Path, meta: &BackupMeta) -> Result<bool, String> {
    let live_res = resources_path(game_root);
    if !live_res.is_file() {
        return Ok(false);
    }
    let actual_sha = sha256_file(&live_res)?;
    if actual_sha == meta.original_resources_sha256 {
        return Ok(false);
    }
    if !meta.patched_resources_sha256.is_empty() && actual_sha == meta.patched_resources_sha256 {
        return Ok(false);
    }
    Ok(true)
}

fn unique_external_stash_path(game_root: &Path) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base_dir = data_dir(game_root);
    let first = base_dir.join(format!("resources.assets.external_{ts}.bak"));
    if !first.exists() {
        return first;
    }
    for i in 1u32..1000 {
        let cand = base_dir.join(format!("resources.assets.external_{ts}_{i}.bak"));
        if !cand.exists() {
            return cand;
        }
    }
    base_dir.join(format!("resources.assets.external_{ts}_extra.bak"))
}

/// Non-mutating preflight check before showing the restore confirmation dialog (Review5 #1).
pub fn check_restore_preconditions(game_root: &Path) -> Result<RestorePreflight, String> {
    let bk_dir = backup_dir(game_root);
    let meta_live = bk_dir.join(BACKUP_META_NAME);
    let meta_old = swap_old_path(&meta_live);

    // If an interrupted swap is present, let restore recover it first instead of false-flagging mid-swap state.
    if resources_old_path(game_root).is_file() || meta_old.is_file() {
        return Ok(RestorePreflight {
            resources_externally_modified: false,
        });
    }

    let Some(meta) = load_backup_meta(game_root) else {
        return Ok(RestorePreflight {
            resources_externally_modified: false,
        });
    };

    let modified = is_resources_externally_modified(game_root, &meta)?;
    Ok(RestorePreflight {
        resources_externally_modified: modified,
    })
}

/// Restores the original files and language preference from `_jp_patch_backup` with full SHA-256 verification.
pub fn restore_backup_with_action<F>(
    game_root: &Path,
    external_action: ExternalResourcesAction,
    on_progress: F,
) -> Result<RestoreResult, String>
where
    F: FnMut(f32, &str),
{
    restore_backup_with_store_and_action(game_root, &Win32LanguageStore, external_action, on_progress)
}

#[cfg(test)]
fn restore_backup_with_store<F>(
    game_root: &Path,
    lang_store: &dyn LanguageStore,
    on_progress: F,
) -> Result<RestoreResult, String>
where
    F: FnMut(f32, &str),
{
    restore_backup_with_store_and_action(
        game_root,
        lang_store,
        ExternalResourcesAction::AbortIfModified,
        on_progress,
    )
}

fn restore_backup_with_store_and_action<F>(
    game_root: &Path,
    lang_store: &dyn LanguageStore,
    external_action: ExternalResourcesAction,
    mut on_progress: F,
) -> Result<RestoreResult, String>
where
    F: FnMut(f32, &str),
{
    if recover_interrupted_swap(game_root)? {
        on_progress(0.05, "中断された前回ファイルを復旧しました...");
    }

    let bk_dir = backup_dir(game_root);
    let bk_res = bk_dir.join("resources.assets");
    if !bk_res.is_file() {
        return Err(
            "バックアップファイルが見つかりません。Steam の「ゲームファイルの整合性を確認」から復元してください。"
                .to_string(),
        );
    }

    let meta = load_backup_meta(game_root).ok_or_else(|| {
        "バックアップ管理情報 (backup_meta.json) が見つからないため安全に復元できません。手動で確認するか、Steam の整合性確認を行ってください。"
            .to_string()
    })?;

    on_progress(0.20, "バックアップ全体と現在のファイル整合性を検証中...");
    verify_backup_integrity(game_root, &meta)?;
    // Refuse to delete/overwrite .mo files that were externally modified by another MOD (Review3 #2)
    verify_live_mo_unmodified(
        &dms_cn_mo_path(game_root),
        meta.original_dms_sha256.as_deref(),
        meta.patched_dms_sha256.as_deref(),
        "deadmanswitch.mo",
    )?;
    verify_live_mo_unmodified(
        &seattle_cn_mo_path(game_root),
        meta.original_seattle_sha256.as_deref(),
        meta.patched_seattle_sha256.as_deref(),
        "seattle.mo",
    )?;

    // Review5 #1: Protect externally modified resources.assets (e.g. another MOD) unless explicitly stashed or overwritten
    let res_modified = is_resources_externally_modified(game_root, &meta)?;
    if res_modified && external_action == ExternalResourcesAction::AbortIfModified {
        return Err(
            "現在の resources.assets は本ツール適用時とも原本とも異なる内容に変更されています（別MODまたは破損の可能性があります）。現在のファイルを退避して復元する（CLI: --stash-external）か、上書き復元（CLI: --overwrite-external）を選択してください。"
                .to_string(),
        );
    }

    on_progress(0.45, "resources.assets を元に戻しています...");
    let live_res = resources_path(game_root);
    let restore_tmp = data_dir(game_root).join("resources.assets.jp_restore_tmp");
    fs::copy(&bk_res, &restore_tmp)
        .map_err(|e| format!("resources.assets の復元コピーに失敗: {e}"))?;

    let stashed_external_resources = if res_modified
        && external_action == ExternalResourcesAction::StashAndRestore
        && live_res.is_file()
    {
        let stash_path = unique_external_stash_path(game_root);
        fs::rename(&live_res, &stash_path).map_err(|e| {
            let _ = fs::remove_file(&restore_tmp);
            format!(
                "変更された resources.assets の退避に失敗（ゲームを終了してから再実行してください）: {e}"
            )
        })?;
        if let Err(e) = fs::rename(&restore_tmp, &live_res) {
            let _ = fs::rename(&stash_path, &live_res);
            let _ = fs::remove_file(&restore_tmp);
            return Err(format!(
                "resources.assets の復元に失敗（ゲームを終了してから再実行してください）: {e}"
            ));
        }
        Some(stash_path)
    } else {
        if let Err(e) = replace_file_safely(&restore_tmp, &live_res) {
            let _ = fs::remove_file(&restore_tmp);
            return Err(format!(
                "resources.assets の復元に失敗（ゲームを終了してから再実行してください）: {e}"
            ));
        }
        None
    };

    on_progress(0.70, "復元後の resources.assets をハッシュ検証中...");
    let restored_sha = sha256_file(&live_res)?;
    if restored_sha != meta.original_resources_sha256 {
        return Err(
            "復元後の resources.assets の SHA-256 が原本と一致しません。バックアップは削除せずに保持しました。"
                .to_string(),
        );
    }

    on_progress(0.82, "翻訳データ (.mo) を元に戻しています...");
    restore_single_mo(
        &bk_dir.join("deadmanswitch.mo"),
        &dms_cn_mo_path(game_root),
        meta.had_original_dms_mo,
        meta.original_dms_sha256.as_deref(),
        "deadmanswitch.mo",
    )?;
    restore_single_mo(
        &bk_dir.join("seattle.mo"),
        &seattle_cn_mo_path(game_root),
        meta.had_original_seattle_mo,
        meta.original_seattle_sha256.as_deref(),
        "seattle.mo",
    )?;

    if meta.language_setting_modified && meta.original_language != OriginalLanguageState::Unknown {
        on_progress(0.90, "ゲームの言語設定を元の状態に戻しています...");
        lang_store.restore(&meta.original_language)?;
    }

    on_progress(0.94, "すべての復元検証が完了しました。バックアップを整理中...");
    fs::remove_dir_all(&bk_dir)
        .map_err(|e| format!("復元は完了しましたがバックアップフォルダの削除に失敗しました: {e}"))?;

    on_progress(1.0, "適用前の環境と言語設定への復元が完了しました！");
    Ok(RestoreResult {
        stashed_external_resources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unity_assets::{CLASS_TEXTURE2D, CLASS_TEXT_ASSET, TYPE_MONOBEHAVIOUR_FONT};
    use std::cell::RefCell;
    use tempfile::TempDir;

    struct MockLangStore {
        val: RefCell<Option<String>>,
        fail_read: RefCell<bool>,
    }

    impl MockLangStore {
        fn new(initial: Option<&str>) -> Self {
            Self {
                val: RefCell::new(initial.map(|s| s.to_string())),
                fail_read: RefCell::new(false),
            }
        }
        fn current(&self) -> Option<String> {
            self.val.borrow().clone()
        }
    }

    impl LanguageStore for MockLangStore {
        fn read(&self) -> Result<Option<String>, String> {
            if *self.fail_read.borrow() {
                return Err("simulated registry read failure".to_string());
            }
            Ok(self.val.borrow().clone())
        }
        fn set_jp(&self) -> Result<(), String> {
            *self.val.borrow_mut() = Some("CN".to_string());
            Ok(())
        }
        fn restore(&self, state: &OriginalLanguageState) -> Result<(), String> {
            match state {
                OriginalLanguageState::Unknown => Ok(()),
                OriginalLanguageState::Absent => {
                    *self.val.borrow_mut() = None;
                    Ok(())
                }
                OriginalLanguageState::Present(v) => {
                    *self.val.borrow_mut() = Some(v.clone());
                    Ok(())
                }
            }
        }
    }

    fn make_mo(payload: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 32 + payload.len()];
        buf[..4].copy_from_slice(&[0xde, 0x12, 0x04, 0x95]);
        buf[32..].copy_from_slice(payload);
        buf
    }

    fn make_tex_payload(pixel_byte: u8) -> Vec<u8> {
        let img_sz = 16usize;
        let mut buf = vec![0u8; 56 + img_sz];
        buf[0..4].copy_from_slice(&2u32.to_le_bytes());
        buf[4..8].copy_from_slice(&2u32.to_le_bytes());
        buf[8..12].copy_from_slice(&(img_sz as u32).to_le_bytes());
        buf[52..56].copy_from_slice(&(img_sz as u32).to_le_bytes());
        for b in &mut buf[56..] {
            *b = pixel_byte;
        }
        buf
    }

    fn make_synthetic_v9_assets(path: &Path) {
        let mut tex_obj = Vec::new();
        tex_obj.extend_from_slice(&7u32.to_le_bytes());
        tex_obj.extend_from_slice(b"TestTex\0");
        tex_obj.extend_from_slice(&make_tex_payload(0x11));

        let mut mb_obj = vec![0xAA; 32];
        mb_obj[..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);

        let make_code_obj = |tag: &[u8]| -> Vec<u8> {
            let mo = make_mo(tag);
            let mut o = Vec::new();
            o.extend_from_slice(&4u32.to_le_bytes());
            o.extend_from_slice(b"code");
            o.extend_from_slice(&(mo.len() as u32).to_le_bytes());
            o.extend_from_slice(&mo);
            while o.len() % 4 != 0 {
                o.push(0);
            }
            o.extend_from_slice(&0u32.to_le_bytes());
            o
        };

        let objects_spec: Vec<(u32, i32, i32, Vec<u8>)> = vec![
            (1, CLASS_TEXTURE2D, CLASS_TEXTURE2D, tex_obj),
            (2, TYPE_MONOBEHAVIOUR_FONT, 114, mb_obj),
            (3, CLASS_TEXT_ASSET, CLASS_TEXT_ASSET, make_code_obj(b"en")),
            (4, CLASS_TEXT_ASSET, CLASS_TEXT_ASSET, make_code_obj(b"es")),
            (5, CLASS_TEXT_ASSET, CLASS_TEXT_ASSET, make_code_obj(b"cn")),
        ];

        let mut meta = Vec::new();
        meta.extend_from_slice(b"4.2.0f4\0");
        meta.extend_from_slice(&5u32.to_le_bytes());
        meta.extend_from_slice(&0i32.to_le_bytes());
        meta.extend_from_slice(&0i32.to_le_bytes());
        meta.extend_from_slice(&(objects_spec.len() as i32).to_le_bytes());

        let mut data = Vec::new();
        for (pid, tid, cid, payload) in &objects_spec {
            while data.len() % 8 != 0 {
                data.push(0);
            }
            let start = data.len() as u32;
            let size = payload.len() as u32;
            data.extend_from_slice(payload);

            meta.extend_from_slice(&pid.to_le_bytes());
            meta.extend_from_slice(&start.to_le_bytes());
            meta.extend_from_slice(&size.to_le_bytes());
            meta.extend_from_slice(&tid.to_le_bytes());
            meta.extend_from_slice(&cid.to_le_bytes());
        }
        meta.extend_from_slice(&0u32.to_le_bytes());

        let meta_size = meta.len() as u32;
        let data_offset = ((20 + meta_size + 15) & !15) as u32;
        let pad_len = (data_offset - 20 - meta_size) as usize;
        let file_size = data_offset + data.len() as u32;

        let mut full = Vec::new();
        full.extend_from_slice(&meta_size.to_be_bytes());
        full.extend_from_slice(&file_size.to_be_bytes());
        full.extend_from_slice(&9u32.to_be_bytes());
        full.extend_from_slice(&data_offset.to_be_bytes());
        full.extend_from_slice(&[0u8; 4]);
        full.extend_from_slice(&meta);
        full.resize(20 + meta.len() + pad_len, 0);
        full.extend_from_slice(&data);
        fs::write(path, &full).unwrap();
    }

    fn setup_fixture() -> (TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = TempDir::new().unwrap();
        let game = tmp.path().join("game");
        let fk = tmp.path().join("fontkit");
        let tr = tmp.path().join("trans");

        fs::create_dir_all(dms_cn_mo_path(&game).parent().unwrap()).unwrap();
        fs::create_dir_all(seattle_cn_mo_path(&game).parent().unwrap()).unwrap();
        make_synthetic_v9_assets(&resources_path(&game));
        fs::write(dms_cn_mo_path(&game), make_mo(b"orig_dms")).unwrap();
        fs::write(seattle_cn_mo_path(&game), make_mo(b"orig_seattle")).unwrap();

        fs::create_dir_all(fk.join("Unity_Assets_Files/resources")).unwrap();
        fs::write(fk.join("Unity_Assets_Files/resources/TestTex.tex"), make_tex_payload(0x77)).unwrap();
        let mut new_mb = vec![0xBB; 40];
        new_mb[..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
        fs::write(fk.join("Unity_Assets_Files/resources/resources_00001.-2"), new_mb).unwrap();

        fs::create_dir_all(tr.join("Unity_Assets_Files/resources")).unwrap();
        fs::create_dir_all(tr.join("StreamingAssets/ContentPacks/dead_man_switch/data/loc/fr")).unwrap();
        fs::create_dir_all(tr.join("StreamingAssets/ContentPacks/seattle/data/loc/fr")).unwrap();
        fs::write(tr.join("Unity_Assets_Files/resources/code_00003.txt"), make_mo(b"jp_code_text")).unwrap();
        fs::write(tr.join("StreamingAssets/ContentPacks/dead_man_switch/data/loc/fr/deadmanswitch.mo"), make_mo(b"jp_dms")).unwrap();
        fs::write(tr.join("StreamingAssets/ContentPacks/seattle/data/loc/fr/seattle.mo"), make_mo(b"jp_seattle")).unwrap();

        (tmp, game, fk, tr)
    }

    #[test]
    fn test_apply_failure_rolls_back_and_preserves_original_backup() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();
        let orig_dms_sha = sha256_file(&dms_cn_mo_path(&game)).unwrap();

        fs::remove_file(seattle_cn_mo_path(&game)).unwrap();
        fs::create_dir_all(seattle_cn_mo_path(&game)).unwrap();

        let err = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {});
        assert!(err.is_err());
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(sha256_file(&dms_cn_mo_path(&game)).unwrap(), orig_dms_sha);
        assert_eq!(lang.current().as_deref(), Some("EN"));

        fs::remove_dir_all(seattle_cn_mo_path(&game)).unwrap();
        let ok = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        assert!(ok.language_auto_configured);
        assert_eq!(lang.current().as_deref(), Some("CN"));

        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(sha256_file(&dms_cn_mo_path(&game)).unwrap(), orig_dms_sha);
        assert_eq!(lang.current().as_deref(), Some("EN"));
    }

    /// Review2 #1: Language read error must NOT overwrite or later delete the user's real language setting.
    #[test]
    fn test_language_read_error_skips_auto_change_and_preserves_setting() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("FR"));
        *lang.fail_read.borrow_mut() = true;

        let res = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        assert!(!res.language_auto_configured, "Must skip auto language change on read error");
        assert_eq!(lang.current().as_deref(), Some("FR"), "Original language must stay untouched");

        // Even if read recovers later before restore, restore must NOT delete FR!
        *lang.fail_read.borrow_mut() = false;
        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(lang.current().as_deref(), Some("FR"), "Restore must not delete unknown original language");
    }

    /// Review2 #2: Failure during backup_meta.json save rolls back language setting as well as all files.
    #[test]
    fn test_meta_save_failure_rolls_back_language_and_files() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();
        let orig_dms_sha = sha256_file(&dms_cn_mo_path(&game)).unwrap();
        let orig_sea_sha = sha256_file(&seattle_cn_mo_path(&game)).unwrap();

        // Create initial backup cleanly via first apply then restore? Simpler: create backup first directly.
        let _ = create_initial_backup(&game, &lang).unwrap();
        // Block backup_meta.json.tmp with a directory so save_backup_meta_atomic fails right after set_jp()!
        fs::create_dir_all(backup_dir(&game).join(format!("{BACKUP_META_NAME}.tmp"))).unwrap();

        let res = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {});
        assert!(res.is_err(), "Apply must fail when backup_meta.json cannot be saved");
        assert_eq!(lang.current().as_deref(), Some("EN"), "Language must roll back to EN");
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(sha256_file(&dms_cn_mo_path(&game)).unwrap(), orig_dms_sha);
        assert_eq!(sha256_file(&seattle_cn_mo_path(&game)).unwrap(), orig_sea_sha);
    }

    /// Review2 #3: Failed re-apply on an ALREADY patched environment rolls back to the exact patched state (no mixed state).
    #[test]
    fn test_reapply_failure_rolls_back_to_previous_patched_state() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        // Remove original dms/seattle so had_original_* == false (stronger test for mixed-state bug)
        fs::remove_file(dms_cn_mo_path(&game)).unwrap();
        fs::remove_file(seattle_cn_mo_path(&game)).unwrap();

        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        let patched_res_sha = sha256_file(&resources_path(&game)).unwrap();
        let patched_dms_sha = sha256_file(&dms_cn_mo_path(&game)).unwrap();
        let patched_sea_sha = sha256_file(&seattle_cn_mo_path(&game)).unwrap();
        assert_eq!(lang.current().as_deref(), Some("CN"));

        // Force failure right at save_backup_meta_atomic during re-apply
        fs::create_dir_all(backup_dir(&game).join(format!("{BACKUP_META_NAME}.tmp"))).unwrap();
        let res = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {});
        assert!(res.is_err());

        // Everything must remain in the exact pre-reapply patched state (no mix of original + patched!)
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), patched_res_sha);
        assert_eq!(sha256_file(&dms_cn_mo_path(&game)).unwrap(), patched_dms_sha);
        assert_eq!(sha256_file(&seattle_cn_mo_path(&game)).unwrap(), patched_sea_sha);
        assert_eq!(lang.current().as_deref(), Some("CN"));
    }

    /// Review2 #4: Interrupted backup_meta.json swap (only backup_meta.json.jp_swap_old exists) is auto-recovered.
    #[test]
    fn test_interrupted_backup_meta_swap_recovers_cleanly() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();

        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        let meta_live = backup_dir(&game).join(BACKUP_META_NAME);
        let meta_old = swap_old_path(&meta_live);
        fs::rename(&meta_live, &meta_old).unwrap();

        assert_eq!(quick_patch_status(&game), PatchStatus::Interrupted);
        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(lang.current().as_deref(), Some("EN"));
    }

    #[test]
    fn test_corrupted_live_file_never_overwrites_existing_backup() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();

        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        fs::write(resources_path(&game), b"corrupted garbage").unwrap();

        assert!(apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).is_err());
        assert_eq!(
            sha256_file(&backup_dir(&game).join("resources.assets")).unwrap(),
            orig_res_sha
        );
        // Default restore refuses to silently overwrite externally modified/corrupted resources.assets
        assert!(restore_backup_with_store(&game, &lang, |_, _| {}).is_err());
        // Explicit overwrite mode recovers the original resources.assets cleanly
        restore_backup_with_store_and_action(
            &game,
            &lang,
            ExternalResourcesAction::OverwriteWithoutStash,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
    }

    #[test]
    fn test_incomplete_backup_fails_restore_and_preserves_backup_dir() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

        fs::remove_file(backup_dir(&game).join("seattle.mo")).unwrap();
        assert!(restore_backup_with_store(&game, &lang, |_, _| {}).is_err());
        assert!(backup_dir(&game).is_dir());
    }

    #[test]
    fn test_corrupted_backup_detected_by_sha256() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

        let bk_res = backup_dir(&game).join("resources.assets");
        let mut bytes = fs::read(&bk_res).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&bk_res, &bytes).unwrap();

        assert!(restore_backup_with_store(&game, &lang, |_, _| {}).is_err());
        assert!(apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).is_err());
        assert!(backup_dir(&game).is_dir());
    }

    #[test]
    fn test_interrupted_swap_recovery_and_restore() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();
        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

        fs::rename(resources_path(&game), resources_old_path(&game)).unwrap();
        assert_eq!(quick_patch_status(&game), PatchStatus::Interrupted);

        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(quick_patch_status(&game), PatchStatus::Unpatched);
    }

    #[test]
    fn test_quick_status_detects_external_revert() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        assert_eq!(quick_patch_status(&game), PatchStatus::Unpatched);
        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        assert_eq!(quick_patch_status(&game), PatchStatus::PatchedWithBackup);

        fs::copy(backup_dir(&game).join("resources.assets"), resources_path(&game)).unwrap();
        assert_eq!(quick_patch_status(&game), PatchStatus::BackupExistsModified);
    }

    /// Review3 #1: Because backup_meta.json records language_setting_modified BEFORE set_jp(),
    /// a crash right after set_jp() (while .jp_old stashes still exist) still restores EN cleanly.
    #[test]
    fn test_crash_after_language_wal_still_restores_language() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();

        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        assert_eq!(lang.current().as_deref(), Some("CN"));
        // Verify backup_meta.json already persisted language_setting_modified == true and Present("EN")
        let meta = load_backup_meta(&game).unwrap();
        assert!(meta.language_setting_modified);
        assert_eq!(meta.original_language, OriginalLanguageState::Present("EN".to_string()));

        // Simulate crash right after set_jp() before .jp_old cleanup
        fs::copy(backup_dir(&game).join("resources.assets"), resources_old_path(&game)).unwrap();

        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(lang.current().as_deref(), Some("EN"));
    }

    /// Review3 #2: Externally modified .mo (e.g. by another MOD) must NOT be silently deleted on restore or overwritten on re-apply.
    #[test]
    fn test_externally_modified_mo_protected_on_restore_and_reapply() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        fs::remove_file(dms_cn_mo_path(&game)).unwrap();
        fs::remove_file(seattle_cn_mo_path(&game)).unwrap();

        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

        // Simulate another MOD modifying seattle.mo after our patch
        let custom_mod_mo = make_mo(b"third_party_mod_seattle");
        fs::write(seattle_cn_mo_path(&game), &custom_mod_mo).unwrap();

        assert!(
            restore_backup_with_store(&game, &lang, |_, _| {}).is_err(),
            "Restore must refuse to delete externally modified seattle.mo"
        );
        assert_eq!(fs::read(seattle_cn_mo_path(&game)).unwrap(), custom_mod_mo);
        assert!(backup_dir(&game).is_dir(), "Backup must be preserved when restore aborts");

        assert!(
            apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).is_err(),
            "Re-apply must refuse to overwrite externally modified seattle.mo"
        );
        assert_eq!(fs::read(seattle_cn_mo_path(&game)).unwrap(), custom_mod_mo);
    }

    /// Review3 #3: If initial apply fails before any commit, changing game language before retrying
    /// records the updated language (FR) so restore returns to FR instead of stale EN.
    #[test]
    fn test_failed_initial_apply_refreshes_language_on_retry() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));

        // Corrupt font kit header so initial apply fails after creating initial backup
        let bad_fk = _tmp.path().join("bad_fk");
        fs::create_dir_all(bad_fk.join("Unity_Assets_Files/resources")).unwrap();
        fs::write(bad_fk.join("Unity_Assets_Files/resources/TestTex.tex"), make_tex_payload(0x77)).unwrap();
        let mut wrong_mb = vec![0xBB; 40];
        wrong_mb[..16].copy_from_slice(&[99; 16]); // mismatched header
        fs::write(bad_fk.join("Unity_Assets_Files/resources/resources_00001.-2"), wrong_mb).unwrap();

        assert!(apply_patch_with_store(&game, &bad_fk, &tr, &lang, |_, _| {}).is_err());

        // User changes game language to FR before retrying with the valid font kit
        *lang.val.borrow_mut() = Some("FR".to_string());

        let res = apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();
        assert!(res.language_auto_configured);
        assert_eq!(lang.current().as_deref(), Some("CN"));

        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(lang.current().as_deref(), Some("FR"));
    }

    /// Review4 #1: Simulated crash during re-apply with DIFFERENT translation pack right while
    /// updating backup_meta.json (new files in live, old files in .jp_old, old meta in .jp_swap_old).
    /// Recovery must roll back uncommitted live files from .jp_old so restore succeeds cleanly!
    #[test]
    fn test_crash_mid_reapply_with_different_pack_recovers_and_restores() {
        let (_tmp, game, fk, tr1) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        let orig_res_sha = sha256_file(&resources_path(&game)).unwrap();
        let orig_dms_sha = sha256_file(&dms_cn_mo_path(&game)).unwrap();
        let orig_sea_sha = sha256_file(&seattle_cn_mo_path(&game)).unwrap();

        // 1. Apply pack 1 cleanly
        apply_patch_with_store(&game, &fk, &tr1, &lang, |_, _| {}).unwrap();
        let pack1_res = fs::read(resources_path(&game)).unwrap();
        let pack1_dms = fs::read(dms_cn_mo_path(&game)).unwrap();
        let pack1_sea = fs::read(seattle_cn_mo_path(&game)).unwrap();

        // 2. Simulate crash during re-apply of a DIFFERENT pack (pack 2) right when backup_meta.json was stashed:
        //    - live files contain uncommitted pack 2 data
        //    - .jp_old stashes hold pack 1 data
        //    - backup_meta.json was renamed to backup_meta.json.jp_swap_old (still holding pack 1 hashes)
        fs::write(resources_old_path(&game), &pack1_res).unwrap();
        fs::write(dms_cn_mo_path(&game).with_extension("mo.jp_old"), &pack1_dms).unwrap();
        fs::write(seattle_cn_mo_path(&game).with_extension("mo.jp_old"), &pack1_sea).unwrap();

        fs::write(dms_cn_mo_path(&game), make_mo(b"pack2_uncommitted_dms")).unwrap();
        fs::write(seattle_cn_mo_path(&game), make_mo(b"pack2_uncommitted_seattle")).unwrap();
        // Flip 1 byte in live resources.assets to simulate pack 2 resources.assets
        let mut pack2_res = pack1_res.clone();
        let last = pack2_res.len() - 1;
        pack2_res[last] ^= 0x55;
        fs::write(resources_path(&game), &pack2_res).unwrap();

        let meta_live = backup_dir(&game).join(BACKUP_META_NAME);
        fs::rename(&meta_live, swap_old_path(&meta_live)).unwrap();

        // 3. Restore must NOT falsely flag external modification; it must recover pack 1 from .jp_old and restore original!
        restore_backup_with_store(&game, &lang, |_, _| {}).unwrap();
        assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_res_sha);
        assert_eq!(sha256_file(&dms_cn_mo_path(&game)).unwrap(), orig_dms_sha);
        assert_eq!(sha256_file(&seattle_cn_mo_path(&game)).unwrap(), orig_sea_sha);
        assert_eq!(lang.current().as_deref(), Some("EN"));
    }

    /// Review4 #2: After a failed initial apply (patched_*_sha256 == None), an externally placed .mo file
    /// must NOT be deleted when the user runs restore.
    #[test]
    fn test_external_mo_added_after_failed_initial_apply_not_deleted_on_restore() {
        let (_tmp, game, _fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        fs::remove_file(dms_cn_mo_path(&game)).unwrap();
        fs::remove_file(seattle_cn_mo_path(&game)).unwrap();

        // Trigger initial apply failure after initial backup is created
        let bad_fk = _tmp.path().join("bad_fk2");
        fs::create_dir_all(bad_fk.join("Unity_Assets_Files/resources")).unwrap();
        fs::write(bad_fk.join("Unity_Assets_Files/resources/TestTex.tex"), make_tex_payload(0x77)).unwrap();
        let mut wrong_mb = vec![0xBB; 40];
        wrong_mb[..16].copy_from_slice(&[77; 16]);
        fs::write(bad_fk.join("Unity_Assets_Files/resources/resources_00001.-2"), wrong_mb).unwrap();
        assert!(apply_patch_with_store(&game, &bad_fk, &tr, &lang, |_, _| {}).is_err());

        // User installs a translation .mo externally via another tool
        let external_mo = make_mo(b"manual_external_mo");
        fs::write(seattle_cn_mo_path(&game), &external_mo).unwrap();

        // Restore must refuse to delete the externally added .mo!
        assert!(
            restore_backup_with_store(&game, &lang, |_, _| {}).is_err(),
            "Restore must protect externally added .mo after failed initial apply"
        );
        assert_eq!(fs::read(seattle_cn_mo_path(&game)).unwrap(), external_mo);
        assert!(backup_dir(&game).is_dir());
    }

    /// Review5 #1a: Externally modified resources.assets is detected in preflight and NOT silently overwritten
    /// by default (`AbortIfModified`).
    #[test]
    fn test_external_resources_detected_and_aborted_by_default_on_restore() {
        let (_tmp, game, fk, tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

        // Another MOD modifies resources.assets
        let mut mod_res = fs::read(resources_path(&game)).unwrap();
        let last = mod_res.len() - 1;
        mod_res[last] ^= 0x3C;
        fs::write(resources_path(&game), &mod_res).unwrap();

        let pre = check_restore_preconditions(&game).unwrap();
        assert!(pre.resources_externally_modified);

        assert!(restore_backup_with_store(&game, &lang, |_, _| {}).is_err());
        assert_eq!(fs::read(resources_path(&game)).unwrap(), mod_res);
        assert!(backup_dir(&game).is_dir());
    }

    /// Review5 #1b: `StashAndRestore` preserves the externally modified resources.assets in a separate `.bak`
    /// file while restoring original files; `OverwriteWithoutStash` overwrites without creating a stash.
    #[test]
    fn test_external_resources_stash_and_overwrite_modes_on_restore() {
        // Case A: StashAndRestore
        {
            let (_tmp, game, fk, tr) = setup_fixture();
            let lang = MockLangStore::new(Some("EN"));
            let orig_sha = sha256_file(&resources_path(&game)).unwrap();
            apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

            let mut mod_res = fs::read(resources_path(&game)).unwrap();
            let last = mod_res.len() - 1;
            mod_res[last] ^= 0xA5;
            fs::write(resources_path(&game), &mod_res).unwrap();

            let res = restore_backup_with_store_and_action(
                &game,
                &lang,
                ExternalResourcesAction::StashAndRestore,
                |_, _| {},
            )
            .unwrap();
            let stash = res
                .stashed_external_resources
                .expect("modified resources.assets must be stashed");
            assert!(stash.is_file());
            assert_eq!(fs::read(&stash).unwrap(), mod_res);
            assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_sha);
            assert_eq!(lang.current().as_deref(), Some("EN"));
        }

        // Case B: OverwriteWithoutStash (e.g., corrupted resources.assets)
        {
            let (_tmp, game, fk, tr) = setup_fixture();
            let lang = MockLangStore::new(Some("EN"));
            let orig_sha = sha256_file(&resources_path(&game)).unwrap();
            apply_patch_with_store(&game, &fk, &tr, &lang, |_, _| {}).unwrap();

            fs::write(resources_path(&game), b"corrupted_bytes").unwrap();
            let pre = check_restore_preconditions(&game).unwrap();
            assert!(pre.resources_externally_modified);

            let res = restore_backup_with_store_and_action(
                &game,
                &lang,
                ExternalResourcesAction::OverwriteWithoutStash,
                |_, _| {},
            )
            .unwrap();
            assert!(res.stashed_external_resources.is_none());
            assert_eq!(sha256_file(&resources_path(&game)).unwrap(), orig_sha);
            assert_eq!(lang.current().as_deref(), Some("EN"));
        }
    }

    /// Review5 #2: A leftover `.jp_absent` marker only deletes `live` if `live` matches the recorded
    /// uncommitted staged SHA-256; an externally placed file with a different hash is preserved.
    #[test]
    fn test_stale_absent_marker_does_not_delete_external_mo() {
        let (_tmp, game, _fk, _tr) = setup_fixture();
        let lang = MockLangStore::new(Some("EN"));
        fs::remove_file(dms_cn_mo_path(&game)).unwrap();
        fs::remove_file(seattle_cn_mo_path(&game)).unwrap();
        create_initial_backup(&game, &lang).unwrap();

        let our_staged_mo = make_mo(b"our_uncommitted_staged_mo");
        let our_staged_sha = sha256_bytes(&our_staged_mo);
        let external_mo = make_mo(b"external_tool_mo_file");

        // Subcase 1: `live` is our own uncommitted file -> recovery deletes it
        let dms_path = dms_cn_mo_path(&game);
        let dms_marker = absent_marker_path(&dms_path);
        fs::write(&dms_path, &our_staged_mo).unwrap();
        fs::write(&dms_marker, our_staged_sha.as_bytes()).unwrap();

        // Subcase 2: `live` was placed by another tool (hash != marker) -> recovery preserves it
        let sea_path = seattle_cn_mo_path(&game);
        let sea_marker = absent_marker_path(&sea_path);
        fs::write(&sea_path, &external_mo).unwrap();
        fs::write(&sea_marker, our_staged_sha.as_bytes()).unwrap();

        let recovered = recover_interrupted_swap(&game).unwrap();
        assert!(recovered);
        assert!(!dms_path.exists(), "our uncommitted staged .mo should be cleaned up");
        assert!(!dms_marker.exists());
        assert!(sea_path.is_file(), "external .mo must NOT be deleted by stale .jp_absent marker");
        assert_eq!(fs::read(&sea_path).unwrap(), external_mo);
        assert!(!sea_marker.exists());
    }
}
