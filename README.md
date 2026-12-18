# CoAType (コエタイプ)

**Voice Typing for cotapon** — Powered by OpenAI-compatible Speech-to-Text

[![GitHub release](https://img.shields.io/github/v/release/cotapon/coatype?label=最新版&color=brightgreen)](https://github.com/cotapon/coatype/releases/latest)

**[→ 最新版をダウンロード (macOS / Windows)](https://github.com/cotapon/coatype/releases/latest)**

音声を録音してOpenAI互換の音声文字起こしAPIでテキスト化し、アクティブなアプリケーションに直接テキストを入力するデスクトップアプリです（macOS / Windows 対応）。

> **サポート方針**: CoAType は個人がメンテナンスしているプロジェクトです。対応はベストエフォートで行っており、すべての Issue・機能要望に対応できるとは限りません。貢献方法は [CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。

---

## 機能

- **Push-to-Talk / Toggle** — ショートカットキー長押しまたはトグルで録音
- **ダブルタップでハンズフリー** — 録音キーを素早く2回押すとキーを離しても録音を継続し、もう一度押すと停止（設定でオフ可）
- **直前の結果を貼り付け** — 最後の文字起こし結果をもう一度入力。macOS の既定キーは `⌃⌘V`（変更可）。Windows は既定では未割り当てのため、設定の「キーバインドを追加」から割り当てる
- **OpenAI互換 STT 対応** — OpenAI Whisper・Groq・ローカル Whisper サーバーなど、OpenAI互換の `/v1/audio/transcriptions` エンドポイントを持つ任意のサービスを利用可能
- **英語翻訳モード** — `/v1/audio/translations` エンドポイントで日本語→英語翻訳
- **カスタム辞書** — CSV / Dragon TXT 形式で固定文字列置換ルールを管理
- **テキスト挿入** — クリップボード経由（Cmd+V）で日本語・絵文字含む全文字に対応
- **文字起こし履歴** — SQLiteに保存、設定画面で確認・削除
- **macOS Keychain** — APIキーを安全に保管

---

## 必要な権限 (macOS)

### 1. マイク

アプリ起動後、macOS がマイクアクセス許可ダイアログを表示します。許可してください。

手動で確認: **システム設定 → プライバシーとセキュリティ → マイク → CoAType**

### 2. アクセシビリティ (グローバルショートカット用)

rdev によるグローバルキー監視にはアクセシビリティ権限が必要です。

**手順:**

1. **システム設定 → プライバシーとセキュリティ → アクセシビリティ** を開く
2. 左下の `+` ボタンをクリックして `CoAType.app` を追加
3. チェックをオンにする

> 権限なしでも起動しますが、ショートカットキーが反応しません。

---

## セットアップ

### 前提条件

- macOS 13.0 (Ventura) 以降
- [Node.js](https://nodejs.org/) 18+
- [Rust](https://rustup.rs/) (stable)
- [Tauri CLI v2](https://tauri.app/)

```bash
npm install -g @tauri-apps/cli
```

### インストール

```bash
git clone https://github.com/cotapon/coatype
cd coatype
npm install
```

### APIキーの設定

**方法1: 環境変数 (開発時推奨)**

```bash
export COATYPE_API_KEY=your-api-key-here
```

**方法2: 設定画面から保存 (Keychain)**

アプリ起動後、メニューバーアイコン → Settings → **API Key** タブでキーを入力して保存。

---

## 開発

```bash
# Tauri 開発サーバー起動 (Rust + Vite のホットリロード)
npm run tauri dev
```

初回はRustのコンパイルに5〜10分かかります。

### テスト

```bash
# プロジェクトルートから実行
npm test
```

テストはすべて [mockito](https://github.com/lipanski/mockito) を使った HTTP モックテストです。実際の API は叩きません。

### デバッグ

#### Rust ログ出力

```bash
RUST_LOG=debug npm run tauri dev
```

`tracing` クレートのログがターミナルに出力されます。キーイベント受信・録音開始/終了・STT レスポンスなどが確認できます。

特定クレートのみに絞りたい場合:

```bash
RUST_LOG=coatype=debug,warn npm run tauri dev
```

#### ショートカットのデバッグ

Settings → **General** ペインの上部カードに現在の状態が表示されます。

- **Listening Ready** (緑) — リスナーが起動しキーを監視中
- **起動中…** (グレー) — リスナーの初期化中
- **リスナー停止** (赤) — アクセシビリティ権限がないか、リスナーの起動に失敗

ショートカットが反応しない場合は `RUST_LOG=debug` でキーイベントがアプリに届いているか確認してください。

#### APIキー / Keychain のデバッグ

```bash
# Keychain に保存されたキーを確認
security find-generic-password -s "jp.co.cotapon.coatype" -w
```

`COATYPE_API_KEY` 環境変数が設定されている場合は Keychain より優先されます。

#### フロントエンド (React) のデバッグ

`npm run tauri dev` 実行中に DevTools を開けます:

- macOS: `Cmd + Option + I`
- または Settings 画面上で右クリック → 「検証」

---

## 配布

### リリースビルド

GitHub Actions の `release.yml` が自動的にリリースビルドを作成します。
タグをプッシュするとワークフローが起動し、GitHub Releases に DMG が公開されます。

```bash
git tag v1.x.x
git push origin v1.x.x
```

自動アップデート機能 (Tauri Updater) が有効なため、既存ユーザーには自動的に更新が通知されます。

### インストール手順 (受け取り手向け)

1. DMG をダウンロードしてダブルクリック → `CoAType.app` を `/Applications` にドラッグ
2. **初回起動**: Gatekeeper の警告が出るため、`/Applications/CoAType.app` を **右クリック → 開く** → ダイアログの「開く」をクリック
   - または: 一度ダブルクリック → 警告 → システム設定 → プライバシーとセキュリティ → 下部の「開く」
3. **アクセシビリティ権限を付与**: システム設定 → プライバシーとセキュリティ → アクセシビリティ → CoAType をオンに
4. API キーを設定: メニューバーアイコン → Settings → **API Key** タブ
5. ショートカットで録音 → 文字起こし → 挿入 を確認

> **注意**: 本アプリは ad-hoc 署名 (Apple Developer ID なし) のため初回起動時に警告が出ます。これは仕様です。  
> 警告を消したい場合: `xattr -dr com.apple.quarantine /Applications/CoAType.app` をターミナルで実行してください。

### 自動アップデート

Tauri Updater プラグインで実装済みです。起動時および設定画面を開いた際に自動チェックし、新バージョンがあれば確認ダイアログを表示 → ダウンロード → インストール → 再起動します。  
配信元は GitHub Releases の `latest.json` で、minisign 署名鍵で検証されます。

### 署名・公証

`release.yml` は Apple Developer ID 証明書による署名と Notarization に対応済みです。  
GitHub Secrets (`APPLE_CERTIFICATE` / `APPLE_CERTIFICATE_PASSWORD` / `APPLE_SIGNING_IDENTITY` / `APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID`) を登録すれば、タグプッシュ時のリリースビルドで自動的に署名・公証が有効になります。

**現状は証明書未登録のため ad-hoc 署名**で配布しています。そのため上記インストール手順のとおり初回起動時に Gatekeeper の警告が出ます。

---

## 設定

メニューバーアイコン → Settings で設定画面を開きます。

| 設定 | 説明 |
|---|---|
| Language | 文字起こし言語コード (例: `ja`, `en`) |
| Keybindings | 録音開始 / ハンズフリー開始 / キャンセル の各アクションにキーを割り当て |
| Translate to English | 文字起こし結果を英語に翻訳 (`/v1/audio/translations` を使用) |
| Show Overlay | 録音・処理中にオーバーレイインジケーターを画面下部に表示 |
| API Base URL | STT エンドポイントのベース URL (OpenAI 互換) |
| Model | 使用する STT モデル名 (例: `whisper-1`, `whisper-large-v3`) |
| Auth | 認証方式。`Bearer トークン`(OpenAI / Groq 等) / `カスタムヘッダー`(Azure 等) / `認証なし`(ローカルサーバー) |

### STT エンドポイント設定例

| サービス | API Base URL | Model | Auth |
|---|---|---|---|
| OpenAI | `https://api.openai.com` | `whisper-1` | Bearer |
| Groq | `https://api.groq.com/openai` | `whisper-large-v3-turbo` | Bearer |
| ローカル (whisper.cpp / faster-whisper 等) | `http://localhost:8080` | サーバー依存 | 認証なし |
| Azure OpenAI | `https://<resource>.openai.azure.com/openai/deployments/<deploy>` | (デプロイに含む) | カスタムヘッダー (`api-key`) |

---

## 既知の制約 (macOS 26 / Darwin 25.4+)

### 使用できないショートカットキー

macOS 26 (Sequoia 以降) から CGEventTap の動作が変わり、**Session レベルのタップでしか通常キーイベントを受信できなくなりました**。
その結果、以下の組み合わせは動作しません:

| 組み合わせ | 理由 |
|---|---|
| `Shift + Space` など文字キーを含むコンボ | 日本語 IME が Session レベルより先に消費する |
| HID レベルのタップ (rdev デフォルト) | macOS 26 でキーボードイベントが配信されない |

**動作するキー**: Right Option (`⌥`), Left Option, Right Control, Left Control, F5〜F8

### テキスト挿入の制約

クリップボード経由 (`Cmd+V`) でテキストを挿入するため:
- 元のクリップボード内容が上書きされます (挿入後に復元)
- ペーストを受け付けないアプリ (一部ターミナル等) では動作しません

---

## トラブルシューティング

### ショートカットが反応しない

1. アクセシビリティ権限を確認: [手順](#2-アクセシビリティ-グローバルショートカット用)
2. Settings → General 上部カードのリスナー状態が **Listening Ready** (緑) になっているか確認
3. macOS 26 の場合、`Shift+Space` などの文字キーコンボは使用できません。**Right Option** を推奨

### APIキーを保存したのに 401 エラーになる

Keychain に保存後、アプリを再起動せずにすぐ使えます (in-memory キャッシュが自動更新されます)。
それでも 401 の場合:
- Settings → API Key でキーを再入力して保存
- `COATYPE_API_KEY` 環境変数が設定されている場合はそちらが優先されます

### マイクが使えない

→ システム設定 → プライバシーとセキュリティ → マイク で CoAType を許可

### テキストが入力されない

→ クリップボード経由 (Cmd+V) を使用しています。入力先のアプリがペーストを受け付けることを確認してください

### Dock / Cmd+Tab のアイコンが更新されない

macOS の Dock と Cmd+Tab は、ビルドされたアプリ bundle 内の `Contents/Resources/icon.icns` を表示します。
このリポジトリでは元ファイルは `src-tauri/icons/icon.icns` です。

Tauri dev では、アイコンだけを変更しても Cargo が既存の `target/debug/coatype` を再利用し、古いアイコンが表示され続けることがあります。
その場合は、古い dev プロセスを止めてから CoAType のビルド成果物を消し、再起動してください。

```bash
# Vite dev server が残っている場合だけ実行
lsof -ti tcp:1420 | xargs kill

# CoAType の Rust/Tauri ビルド成果物を削除して、次回起動時に再ビルドさせる
cargo clean -p coatype --manifest-path src-tauri/Cargo.toml

# 開発アプリを再起動
npm run dev:tauri
```

`cargo clean` は macOS の Dock/IconServices キャッシュを直接削除するコマンドではありません。
再ビルド後も表示が古い場合は、Dock を再起動して表示キャッシュを読み直してください。

```bash
killall Dock
```

### API エラー

→ `COATYPE_API_KEY` または Keychain のキーが正しいか確認。設定した API エンドポイントに到達できるネットワーク環境か確認。

---

## License

[MIT](LICENSE) © cotapon
