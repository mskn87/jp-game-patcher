use std::path::{Path, PathBuf};

use crate::game_detect;
use crate::games::{GameId, GameProfile};
use crate::patch_sources::{self, ClassifiedSource, FontKitSummary, TranslationSummary};
use crate::patcher::{
    self, ApplyResult, ExternalResourcesAction, PatchStatus, RestorePreflight, RestoreResult,
};

pub fn profile() -> GameProfile {
    GameProfile {
        id: GameId::ShadowrunReturns,
        display_name: "Shadowrun Returns（単体日本語化）",
        short_tag: "Unity 4.2 / UnityEX 不要",
        description: "resources.assets への日本語フォント・UIテキスト組込と .mo 配置を一括適用します。",
        game_dir_title: "ゲームフォルダ",
        game_dir_hint: "Shadowrun.exe があるフォルダを指定してください",
        game_dir_verified_label: "resources.assets 確認済み",
        slot_a_title: "日本語フォントキット",
        slot_a_hint: "SR_JPFontKIT_20161225.zip（または解凍フォルダ）",
        slot_b_title: "日本語化翻訳パック",
        slot_b_hint: "ShadowrunReturns_DeadMan'sSwitch日本語化1.3.rar（または解凍フォルダ）",
        post_apply_title: "パッチ適用が完了しました",
        post_apply_body: "ゲームを起動し、Options → Language で「Chinese（中国語）」を選んでください。反映されない箇所がある場合は一度ゲームを再起動してください。",
    }
}

pub fn detect_game_dir() -> Option<PathBuf> {
    game_detect::detect_game_dir()
}

pub fn normalize_game_dir(path: &Path) -> Option<PathBuf> {
    game_detect::normalize_game_dir(path)
}

pub fn quick_status(game_dir: &Path) -> PatchStatus {
    patcher::quick_patch_status(game_dir)
}

pub fn inspect_font_kit(path: &Path) -> Result<FontKitSummary, String> {
    patch_sources::inspect_font_kit(path)
}

pub fn inspect_translation_pack(path: &Path) -> Result<TranslationSummary, String> {
    patch_sources::inspect_translation_pack(path)
}

pub fn inspect_dropped(path: &Path) -> Result<ClassifiedSource, String> {
    patch_sources::inspect_dropped_source(path)
}

pub fn apply<F>(
    game_dir: &Path,
    font_kit: &Path,
    translation_pack: &Path,
    on_progress: F,
) -> Result<ApplyResult, String>
where
    F: FnMut(f32, &str),
{
    patcher::apply_patch(game_dir, font_kit, translation_pack, on_progress)
}

pub fn check_restore_preconditions(game_dir: &Path) -> Result<RestorePreflight, String> {
    patcher::check_restore_preconditions(game_dir)
}

pub fn restore_with_action<F>(
    game_dir: &Path,
    action: ExternalResourcesAction,
    on_progress: F,
) -> Result<RestoreResult, String>
where
    F: FnMut(f32, &str),
{
    patcher::restore_backup_with_action(game_dir, action, on_progress)
}
