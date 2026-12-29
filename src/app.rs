use std::path::PathBuf;

use windows_reactor::*;

use crate::games::{GameId, GameProfile};
use crate::patch_sources::{ClassifiedSource, FontKitSummary, TranslationSummary};
use crate::patcher::{
    ApplyResult, ExternalResourcesAction, PatchStatus, RestorePreflight, RestoreResult,
};

const ICON_BYTES: &[u8] = include_bytes!("../assets/app.ico");

#[derive(Clone)]
pub enum DroppedOutcome {
    GameDir(PathBuf),
    FontKit(PathBuf, FontKitSummary),
    TranslationPack(PathBuf, TranslationSummary),
    Unknown(String),
}

#[derive(Clone)]
pub enum Message {
    SelectGame(Option<usize>),
    PickGameDir,
    PickedGameDir(Option<PathBuf>),
    AutoDetectGame,
    PickSlotAFile,
    PickSlotAFolder,
    SlotAInspected(Option<(PathBuf, Result<FontKitSummary, String>)>),
    PickSlotBFile,
    PickSlotBFolder,
    SlotBInspected(Option<(PathBuf, Result<TranslationSummary, String>)>),
    DragHover(DragKind),
    DragLeave,
    Drop(DroppedData),
    DropClassified(Vec<DroppedOutcome>),
    ApplyClicked,
    RestoreClicked,
    RestorePreflightDone(Result<RestorePreflight, String>),
    RestoreDialogClosed(ContentDialogResult),
    Progress(f32, String),
    ApplyDone(Result<ApplyResult, String>),
    RestoreDone(Result<RestoreResult, String>),
    DismissBanner,
    ToggleLogExpanded(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreDialogState {
    Closed,
    NormalConfirm,
    ExternalModifiedConfirm,
}

#[derive(Clone)]
enum BannerKind {
    Success { title: String, message: String },
    Error { title: String, message: String },
}

pub struct PatcherApp {
    selected_game: GameId,
    profile: GameProfile,
    icon_path: Option<String>,

    game_dir: Option<PathBuf>,
    slot_a_path: Option<PathBuf>,
    slot_a_info: Option<Result<FontKitSummary, String>>,
    slot_b_path: Option<PathBuf>,
    slot_b_info: Option<Result<TranslationSummary, String>>,

    patch_status: PatchStatus,
    busy: bool,
    inspecting: bool,
    progress: f32,
    progress_label: String,
    banner: Option<BannerKind>,
    restore_dialog: RestoreDialogState,
    drag_hover: bool,
    log_expanded: bool,
    logs: Vec<String>,
}

impl PatcherApp {
    fn push_log(&mut self, msg: impl Into<String>) {
        self.logs.push(msg.into());
    }

    fn is_locked(&self) -> bool {
        self.busy || self.inspecting
    }

    fn refresh_status(&mut self) {
        self.patch_status = match &self.game_dir {
            Some(dir) => self.profile.quick_status(dir),
            None => PatchStatus::NotInstalled,
        };
    }

    fn switch_game(&mut self, id: GameId) {
        self.selected_game = id;
        self.profile = id.profile();
        self.slot_a_path = None;
        self.slot_a_info = None;
        self.slot_b_path = None;
        self.slot_b_info = None;
        self.banner = None;
        self.progress = 0.0;
        self.progress_label.clear();

        if let Some(dir) = self.profile.detect_game_dir() {
            self.patch_status = self.profile.quick_status(&dir);
            self.push_log(format!(
                "[{}] ゲームフォルダを自動検出: {}",
                self.profile.display_name,
                dir.display()
            ));
            self.game_dir = Some(dir);
        } else {
            self.game_dir = None;
            self.patch_status = PatchStatus::NotInstalled;
            self.push_log(format!(
                "[{}] ゲームフォルダを自動検出できませんでした。手動で選択してください。",
                self.profile.display_name
            ));
        }
    }

    fn set_game_dir(&mut self, path: PathBuf) {
        if let Some(norm) = self.profile.normalize_game_dir(&path) {
            self.patch_status = self.profile.quick_status(&norm);
            self.push_log(format!("ゲームフォルダを設定: {}", norm.display()));
            self.game_dir = Some(norm);
            self.banner = None;
        } else {
            let msg = format!(
                "選択したフォルダ内に必要なゲームファイルが見つかりません（{}）",
                path.display()
            );
            self.push_log(format!("[エラー] {msg}"));
            self.banner = Some(BannerKind::Error {
                title: "ゲームフォルダを確認してください".to_string(),
                message: msg,
            });
        }
    }

    fn apply_slot_a_result(&mut self, path: PathBuf, info: Result<FontKitSummary, String>) {
        match &info {
            Ok(s) => {
                self.push_log(format!(
                    "{} を読み込みました（.tex {}件 / .-2 {}件）",
                    self.profile.slot_a_title, s.tex_count, s.font_m2_count
                ));
                self.banner = None;
            }
            Err(e) => {
                self.push_log(format!("[エラー] {e}"));
                self.banner = Some(BannerKind::Error {
                    title: format!("{}の読み込みに失敗しました", self.profile.slot_a_title),
                    message: e.clone(),
                });
            }
        }
        self.slot_a_path = Some(path);
        self.slot_a_info = Some(info);
    }

    fn apply_slot_b_result(&mut self, path: PathBuf, info: Result<TranslationSummary, String>) {
        match &info {
            Ok(s) => {
                self.push_log(format!(
                    "{} を読み込みました（{} / deadmanswitch.mo / seattle.mo）",
                    self.profile.slot_b_title, s.code_name
                ));
                self.banner = None;
            }
            Err(e) => {
                self.push_log(format!("[エラー] {e}"));
                self.banner = Some(BannerKind::Error {
                    title: format!("{}の読み込みに失敗しました", self.profile.slot_b_title),
                    message: e.clone(),
                });
            }
        }
        self.slot_b_path = Some(path);
        self.slot_b_info = Some(info);
    }

    fn can_apply(&self) -> bool {
        !self.is_locked()
            && self.game_dir.is_some()
            && matches!(self.slot_a_info, Some(Ok(_)))
            && matches!(self.slot_b_info, Some(Ok(_)))
    }

    fn can_restore(&self) -> bool {
        !self.is_locked()
            && self.game_dir.is_some()
            && matches!(
                self.patch_status,
                PatchStatus::PatchedWithBackup
                    | PatchStatus::BackupExistsModified
                    | PatchStatus::Interrupted
            )
    }
}

impl Component for PatcherApp {
    type Input = ();
    type Message = Message;

    fn create(_input: &(), _context: &ComponentContext<Self>) -> Self {
        let selected_game = GameId::ShadowrunReturns;
        let profile = selected_game.profile();
        let icon_path = write_temp_icon();

        let mut app = Self {
            selected_game,
            profile,
            icon_path,
            game_dir: None,
            slot_a_path: None,
            slot_a_info: None,
            slot_b_path: None,
            slot_b_info: None,
            patch_status: PatchStatus::NotInstalled,
            busy: false,
            inspecting: false,
            progress: 0.0,
            progress_label: String::new(),
            banner: None,
            restore_dialog: RestoreDialogState::Closed,
            drag_hover: false,
            log_expanded: false,
            logs: Vec::new(),
        };

        app.push_log(format!(
            "JP Game Patcher v{} を起動しました。",
            env!("CARGO_PKG_VERSION")
        ));
        app.switch_game(selected_game);
        app
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::SelectGame(Some(idx)) if !self.is_locked() => {
                if let Some(&gid) = GameId::ALL.get(idx) {
                    if gid != self.selected_game {
                        self.switch_game(gid);
                    }
                }
            }
            Message::SelectGame(_) => {}

            Message::PickGameDir if !self.is_locked() => {
                _ = context.spawn_background(|_| {
                    let picked = rfd::FileDialog::new()
                        .set_title("ゲームのインストールフォルダを選択")
                        .pick_folder();
                    Message::PickedGameDir(picked)
                });
            }
            Message::PickGameDir => {}
            Message::PickedGameDir(Some(dir)) => self.set_game_dir(dir),
            Message::PickedGameDir(None) => {}

            Message::AutoDetectGame if !self.is_locked() => {
                if let Some(dir) = self.profile.detect_game_dir() {
                    self.set_game_dir(dir);
                } else {
                    let msg = "自動検出で見つかりませんでした。「フォルダ選択」から手動で指定してください。".to_string();
                    self.push_log(&msg);
                    self.banner = Some(BannerKind::Error {
                        title: "ゲームフォルダが見つかりませんでした".to_string(),
                        message: msg,
                    });
                }
            }
            Message::AutoDetectGame => {}

            // Async pick + archive inspection off the UI thread (Review #7b)
            Message::PickSlotAFile if !self.is_locked() => {
                let profile = self.profile.clone();
                self.inspecting = true;
                self.progress_label = "フォントキットを読み込み中...".to_string();
                _ = context.spawn_background(move |_| {
                    let picked = rfd::FileDialog::new()
                        .set_title("日本語フォントキット (.zip) を選択")
                        .add_filter("アーカイブ", &["zip", "rar", "7z"])
                        .pick_file();
                    let out = picked.map(|p| {
                        let res = profile.inspect_slot_a(&p);
                        (p, res)
                    });
                    Message::SlotAInspected(out)
                });
            }
            Message::PickSlotAFile => {}
            Message::PickSlotAFolder if !self.is_locked() => {
                let profile = self.profile.clone();
                self.inspecting = true;
                self.progress_label = "フォントキットを読み込み中...".to_string();
                _ = context.spawn_background(move |_| {
                    let picked = rfd::FileDialog::new()
                        .set_title("解凍済みフォントキットフォルダを選択")
                        .pick_folder();
                    let out = picked.map(|p| {
                        let res = profile.inspect_slot_a(&p);
                        (p, res)
                    });
                    Message::SlotAInspected(out)
                });
            }
            Message::PickSlotAFolder => {}
            Message::SlotAInspected(res) => {
                self.inspecting = false;
                if let Some((p, info)) = res {
                    self.apply_slot_a_result(p, info);
                }
            }

            Message::PickSlotBFile if !self.is_locked() => {
                let profile = self.profile.clone();
                self.inspecting = true;
                self.progress_label = "翻訳パックを読み込み中...".to_string();
                _ = context.spawn_background(move |_| {
                    let picked = rfd::FileDialog::new()
                        .set_title("日本語化翻訳パック (.rar / .zip) を選択")
                        .add_filter("アーカイブ", &["rar", "zip", "7z"])
                        .pick_file();
                    let out = picked.map(|p| {
                        let res = profile.inspect_slot_b(&p);
                        (p, res)
                    });
                    Message::SlotBInspected(out)
                });
            }
            Message::PickSlotBFile => {}
            Message::PickSlotBFolder if !self.is_locked() => {
                let profile = self.profile.clone();
                self.inspecting = true;
                self.progress_label = "翻訳パックを読み込み中...".to_string();
                _ = context.spawn_background(move |_| {
                    let picked = rfd::FileDialog::new()
                        .set_title("解凍済み翻訳パックフォルダを選択")
                        .pick_folder();
                    let out = picked.map(|p| {
                        let res = profile.inspect_slot_b(&p);
                        (p, res)
                    });
                    Message::SlotBInspected(out)
                });
            }
            Message::PickSlotBFolder => {}
            Message::SlotBInspected(res) => {
                self.inspecting = false;
                if let Some((p, info)) = res {
                    self.apply_slot_b_result(p, info);
                }
            }

            Message::DragHover(DragKind::StorageItems) if !self.is_locked() => {
                self.drag_hover = true;
            }
            Message::DragHover(_) => {}
            Message::DragLeave => {
                self.drag_hover = false;
            }
            // Single-pass async classification off the UI thread (Review #7b & #7c)
            Message::Drop(data) if !self.is_locked() => {
                self.drag_hover = false;
                let DroppedData::StorageItems(items) = data else {
                    return;
                };
                if items.is_empty() {
                    return;
                }
                let profile = self.profile.clone();
                self.inspecting = true;
                self.progress_label = "ドロップされたファイルを解析中...".to_string();

                _ = context.spawn_background(move |_| {
                    let mut outcomes = Vec::with_capacity(items.len());
                    for item in items {
                        let path = PathBuf::from(&item.path);
                        if let Some(dir) = profile.normalize_game_dir(&path) {
                            outcomes.push(DroppedOutcome::GameDir(dir));
                            continue;
                        }
                        match profile.inspect_dropped(&path) {
                            Ok(ClassifiedSource::FontKit(s)) => {
                                outcomes.push(DroppedOutcome::FontKit(path, s));
                            }
                            Ok(ClassifiedSource::TranslationPack(s)) => {
                                outcomes.push(DroppedOutcome::TranslationPack(path, s));
                            }
                            Err(_) => {
                                outcomes.push(DroppedOutcome::Unknown(item.name));
                            }
                        }
                    }
                    Message::DropClassified(outcomes)
                });
            }
            Message::Drop(_) => {
                self.drag_hover = false;
            }
            Message::DropClassified(outcomes) => {
                self.inspecting = false;
                for outcome in outcomes {
                    match outcome {
                        DroppedOutcome::GameDir(dir) => {
                            self.patch_status = self.profile.quick_status(&dir);
                            self.push_log(format!("[ドロップ] ゲームフォルダを設定: {}", dir.display()));
                            self.game_dir = Some(dir);
                            self.banner = None;
                        }
                        DroppedOutcome::FontKit(p, s) => {
                            self.push_log(format!(
                                "[ドロップ] {} を認識（.tex {}件 / .-2 {}件）",
                                self.profile.slot_a_title, s.tex_count, s.font_m2_count
                            ));
                            self.slot_a_path = Some(p);
                            self.slot_a_info = Some(Ok(s));
                            self.banner = None;
                        }
                        DroppedOutcome::TranslationPack(p, s) => {
                            self.push_log(format!(
                                "[ドロップ] {} を認識（{} / .mo 2件）",
                                self.profile.slot_b_title, s.code_name
                            ));
                            self.slot_b_path = Some(p);
                            self.slot_b_info = Some(Ok(s));
                            self.banner = None;
                        }
                        DroppedOutcome::Unknown(name) => {
                            let msg = format!("ドロップされた項目を判別できませんでした: {name}");
                            self.push_log(format!("[ドロップ] {msg}"));
                            self.banner = Some(BannerKind::Error {
                                title: "ドロップされた項目を判別できませんでした".to_string(),
                                message: msg,
                            });
                        }
                    }
                }
            }

            Message::ApplyClicked if self.can_apply() => {
                let (Some(game), Some(slot_a), Some(slot_b)) = (
                    self.game_dir.clone(),
                    self.slot_a_path.clone(),
                    self.slot_b_path.clone(),
                ) else {
                    return;
                };
                let profile = self.profile.clone();
                let completion = context.completion();
                self.busy = true;
                self.banner = None;
                self.progress = 0.02;
                self.progress_label = "パッチ適用を開始しています...".to_string();
                self.push_log("=== パッチ適用を開始 ===");

                _ = context.spawn_background(move |_| {
                    let res = profile.apply(&game, &slot_a, &slot_b, |p, msg| {
                        let _ = completion.clone().complete(Message::Progress(p, msg.to_string()));
                    });
                    Message::ApplyDone(res)
                });
            }
            Message::ApplyClicked => {}

            Message::RestoreClicked if self.can_restore() => {
                let Some(game) = self.game_dir.clone() else {
                    return;
                };
                let profile = self.profile.clone();
                self.inspecting = true;
                self.banner = None;
                self.progress_label = "復元前のファイル状態を確認中...".to_string();
                _ = context.spawn_background(move |_| {
                    let res = profile.check_restore_preconditions(&game);
                    Message::RestorePreflightDone(res)
                });
            }
            Message::RestoreClicked => {}

            Message::RestorePreflightDone(res) => {
                self.inspecting = false;
                self.progress_label.clear();
                match res {
                    Ok(pre) => {
                        if pre.resources_externally_modified {
                            self.push_log(
                                "[警告] 現在の resources.assets に外部変更（別MODまたは破損）を検出しました。",
                            );
                            self.restore_dialog = RestoreDialogState::ExternalModifiedConfirm;
                        } else {
                            self.restore_dialog = RestoreDialogState::NormalConfirm;
                        }
                    }
                    Err(e) => {
                        self.push_log(format!("[エラー] 復元前確認に失敗: {e}"));
                        self.banner = Some(BannerKind::Error {
                            title: "復元前の確認に失敗しました".to_string(),
                            message: e,
                        });
                    }
                }
            }

            Message::RestoreDialogClosed(result) => {
                let dialog_mode = self.restore_dialog;
                self.restore_dialog = RestoreDialogState::Closed;

                let action = match (dialog_mode, result) {
                    (RestoreDialogState::NormalConfirm, ContentDialogResult::Primary) => {
                        Some(ExternalResourcesAction::AbortIfModified)
                    }
                    (RestoreDialogState::ExternalModifiedConfirm, ContentDialogResult::Primary) => {
                        Some(ExternalResourcesAction::StashAndRestore)
                    }
                    (RestoreDialogState::ExternalModifiedConfirm, ContentDialogResult::Secondary) => {
                        Some(ExternalResourcesAction::OverwriteWithoutStash)
                    }
                    _ => None,
                };

                if let Some(action) = action {
                    if !self.can_restore() {
                        return;
                    }
                    let Some(game) = self.game_dir.clone() else {
                        return;
                    };
                    let profile = self.profile.clone();
                    let completion = context.completion();
                    self.busy = true;
                    self.banner = None;
                    self.progress = 0.05;
                    self.progress_label = "バックアップから元の環境へ復元しています...".to_string();
                    self.push_log("=== バックアップからの復元を開始 ===");

                    _ = context.spawn_background(move |_| {
                        let res = profile.restore_with_action(&game, action, |p, msg| {
                            let _ = completion
                                .clone()
                                .complete(Message::Progress(p, msg.to_string()));
                        });
                        Message::RestoreDone(res)
                    });
                }
            }

            Message::Progress(p, msg) => {
                self.progress = p;
                if self.progress_label != msg {
                    self.progress_label = msg.clone();
                    self.push_log(msg);
                }
            }

            Message::ApplyDone(res) => {
                self.busy = false;
                // Always refresh status on both success and failure (Review #7d)
                self.refresh_status();
                match res {
                    Ok(r) => {
                        self.progress = 1.0;
                        self.push_log(format!(
                            "完了: テクスチャ {}件 / フォント定義 {}件 / テキスト {}件 ({}) を書き換えました。",
                            r.stats.textures_replaced,
                            r.stats.monobehaviours_replaced,
                            r.stats.text_assets_replaced,
                            r.code_source_name
                        ));
                        self.push_log(format!(
                            "resources.assets: {:.2} MB -> {:.2} MB",
                            r.stats.original_size as f64 / (1024.0 * 1024.0),
                            r.stats.new_size as f64 / (1024.0 * 1024.0)
                        ));
                        if r.backup_created {
                            self.push_log("元ファイルを Shadowrun_Data\\_jp_patch_backup にバックアップしました。");
                        }
                        let banner_msg = if r.language_auto_configured {
                            self.push_log("ゲーム内の言語設定を自動で日本語（CN枠）に切り替えました。");
                            "ゲーム内の言語設定も自動で日本語へ切り替え済みです。そのままゲームを起動してプレイできます（もし英語のままであれば Options → Language で「Chinese」を選んでください）。".to_string()
                        } else {
                            self.profile.post_apply_body.to_string()
                        };
                        self.banner = Some(BannerKind::Success {
                            title: self.profile.post_apply_title.to_string(),
                            message: banner_msg,
                        });
                    }
                    Err(e) => {
                        self.progress = 0.0;
                        self.push_log(format!("[エラー] {e}"));
                        self.banner = Some(BannerKind::Error {
                            title: "パッチの適用に失敗しました".to_string(),
                            message: e,
                        });
                    }
                }
            }

            Message::RestoreDone(res) => {
                self.busy = false;
                self.refresh_status();
                match res {
                    Ok(r) => {
                        self.progress = 0.0;
                        let msg = if let Some(stashed) = r.stashed_external_resources {
                            self.push_log(format!(
                                "外部変更された resources.assets を退避しました: {}",
                                stashed.display()
                            ));
                            self.push_log("復元が完了しました。元の環境に戻っています。");
                            let name = stashed
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("resources.assets.external.bak");
                            format!(
                                "日本語化パッチを解除し、適用前の環境と言語設定に戻しました。外部変更されていた resources.assets は Shadowrun_Data\\{name} に退避しています。"
                            )
                        } else {
                            self.push_log("復元が完了しました。元の環境に戻っています。");
                            "日本語化パッチを解除し、適用前の環境と言語設定に戻しました（SHA-256 整合性検証済み）。".to_string()
                        };
                        self.banner = Some(BannerKind::Success {
                            title: "適用前の環境へ復元しました".to_string(),
                            message: msg,
                        });
                    }
                    Err(e) => {
                        self.progress = 0.0;
                        self.push_log(format!("[エラー] {e}"));
                        self.banner = Some(BannerKind::Error {
                            title: "復元に失敗しました".to_string(),
                            message: e,
                        });
                    }
                }
            }

            Message::DismissBanner => {
                self.banner = None;
            }
            Message::ToggleLogExpanded(expanded) => {
                self.log_expanded = expanded;
            }
        }
    }

    fn view(&self, _input: &(), context: &mut ViewContext<Self>) -> View {
        context.window_title("JP Game Patcher — ゲーム日本語化パッチ適用ツール");

        let mut visuals = WindowVisuals::new()
            .backdrop(SystemBackdrop::Mica)
            .theme(WindowTheme::System)
            .client_size(760.0, 680.0)
            .constraints(WindowConstraints {
                min_width: Some(640.0),
                min_height: Some(560.0),
                max_width: None,
                max_height: None,
            });
        if let Some(ref icon) = self.icon_path {
            visuals = visuals.icon(icon.as_str());
        }
        context.window_visuals(visuals);

        let locked = self.is_locked();

        let (status_glyph, status_text, status_brush) = match self.patch_status {
            PatchStatus::PatchedWithBackup => ("\u{E73E}", "適用済み（バックアップあり）", ThemeBrush::AccentText),
            PatchStatus::Unpatched => ("\u{E946}", "未適用", ThemeBrush::PrimaryText),
            PatchStatus::BackupExistsModified => ("\u{E7BA}", "バックアップあり（未適用／変更検出）", ThemeBrush::PrimaryText),
            PatchStatus::Interrupted => ("\u{E783}", "中断状態を検出（復元可能）", ThemeBrush::SystemCritical),
            PatchStatus::NotInstalled => ("\u{E7BA}", "ゲーム未選択", ThemeBrush::SystemCritical),
        };

        let header = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(12.0)
            .children((
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(10.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text("JP Game Patcher")
                            .font_size(24.0)
                            .font_weight(FontWeight::SEMI_BOLD),
                        Border::new()
                            .background(ThemeBrush::CardBackground)
                            .border_brush(ThemeBrush::CardStroke)
                            .border_thickness(Thickness::uniform(1.0))
                            .corner_radius(CornerRadius::uniform(4.0))
                            .padding(Thickness::xy(8.0, 2.0))
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(
                                TextBlock::new()
                                    .text(format!("v{}", env!("CARGO_PKG_VERSION")))
                                    .font_size(11.0)
                                    .opacity(0.75),
                            ),
                    )),
                Border::new()
                    .grid_column(1)
                    .background(ThemeBrush::CardBackground)
                    .border_brush(ThemeBrush::CardStroke)
                    .border_thickness(Thickness::uniform(1.0))
                    .corner_radius(CornerRadius::uniform(14.0))
                    .padding(Thickness::xy(12.0, 5.0))
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(6.0)
                            .children((
                                FontIcon::new()
                                    .glyph(status_glyph)
                                    .font_size(12.0)
                                    .foreground(status_brush)
                                    .vertical_alignment(VerticalAlignment::Center),
                                TextBlock::new()
                                    .text(status_text)
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .foreground(status_brush)
                                    .vertical_alignment(VerticalAlignment::Center),
                            )),
                    ),
            ));

        let selected_idx = GameId::ALL
            .iter()
            .position(|&g| g == self.selected_game);
        let game_names: Vec<&'static str> = GameId::ALL
            .iter()
            .map(|g| g.profile().display_name)
            .collect();

        let game_selector_card = fluent_card(
            Grid::new()
                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                .column_spacing(14.0)
                .children((
                    FontIcon::new()
                        .glyph("\u{E7FC}")
                        .font_size(20.0)
                        .foreground(ThemeBrush::AccentText)
                        .vertical_alignment(VerticalAlignment::Center),
                    StackPanel::new()
                        .grid_column(1)
                        .spacing(2.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((
                            TextBlock::new()
                                .text("対象ゲーム")
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD),
                            TextBlock::new()
                                .text(format!("{}  —  {}", self.profile.short_tag, self.profile.description))
                                .font_size(12.0)
                                .opacity(0.72)
                                .text_wrapping(TextWrapping::Wrap),
                        )),
                    ComboBox::new()
                        .grid_column(2)
                        .width(296.0)
                        .vertical_alignment(VerticalAlignment::Center)
                        .is_enabled(!locked)
                        .automation_name("対象ゲームを選択")
                        .items_source(game_names)
                        .selected_index(selected_idx)
                        .on_selection_changed(context.callback(Message::SelectGame)),
                ))
                .into(),
        );

        let step1_card = render_settings_step_card(
            match self.patch_status {
                PatchStatus::NotInstalled => StepVisual::Idle("\u{E8B7}"),
                PatchStatus::Interrupted => StepVisual::Err,
                _ => StepVisual::Ok,
            },
            &format!("1. {}", self.profile.game_dir_title),
            self.game_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| self.profile.game_dir_hint.to_string()),
            match self.patch_status {
                PatchStatus::NotInstalled => None,
                PatchStatus::Interrupted => {
                    Some("前回の置換中断を検出しました。「元の環境に戻す」で復旧できます".to_string())
                }
                _ => Some(self.profile.game_dir_verified_label.to_string()),
            },
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(6.0)
                .children((
                    Button::new()
                        .is_enabled(!locked)
                        .content("自動検出")
                        .on_click(context.message(Message::AutoDetectGame)),
                    Button::new()
                        .is_enabled(!locked)
                        .content("フォルダ選択")
                        .on_click(context.message(Message::PickGameDir)),
                ))
                .into(),
        );

        let (s2_vis, s2_meta) = match &self.slot_a_info {
            Some(Ok(s)) => (
                StepVisual::Ok,
                Some(format!(".tex {}件 / .-2 {}件 確認済み", s.tex_count, s.font_m2_count)),
            ),
            Some(Err(_)) => (
                StepVisual::Err,
                Some("必要なファイルが見つかりません".to_string()),
            ),
            None => (StepVisual::Idle("\u{E8D2}"), None),
        };
        let step2_card = render_settings_step_card(
            s2_vis,
            &format!("2. {}", self.profile.slot_a_title),
            self.slot_a_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| self.profile.slot_a_hint.to_string()),
            s2_meta,
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(6.0)
                .children((
                    Button::new()
                        .is_enabled(!locked)
                        .content("ZIP選択")
                        .on_click(context.message(Message::PickSlotAFile)),
                    Button::new()
                        .is_enabled(!locked)
                        .content("フォルダ")
                        .on_click(context.message(Message::PickSlotAFolder)),
                ))
                .into(),
        );

        let (s3_vis, s3_meta) = match &self.slot_b_info {
            Some(Ok(s)) => (
                StepVisual::Ok,
                Some(format!("{} / .mo 2件 確認済み", s.code_name)),
            ),
            Some(Err(_)) => (
                StepVisual::Err,
                Some("必要な翻訳ファイルが見つかりません".to_string()),
            ),
            None => (StepVisual::Idle("\u{E8C1}"), None),
        };
        let step3_card = render_settings_step_card(
            s3_vis,
            &format!("3. {}", self.profile.slot_b_title),
            self.slot_b_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| self.profile.slot_b_hint.to_string()),
            s3_meta,
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(6.0)
                .children((
                    Button::new()
                        .is_enabled(!locked)
                        .content("RAR / ZIP")
                        .on_click(context.message(Message::PickSlotBFile)),
                    Button::new()
                        .is_enabled(!locked)
                        .content("フォルダ")
                        .on_click(context.message(Message::PickSlotBFolder)),
                ))
                .into(),
        );

        let action_row = Grid::new()
            .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
            .column_spacing(10.0)
            .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
            .children((
                Button::new()
                    .style(ButtonStyle::Accent)
                    .height(36.0)
                    .padding(Thickness::xy(20.0, 0.0))
                    .is_enabled(self.can_apply())
                    .on_click(context.message(Message::ApplyClicked))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(8.0)
                            .children((
                                FontIcon::new()
                                    .glyph("\u{E768}")
                                    .font_size(13.0)
                                    .vertical_alignment(VerticalAlignment::Center),
                                TextBlock::new()
                                    .text("日本語化パッチを適用する")
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .vertical_alignment(VerticalAlignment::Center),
                            )),
                    ),
                Button::new()
                    .grid_column(1)
                    .style(ButtonStyle::Default)
                    .height(36.0)
                    .padding(Thickness::xy(16.0, 0.0))
                    .is_enabled(self.can_restore())
                    .on_click(context.message(Message::RestoreClicked))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(8.0)
                            .children((
                                FontIcon::new()
                                    .glyph("\u{E7A7}")
                                    .font_size(13.0)
                                    .vertical_alignment(VerticalAlignment::Center),
                                TextBlock::new()
                                    .text("元の環境に戻す")
                                    .vertical_alignment(VerticalAlignment::Center),
                            )),
                    ),
                TextBlock::new()
                    .grid_column(2)
                    .text(if self.drag_hover {
                        "ここにドロップして自動設定"
                    } else {
                        ""
                    })
                    .font_size(12.0)
                    .opacity(if self.drag_hover { 1.0 } else { 0.0 })
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .vertical_alignment(VerticalAlignment::Center),
            ));

        let mut sections: Vec<View> = vec![
            header.into(),
            game_selector_card,
            StackPanel::new()
                .spacing(6.0)
                .children((step1_card, step2_card, step3_card))
                .into(),
            action_row.into(),
        ];

        if self.busy || self.inspecting {
            let pb = if self.inspecting {
                ProgressBar::new().is_indeterminate(true)
            } else {
                ProgressBar::new()
                    .minimum(0.0)
                    .maximum(100.0)
                    .value((self.progress * 100.0) as f64)
            };
            let pct_text = if self.inspecting {
                String::new()
            } else {
                format!("{:.0}%", self.progress * 100.0)
            };
            sections.push(fluent_card(
                StackPanel::new()
                    .spacing(8.0)
                    .children((
                        Grid::new()
                            .columns([GridLength::STAR, GridLength::Auto])
                            .children((
                                TextBlock::new()
                                    .text(&self.progress_label)
                                    .font_size(12.5),
                                TextBlock::new()
                                    .grid_column(1)
                                    .text(pct_text)
                                    .font_size(12.0)
                                    .opacity(0.75),
                            )),
                        pb,
                    ))
                    .into(),
            ));
        }

        if let Some(ref banner) = self.banner {
            let (sev, title, msg) = match banner {
                BannerKind::Success { title, message } => (InfoBarSeverity::Success, title, message),
                BannerKind::Error { title, message } => (InfoBarSeverity::Error, title, message),
            };
            sections.push(
                InfoBar::new()
                    .is_open(true)
                    .is_closable(true)
                    .severity(sev)
                    .title(title)
                    .message(msg)
                    .on_closed(context.message(Message::DismissBanner))
                    .into(),
            );
        }

        let log_text = self.logs.join("\n");
        let log_expander = Expander::new()
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .is_expanded(self.log_expanded)
            .on_is_expanded_changed(context.callback(Message::ToggleLogExpanded))
            .header(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(10.0)
                    .children((
                        FontIcon::new()
                            .glyph("\u{E756}")
                            .font_size(15.0)
                            .vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new()
                            .text(format!("実行ログ（{}件）", self.logs.len()))
                            .font_size(13.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            )
            .content(
                ScrollViewer::new()
                    .max_height(150.0)
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .content(
                        TextBlock::new()
                            .text(log_text)
                            .font_family("Consolas")
                            .font_size(11.5)
                            .text_wrapping(TextWrapping::Wrap)
                            .is_text_selection_enabled(true)
                            .opacity(0.85),
                    ),
            );
        sections.push(log_expander.into());

        let root_border = Border::new()
            .border_brush(if self.drag_hover {
                Brush::from(ThemeBrush::Accent)
            } else {
                Brush::from(Color::transparent())
            })
            .border_thickness(Thickness::uniform(if self.drag_hover { 2.0 } else { 0.0 }))
            .drop_policy(
                DragDropPolicy::new().storage_items(
                    DragDropAction::new(DragDropOperation::Link)
                        .caption("ドロップしてフォルダ／アーカイブを自動設定"),
                ),
            )
            .on_drag_enter(context.callback(Message::DragHover))
            .on_drag_over(context.callback(Message::DragHover))
            .on_drag_leave(context.message(Message::DragLeave))
            .on_drop(context.callback(Message::Drop))
            .content(
                ScrollViewer::new()
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .content(
                        StackPanel::new()
                            .spacing(14.0)
                            .margin(Thickness::new(24.0, 20.0, 24.0, 24.0))
                            .children(sections),
                    ),
            );

        let is_ext_dialog = self.restore_dialog == RestoreDialogState::ExternalModifiedConfirm;
        let dialog_title = if is_ext_dialog {
            "resources.assets の外部変更を検出しました"
        } else {
            "適用前の環境に戻しますか？"
        };
        let dialog_body = if is_ext_dialog {
            "現在の resources.assets は、本ツール適用時とも原本バックアップとも異なる内容に変更されています（別MODの適用やファイル破損の可能性があります）。\n\n現在のファイルを Shadowrun_Data 内に退避してから元の環境に戻すか、退避せずそのまま上書き復元するか選択してください。\n（ゲームが起動中の場合は先に終了してください。）".to_string()
        } else {
            format!(
                "{} のバックアップ（Shadowrun_Data\\_jp_patch_backup）を SHA-256 で検証したうえで、適用前のファイルと言語設定へ復元します。\n\nゲームが起動中の場合は先に終了してください。",
                self.profile.display_name
            )
        };
        let restore_dialog = ContentDialog::new()
            .is_open(self.restore_dialog != RestoreDialogState::Closed)
            .title(dialog_title)
            .content(
                TextBlock::new()
                    .text(dialog_body)
                    .text_wrapping(TextWrapping::Wrap),
            )
            .primary_button_text(if is_ext_dialog {
                "退避して元に戻す"
            } else {
                "元の環境に戻す"
            })
            .secondary_button_text(if is_ext_dialog {
                "退避せず上書き復元"
            } else {
                ""
            })
            .close_button_text("キャンセル")
            .default_button(ContentDialogButton::Close)
            .on_closed(context.callback(Message::RestoreDialogClosed));

        root_border.content_dialog(restore_dialog)
    }
}

enum StepVisual {
    Idle(&'static str),
    Ok,
    Err,
}

fn fluent_card(content: View) -> View {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .border_brush(ThemeBrush::CardStroke)
        .border_thickness(Thickness::uniform(1.0))
        .corner_radius(CornerRadius::uniform(8.0))
        .padding(Thickness::xy(16.0, 14.0))
        .content(content)
        .into()
}

fn render_settings_step_card(
    visual: StepVisual,
    title: &str,
    path_text: String,
    status_meta: Option<String>,
    actions: View,
) -> View {
    let (glyph, icon_brush) = match visual {
        StepVisual::Ok => ("\u{E73E}", ThemeBrush::AccentText),
        StepVisual::Err => ("\u{E783}", ThemeBrush::SystemCritical),
        StepVisual::Idle(g) => (g, ThemeBrush::PrimaryText),
    };

    let mut text_children: Vec<View> = vec![
        TextBlock::new()
            .text(title)
            .font_size(14.0)
            .font_weight(FontWeight::SEMI_BOLD)
            .into(),
        TextBlock::new()
            .text(path_text)
            .font_size(12.0)
            .opacity(0.72)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .into(),
    ];

    if let Some(meta) = status_meta {
        let meta_brush = match visual {
            StepVisual::Err => ThemeBrush::SystemCritical,
            _ => ThemeBrush::AccentText,
        };
        text_children.push(
            TextBlock::new()
                .text(meta)
                .font_size(11.5)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(meta_brush)
                .into(),
        );
    }

    fluent_card(
        Grid::new()
            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .column_spacing(14.0)
            .children((
                FontIcon::new()
                    .glyph(glyph)
                    .font_size(18.0)
                    .foreground(icon_brush)
                    .vertical_alignment(VerticalAlignment::Center),
                StackPanel::new()
                    .grid_column(1)
                    .spacing(2.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children(text_children),
                Border::new()
                    .grid_column(2)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(actions),
            ))
            .into(),
    )
}

fn write_temp_icon() -> Option<String> {
    let hash = crate::patcher::sha256_bytes(ICON_BYTES);
    let short = &hash[..12];
    let path = std::env::temp_dir().join(format!("jp-game-patcher-icon-{short}.ico"));
    if !path.is_file() {
        std::fs::write(&path, ICON_BYTES).ok()?;
    }
    path.to_str().map(|s| s.to_string())
}
