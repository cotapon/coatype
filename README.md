# CoAType (コエタイプ)

**話すだけで、どのアプリにも文字入力。** 文字起こしには、自分で選んだ Whisper 互換の STT を使います。

[![GitHub release](https://img.shields.io/github/v/release/cotapon/coatype?label=最新版&color=brightgreen)](https://github.com/cotapon/coatype/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows-lightgrey)

[English](README.en.md) | 日本語

**[→ 最新版をダウンロード (macOS / Windows)](https://github.com/cotapon/coatype/releases/latest)**

キーを押しながら話すと、OpenAI 互換の音声文字起こし API でテキストにして、いま使っているアプリのカーソル位置に入力するデスクトップアプリです。メニューバー（Windows はタスクトレイ）に常駐します。

![録音中・ハンズフリー・文字起こし中・エラー表示のオーバーレイ](docs/assets/screenshots/overlay.png)

> **サポート方針**: CoAType は個人がメンテナンスしているプロジェクトです。対応はベストエフォートで行っており、すべての Issue・機能要望に対応できるとは限りません。貢献方法は [CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。

---

## 特長

- **STT を自分で選べる** — OpenAI・Groq・Azure OpenAI のほか、自分で立てた Whisper サーバー (whisper.cpp / faster-whisper など) も使えます。音声は設定したエンドポイントにだけ送られます
- **サブスクリプション不要** — アプリは無料・オープンソース (MIT)。費用は使う STT の料金だけです
- **どのアプリでも使える** — エディタ、ブラウザ、チャット、ターミナルなど、文字を入力できる場所ならどこでも

## 機能

- **押している間だけ録音 (Push-to-Talk)** — 録音キーを押しながら話し、離すと文字起こしして入力
- **ハンズフリー** — 録音キーを素早く 2 回押すと、キーを離しても録音を続けます。もう一度押すと停止。オーバーレイの ✕ で取り消し
- **クリップボードを汚さない入力 (macOS)** — 対応アプリではアクセシビリティ API で直接入力し、クリップボードの中身を変えません。非対応アプリは貼り付けで入力し、元のクリップボードを復元します
- **直前の結果を貼り付け** — 最後の文字起こし結果をもう一度入力 (macOS の既定キーは `⌃⌘V`。Windows は設定画面で割り当て)
- **分かりやすいエラー表示** — STT が応答しない・認証に失敗したなどの原因をオーバーレイに表示。応答がないときは 1 回だけ自動で再試行
- **カスタム辞書** — よく誤変換される語を置き換え (CSV / Dragon TXT 形式のインポート・エクスポート対応)
- **文字起こし履歴** — ローカルに保存し、設定画面から確認・コピー・削除
- **英語翻訳モード** — `/v1/audio/translations` で話した内容を英語にして入力
- **自動アップデート** — 新しいバージョンを起動時に確認

| 一般設定 | 履歴 |
|---|---|
| ![一般設定](docs/assets/screenshots/settings-general.png) | ![履歴](docs/assets/screenshots/settings-history.png) |

---

## 動作環境

| OS | 対応 |
|---|---|
| macOS | 13 (Ventura) 以降、**Apple Silicon** (M1 以降) |
| Windows | 10 / 11 (x64) |

Intel Mac 向けのビルドは配布していません (ソースからビルドすれば動く可能性があります)。

## インストール

### macOS

1. [Releases](https://github.com/cotapon/coatype/releases/latest) から `CoAType_x.y.z_aarch64.dmg` をダウンロード
2. DMG を開き、`CoAType.app` を「アプリケーション」フォルダにドラッグ
3. CoAType を起動 (Apple の公証済みなので、そのまま開けます)
4. 下の「[必要な権限](#必要な権限-macos)」を許可

### Windows

1. [Releases](https://github.com/cotapon/coatype/releases/latest) から `CoAType_x.y.z_x64-setup.exe` をダウンロードして実行
2. Windows 版はコード署名をしていないため、**「Windows によって PC が保護されました」(SmartScreen) と表示されることがあります**。「詳細情報」→「実行」で続行してください

## 必要な権限 (macOS)

| 権限 | 用途 | 設定場所 |
|---|---|---|
| マイク | 録音 | 初回の録音時に確認ダイアログが出ます |
| アクセシビリティ | ショートカットキーの監視と文字入力 | システム設定 → プライバシーとセキュリティ → アクセシビリティ → CoAType をオン |

アクセシビリティを許可すると、アプリを再起動しなくても数秒でショートカットが使えるようになります。

> アップデート後などにショートカットが効かなくなった場合は、アクセシビリティの一覧から CoAType を「−」で削除し、「+」で追加し直してください。

## 初期設定

メニューバー (Windows はタスクトレイ) の CoAType アイコン → **Settings…** を開きます。

1. **モデル設定** — STT のエンドポイント URL・モデル名・認証方式を入力
2. **API キー** — STT の API キーを保存 (macOS はキーチェーン、Windows は資格情報マネージャーに保存されます)
3. **一般設定** — 「録音テスト」で、話した内容が文字起こしされるか確認

### STT の設定例

| サービス | エンドポイント URL | モデル | 認証方式 |
|---|---|---|---|
| OpenAI | `https://api.openai.com` | `whisper-1` | Bearer トークン |
| Groq | `https://api.groq.com/openai` | `whisper-large-v3-turbo` | Bearer トークン |
| ローカル (whisper.cpp / faster-whisper など) | `http://localhost:8080` | サーバーによる | 認証なし |
| Azure OpenAI | `https://<resource>.openai.azure.com/openai/deployments/<deploy>` | (デプロイに含まれる) | カスタムヘッダー (`api-key`) |

OpenAI 互換の `/v1/audio/transcriptions` を持つサービスなら使えます。URL の末尾に `/v1` は付けないでください。

## 使い方

| 操作 | 既定のキー (macOS) | 既定のキー (Windows) |
|---|---|---|
| 押している間だけ録音 | 右 Option (`⌥`) | 右 Ctrl |
| ハンズフリー開始 / 停止 | 録音キーを素早く 2 回 | 録音キーを素早く 2 回 |
| 録音の取り消し (ハンズフリー中) | オーバーレイの ✕ | オーバーレイの ✕ |
| 直前の結果を貼り付け | `⌃⌘V` | (未割り当て) |

キーは **一般設定 → キーバインド** で変更・追加できます。「キャンセル」や「ハンズフリー開始」に専用キーを割り当てることもできます。

> **ショートカットに使えないキー (macOS)**: `Shift + Space` のように文字キーを含む組み合わせは、日本語入力 (IME) が先に受け取ってしまうため使えません。Option / Control / Command の単独キーや、`⌃⌘V` のように ⌘ / Ctrl を含む組み合わせを使ってください。

## プライバシー

- 音声は、設定した STT エンドポイントにだけ送信されます。CoAType の開発者や第三者のサーバーには送りません
- 文字起こし履歴と設定は、この PC の中にだけ保存されます (履歴は設定画面から全件削除できます)
- API キーは OS の資格情報ストア (macOS キーチェーン / Windows 資格情報マネージャー) に保存します。環境変数 `COATYPE_API_KEY` でも指定できます
- アップデートの確認のため、起動時に GitHub Releases にアクセスします

---

## トラブルシューティング

### ショートカットが反応しない

1. アクセシビリティの許可を確認 ([必要な権限](#必要な権限-macos))
2. 設定画面の **一般設定** 上部が「**Listening Ready**」(緑) になっているか確認
3. 他の音声入力アプリと同じキーを使っていないか確認

### 「STT が応答しません」「API キーが無効です」などと表示される

オーバーレイには短い要約が出ます。設定画面の「録音テスト」を使うと、詳しい原因と確認すべき設定が表示されます。

- **STT が応答しません** — エンドポイント URL・ネットワーク・サーバーの状態を確認
- **API キーが無効です** — API キーと認証方式を確認
- **URL が見つかりません** — エンドポイント URL を確認 (末尾の `/v1` は不要)

### 文字が入力されない

入力先のアプリにフォーカスがあるか確認してください。それでも入らない場合は、**履歴** から結果をコピーできます。

### ログの場所

不具合を報告していただく際は、ログを添えてもらえると原因を調べやすくなります。

- macOS: `~/Library/Logs/jp.co.cotapon.coatype/coatype.log`
- Windows: `%LOCALAPPDATA%\jp.co.cotapon.coatype\logs\coatype.log`

---

## 開発

### 必要なもの

- [Node.js](https://nodejs.org/) 20 以降
- [Rust](https://rustup.rs/) (stable)
- macOS: Xcode Command Line Tools / Windows: [Tauri の前提条件](https://tauri.app/start/prerequisites/)

```bash
git clone https://github.com/cotapon/coatype
cd coatype
npm install
npm run tauri dev   # Rust + Vite のホットリロード
```

初回は Rust のコンパイルに 5〜10 分かかります。

### チェック (CI と同じ)

```bash
npm run typecheck && npm run lint && npm run format:check
cargo fmt --check --manifest-path src-tauri/Cargo.toml
cargo clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
npm test            # cargo test (HTTP はモック。実際の API は呼びません)
```

### デバッグ

- 詳細ログ: `RUST_LOG=debug npm run tauri dev`
- フロントエンドの DevTools: `npm run tauri dev` 中に `Cmd + Option + I`
- キーチェーンに保存された API キーの確認: `security find-generic-password -s "jp.co.cotapon.coatype" -w`
- 開発時、ターミナルから起動したアプリにはアクセシビリティの許可が付かないことがあります。その場合はターミナルアプリ自体をアクセシビリティに追加してください

### 構成

アーキテクチャと macOS 固有の注意点は [CLAUDE.md](CLAUDE.md)、仕様は [docs/SPEC.md](docs/SPEC.md) にまとめています。
キー監視には [rdev](https://github.com/Narsil/rdev) を改変して同梱しています (変更点は [src-tauri/vendor/rdev/COATYPE_CHANGES.md](src-tauri/vendor/rdev/COATYPE_CHANGES.md))。

### リリース

`v*` タグを push すると、GitHub Actions の `release.yml` が macOS (署名・公証済み) と Windows のビルドを下書きのリリースにアップロードし、両方の配布物と自動アップデート用の `latest.json` が揃ったことを確認してから公開します。片方のビルドが失敗した場合は公開されないので、`gh run rerun <run id> --failed` で再実行してください。

配布物にはビルド来歴の証明が付いています (v1.3.1 以降)。ダウンロードしたファイルが、このリポジトリから GitHub Actions でビルドされたものかは次のコマンドで確認できます。

```bash
gh attestation verify CoAType_<version>_aarch64.dmg -R cotapon/coatype
```

---

## License

[MIT](LICENSE) © cotapon
