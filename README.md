<h1 align="center">
  <img src="docs/images/banner.svg" width="100%" alt="JP Game Patcher">
</h1>

<p align="center">
  <strong>海外PCゲームに、有志の日本語化パッチを。</strong><br>
  適用・バックアップ・復元をひとつの画面で。
</p>

<p align="center">
  <a href="https://github.com/mskn87/jp-game-patcher/releases/latest"><img src="docs/images/download.svg" width="202" alt="最新版をダウンロード"></a>
  <a href="#導入ガイド"><img src="docs/images/guide.svg" width="130" alt="導入ガイド"></a>
</p>

<p align="center">
  <a href="#元の環境に戻す">復元方法</a>　·　<a href="#よくある質問">よくある質問</a>　·　<a href="https://github.com/mskn87/jp-game-patcher/issues">不具合を報告</a>
</p>

## 対応ゲーム

各ゲームで用意するファイルや具体的な適用手順、ゲーム内での設定方法はそれぞれの解説記事を確認してください。本ツールにはゲーム本体のデータや有志の日本語化ファイルは同梱していません。

| 対象ゲーム | 導入手順・必要ファイル（ブログ） |
| :--- | :--- |
| Shadowrun Returns（単体版） | [解説記事を見る ↗](https://beep.red/archives/93) |

今後も対応タイトルを順次追加していく予定です。

## 導入ガイド

### 1. Windows 版をダウンロード

[最新リリースの Assets](https://github.com/mskn87/jp-game-patcher/releases/latest) から ZIP をひとつ選びます。どちらも Windows 10 / 11（x64）用です。迷ったら **自己完結版** を選んでください。

| 配布版 | ファイル名の末尾 |
| :--- | :--- |
| 自己完結版（推奨） | `-windows-x64.zip` |
| 軽量版 | `-windows-x64-lite.zip` |

自己完結版は Windows App Runtime 2.6.4 を同梱しています。軽量版には [Windows App Runtime（x64）](https://learn.microsoft.com/ja-jp/windows/apps/windows-app-sdk/downloads) の 2.x 系でバージョン 2.6.4 以上が必要です。

ツールの ZIP を展開し、`JP Game Patcher.exe` を起動します。自己完結版では隣にある `app` フォルダもそのまま残してください。

### 2. ゲームとパッチを指定

対象ゲームを完全に終了してから、画面上部のプルダウンでタイトルを選びます。ゲームフォルダが自動検出された場合も、パスが現在のインストール先と一致しているか確認してください。必要なパッチファイルは対応ゲーム一覧の解説記事を見て指定します。

<p align="center">
  <img src="docs/images/patcher-window.jpg" width="600" alt="JP Game Patcher の操作画面の例。上部で対象ゲームを選び、下の各項目にゲームフォルダと必要なパッチファイルを指定します。">
</p>

> [!TIP]
> タイトルによっては、ZIP や RAR などのアーカイブを解凍せずウィンドウにドロップして指定できます。解凍済みのフォルダにも対応しています。

### 3. 日本語化してプレイ

「日本語化パッチを適用する」をクリックします。初回は元ファイルを自動でバックアップし、生成したデータの整合性を確認してから置き換えます。完了メッセージが出たらゲームを起動してください。

適用後にゲーム内で設定が必要な場合は、対応ゲーム一覧の解説記事を見て進めてください。言語設定の自動切替に対応したタイトルでは適用時に自動で切り替わります。

## 元の環境に戻す

ゲームを終了し、適用時と同じゲームフォルダを指定して「元の環境に戻す」をクリックします。バックアップを SHA-256 で検証し、元ファイルとツールが変更した言語設定を復元します。

> [!IMPORTANT]
> バックアップフォルダはゲームフォルダ内に作成されます。復元が終わるまで移動・削除しないでください。

別の MOD などで対象ファイルが変更されている場合は、復元前に確認画面が開きます。現在の変更も残すときは「退避して元に戻す」を選んでください。退避ファイルは対象ファイルと同じフォルダ内に保存されます。

## よくある質問

<details>
<summary>ゲームフォルダが見つからないときは？</summary>

「フォルダ選択」からゲームのインストール先を指定します。どのフォルダを選ぶかは対応ゲーム一覧の解説記事で確認できます。

</details>

<details>
<summary>Windows 11 で起動がブロックされたら？</summary>

配布版の実行ファイルは未署名です。警告に表示されている機能名を確認してください。

- Microsoft Defender SmartScreen では、警告の「詳細情報」に「実行」が表示される場合があります。実行前に配布元とファイルのハッシュを確認してください。
- スマート アプリ コントロール（SAC）では未署名でも Microsoft の判定で起動できる場合があります。ブロックされた場合、アプリ単位で許可する設定はありません。自分でビルドした場合も判定の対象です。

SAC をオフにする場合は、Windows セキュリティの「アプリとブラウザー コントロール」から「スマート アプリ コントロールの設定」を開きます。オフにすると PC 全体の保護に影響します。再度オンにできる条件は Windows の更新状況や設定によって異なるため、[Microsoft 公式 FAQ](https://support.microsoft.com/ja-jp/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) をご確認ください。

</details>

<details>
<summary>ダウンロードした ZIP を確認するには？</summary>

[Releases](https://github.com/mskn87/jp-game-patcher/releases) から、ZIP と同じバージョンの `SHA256SUMS.txt` を取得します。保存先で PowerShell を開き、次のコマンドで表示されるハッシュと一覧の同じファイル名の値を照合してください。

```powershell
Get-FileHash -Path .\jp-game-patcher-*-windows-x64*.zip -Algorithm SHA256
```

一致しない場合は実行せず、配布元からダウンロードし直してください。

</details>

## 開発・ビルド情報

[![Windows ビルドとテスト](https://github.com/mskn87/jp-game-patcher/actions/workflows/release.yml/badge.svg?branch=main)](https://github.com/mskn87/jp-game-patcher/actions/workflows/release.yml)

Rust と `windows-reactor`（WinUI 3）で実装しています。[ゲームごとの処理](src/games/)と[パッチの適用・復元処理](src/patcher.rs)を分け、[GitHub Actions](.github/workflows/release.yml) でテストと配布パッケージの作成を行います。

<details>
<summary>ソースからビルドする</summary>

Windows x64 で Rust の MSVC ツールチェーンと Visual Studio の C++ ビルドツールを用意し、リポジトリのルートで実行します。自己完結版の初回ビルドにはランタイムのダウンロードが必要です。

```powershell
# テスト
cargo test --locked

# 軽量版とランチャー
cargo build --locked --release --target x86_64-pc-windows-msvc --bin jp-game-patcher --bin jp-game-patcher-launcher

# 自己完結版の本体
cargo build --locked --release --target x86_64-pc-windows-msvc --features self-contained --bin jp-game-patcher --target-dir target-sc

# 両方の ZIP と SHA256SUMS.txt を dist に出力
.\scripts\package-release.ps1 -Version v1.0.0
```

</details>

## ライセンス

本ツールのソースコードと独自の実行ファイルには [MIT License](LICENSE) が適用されます。自己完結版に同梱する Windows App Runtime は Microsoft の再頒布ライセンスに従います。
