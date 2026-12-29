pub mod shadowrun_returns;

use std::path::{Path, PathBuf};

use crate::patch_sources::{ClassifiedSource, FontKitSummary, TranslationSummary};
use crate::patcher::{
    ApplyResult, ExternalResourcesAction, PatchStatus, RestorePreflight, RestoreResult,
};

/// Supported game profiles. Add new variants here when expanding to more titles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameId {
    ShadowrunReturns,
}

impl GameId {
    pub const ALL: &'static [GameId] = &[GameId::ShadowrunReturns];

    pub fn profile(self) -> GameProfile {
        match self {
            GameId::ShadowrunReturns => shadowrun_returns::profile(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GameProfile {
    pub id: GameId,
    pub display_name: &'static str,
    pub short_tag: &'static str,
    pub description: &'static str,
    pub game_dir_title: &'static str,
    pub game_dir_hint: &'static str,
    pub game_dir_verified_label: &'static str,
    pub slot_a_title: &'static str,
    pub slot_a_hint: &'static str,
    pub slot_b_title: &'static str,
    pub slot_b_hint: &'static str,
    pub post_apply_title: &'static str,
    pub post_apply_body: &'static str,
}

impl GameProfile {
    pub fn detect_game_dir(&self) -> Option<PathBuf> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::detect_game_dir(),
        }
    }

    pub fn normalize_game_dir(&self, path: &Path) -> Option<PathBuf> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::normalize_game_dir(path),
        }
    }

    pub fn quick_status(&self, game_dir: &Path) -> PatchStatus {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::quick_status(game_dir),
        }
    }

    pub fn inspect_slot_a(&self, path: &Path) -> Result<FontKitSummary, String> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::inspect_font_kit(path),
        }
    }

    pub fn inspect_slot_b(&self, path: &Path) -> Result<TranslationSummary, String> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::inspect_translation_pack(path),
        }
    }

    pub fn inspect_dropped(&self, path: &Path) -> Result<ClassifiedSource, String> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::inspect_dropped(path),
        }
    }

    pub fn apply<F>(
        &self,
        game_dir: &Path,
        slot_a: &Path,
        slot_b: &Path,
        on_progress: F,
    ) -> Result<ApplyResult, String>
    where
        F: FnMut(f32, &str),
    {
        match self.id {
            GameId::ShadowrunReturns => {
                shadowrun_returns::apply(game_dir, slot_a, slot_b, on_progress)
            }
        }
    }

    pub fn check_restore_preconditions(&self, game_dir: &Path) -> Result<RestorePreflight, String> {
        match self.id {
            GameId::ShadowrunReturns => shadowrun_returns::check_restore_preconditions(game_dir),
        }
    }

    pub fn restore_with_action<F>(
        &self,
        game_dir: &Path,
        action: ExternalResourcesAction,
        on_progress: F,
    ) -> Result<RestoreResult, String>
    where
        F: FnMut(f32, &str),
    {
        match self.id {
            GameId::ShadowrunReturns => {
                shadowrun_returns::restore_with_action(game_dir, action, on_progress)
            }
        }
    }
}
