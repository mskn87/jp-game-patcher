#![windows_subsystem = "windows"]

use std::env;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::process::{self, Command};

fn show_error_box(title: &str, message: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: isize,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: u32,
        ) -> i32;
    }
    const MB_OK_ICONERROR: u32 = 0x0000_0010;
    let t: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
    let m: Vec<u16> = OsStr::new(message).encode_wide().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(0, m.as_ptr(), t.as_ptr(), MB_OK_ICONERROR);
    }
}

fn main() {
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            show_error_box("JP Game Patcher", &format!("実行パスの取得に失敗しました: {e}"));
            process::exit(1);
        }
    };
    let Some(root_dir) = exe.parent() else {
        show_error_box("JP Game Patcher", "親フォルダを取得できませんでした。");
        process::exit(1);
    };

    let app_dir = root_dir.join("app");
    let target_exe = app_dir.join("jp-game-patcher.exe");

    if !target_exe.is_file() {
        show_error_box(
            "JP Game Patcher — 起動できません",
            "app\\jp-game-patcher.exe が見つかりません。\n\nZIP を展開したフォルダ内にある「app」フォルダと同じ場所に置いたまま起動してください。",
        );
        process::exit(1);
    }

    let args: Vec<_> = env::args_os().skip(1).collect();
    let is_cli = matches!(
        args.first().and_then(|s| s.to_str()),
        Some("--apply" | "--restore")
    );
    let mut cmd = Command::new(&target_exe);
    cmd.args(&args);

    if is_cli {
        // CLI mode: preserve caller CWD for relative paths, wait and forward exit code
        match cmd.status() {
            Ok(st) => process::exit(st.code().unwrap_or(1)),
            Err(e) => {
                show_error_box(
                    "JP Game Patcher — 起動エラー",
                    &format!("本体アプリの起動に失敗しました:\n{e}"),
                );
                process::exit(1);
            }
        }
    } else {
        // GUI mode: run with app\ as CWD, spawn detached and exit launcher immediately
        cmd.current_dir(&app_dir);
        if let Err(e) = cmd.spawn() {
            show_error_box(
                "JP Game Patcher — 起動エラー",
                &format!("本体アプリの起動に失敗しました:\n{e}"),
            );
            process::exit(1);
        }
    }
}
