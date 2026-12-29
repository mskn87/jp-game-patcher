fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("ProductName", "JP Game Patcher");
        res.set("FileDescription", "JP Game Patcher — ゲーム日本語化パッチ適用ツール");
        res.set("LegalCopyright", "Copyright (c) 2026 beep.red (MIT License)");
        res.compile().expect("Failed to compile Windows icon/version resources");
    }

    #[cfg(feature = "self-contained")]
    {
        windows_reactor_setup::as_self_contained();
    }
}
