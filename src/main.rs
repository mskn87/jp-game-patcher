#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod game_detect;
mod game_lang;
mod games;
mod patch_sources;
mod patcher;
mod unity_assets;

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    if args.len() >= 2 && (args[1] == "--apply" || args[1] == "--restore") {
        return run_cli(&args);
    }

    windows_reactor::App::run_component::<app::PatcherApp>(())?;
    Ok(())
}

fn run_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let profile = games::GameId::ShadowrunReturns.profile();
    match args[1].as_str() {
        "--apply" => {
            if args.len() < 5 {
                eprintln!("Usage: --apply <game_dir> <font_kit> <translation_pack>");
                std::process::exit(2);
            }
            let game = profile
                .normalize_game_dir(&PathBuf::from(&args[2]))
                .ok_or("有効なゲームフォルダではありません")?;
            let fk = PathBuf::from(&args[3]);
            let tr = PathBuf::from(&args[4]);
            let res = profile.apply(&game, &fk, &tr, |p, msg| {
                println!("[{:3.0}%] {msg}", p * 100.0);
            })?;
            println!(
                "APPLY_OK tex={} mb={} txt={} orig={} new={} lang_auto={}",
                res.stats.textures_replaced,
                res.stats.monobehaviours_replaced,
                res.stats.text_assets_replaced,
                res.stats.original_size,
                res.stats.new_size,
                res.language_auto_configured
            );
            Ok(())
        }
        "--restore" => {
            if args.len() < 3 {
                eprintln!(
                    "Usage: --restore <game_dir> [--stash-external | --overwrite-external]"
                );
                std::process::exit(2);
            }
            let action = match args.get(3).map(|s| s.as_str()) {
                None => patcher::ExternalResourcesAction::AbortIfModified,
                Some("--stash-external") => patcher::ExternalResourcesAction::StashAndRestore,
                Some("--overwrite-external") => {
                    patcher::ExternalResourcesAction::OverwriteWithoutStash
                }
                Some(flag) => {
                    eprintln!("Unknown option: {flag}");
                    std::process::exit(2);
                }
            };
            let game = profile
                .normalize_game_dir(&PathBuf::from(&args[2]))
                .ok_or("有効なゲームフォルダではありません")?;
            let res = profile.restore_with_action(&game, action, |p, msg| {
                println!("[{:3.0}%] {msg}", p * 100.0);
            })?;
            if let Some(stashed) = res.stashed_external_resources {
                println!("RESTORE_OK stashed={}", stashed.display());
            } else {
                println!("RESTORE_OK");
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}
