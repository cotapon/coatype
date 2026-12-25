# CoAType

**Talk, and it types — into any app.** Push-to-talk voice typing for macOS and Windows, powered by the Whisper-compatible speech-to-text service of your choice.

[![GitHub release](https://img.shields.io/github/v/release/cotapon/coatype?color=brightgreen)](https://github.com/cotapon/coatype/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-macOS%20%7C%20Windows-lightgrey)

English | [日本語](README.md)

**[→ Download the latest release (macOS / Windows)](https://github.com/cotapon/coatype/releases/latest)**

Hold a key and speak. CoAType sends the recording to an OpenAI-compatible transcription API and types the text at the cursor of the app you are using. It lives in the menu bar (system tray on Windows).

![Overlay: recording, hands-free, transcribing, error](docs/assets/screenshots/overlay.png)

> **Note:** The app's UI is currently in **Japanese** only. Transcription works in any language your STT service supports.
>
> **Support policy:** CoAType is maintained by one person on a best-effort basis. Not every issue or feature request can be addressed. See [CONTRIBUTING.md](CONTRIBUTING.md).

---

## Why CoAType

- **Bring your own STT** — OpenAI, Groq, Azure OpenAI, or your own Whisper server (whisper.cpp, faster-whisper, …). Audio is sent only to the endpoint you configure.
- **No subscription** — The app is free and open source (MIT). You only pay for the STT service you use, if anything.
- **Works everywhere you type** — editors, browsers, chat apps, terminals.

## Features

- **Push-to-talk** — hold the record key while speaking; release to transcribe and insert.
- **Hands-free** — double-tap the record key to keep recording after you let go; press it again to stop. Cancel with the ✕ on the overlay.
- **Leaves your clipboard alone (macOS)** — in supported apps the text is inserted directly via the Accessibility API. Other apps fall back to paste, and your clipboard is restored afterwards.
- **Paste last result** — insert the most recent transcription again (`⌃⌘V` by default on macOS; assign a key in settings on Windows).
- **Clear error messages** — the overlay tells you why something failed (no response, invalid API key, …). Unresponsive requests are retried once automatically.
- **Custom dictionary** — fix words that are often mis-transcribed (CSV / Dragon TXT import and export).
- **History** — stored locally; view, copy, or delete it from the settings window.
- **Translate to English** — uses `/v1/audio/translations`.
- **Auto-update** — checks for new versions on launch.

| General settings | History |
|---|---|
| ![General settings](docs/assets/screenshots/settings-general.png) | ![History](docs/assets/screenshots/settings-history.png) |

---

## Requirements

| OS | Supported |
|---|---|
| macOS | 13 (Ventura) or later, **Apple Silicon** |
| Windows | 10 / 11 (x64) |

Intel Mac builds are not distributed (building from source may work).

## Installation

### macOS

1. Download `CoAType_x.y.z_aarch64.dmg` from [Releases](https://github.com/cotapon/coatype/releases/latest).
2. Open the DMG and drag `CoAType.app` into Applications.
3. Launch CoAType (the app is notarized by Apple).
4. Grant the [permissions](#permissions-macos) below.

### Windows

1. Download and run `CoAType_x.y.z_x64-setup.exe` from [Releases](https://github.com/cotapon/coatype/releases/latest).
2. The Windows build is not code-signed, so **SmartScreen may show "Windows protected your PC"**. Click "More info" → "Run anyway".

## Permissions (macOS)

| Permission | Used for | Where |
|---|---|---|
| Microphone | Recording | A prompt appears on first recording |
| Accessibility | Global shortcuts and typing text | System Settings → Privacy & Security → Accessibility → enable CoAType |

Once Accessibility is granted, shortcuts start working within a few seconds — no restart needed.

> If shortcuts stop working after an update, remove CoAType from the Accessibility list with "−" and add it again with "+".

## Setup

Open the CoAType icon in the menu bar (system tray on Windows) → **Settings…**

1. **モデル設定 (Models)** — enter the STT endpoint URL, model name, and auth type.
2. **APIキー (API Key)** — save your STT API key (stored in the macOS Keychain / Windows Credential Manager).
3. **一般設定 (General)** — click **録音テスト (Test recording)** to check that transcription works.

### STT examples

| Service | Endpoint URL | Model | Auth |
|---|---|---|---|
| OpenAI | `https://api.openai.com` | `whisper-1` | Bearer token |
| Groq | `https://api.groq.com/openai` | `whisper-large-v3-turbo` | Bearer token |
| Local (whisper.cpp / faster-whisper, …) | `http://localhost:8080` | depends on server | None |
| Azure OpenAI | `https://<resource>.openai.azure.com/openai/deployments/<deploy>` | (part of deployment) | Custom header (`api-key`) |

Any service with an OpenAI-compatible `/v1/audio/transcriptions` endpoint works. Do not include `/v1` at the end of the URL.

## Usage

| Action | Default key (macOS) | Default key (Windows) |
|---|---|---|
| Record while held | Right Option (`⌥`) | Right Ctrl |
| Start / stop hands-free | Double-tap the record key | Double-tap the record key |
| Cancel (hands-free) | ✕ on the overlay | ✕ on the overlay |
| Paste last result | `⌃⌘V` | (unassigned) |

Change or add keys under **一般設定 (General) → キーバインド (Key bindings)**. You can also assign dedicated keys for cancel and hands-free.

> **Keys that cannot be used (macOS):** combinations with a character key such as `Shift + Space` are consumed by input methods (IME) first. Use a single modifier key (Option / Control / Command) or a combination with ⌘ / Ctrl such as `⌃⌘V`.

## Privacy

- Audio is sent only to the STT endpoint you configure — never to the CoAType developer or any other third party.
- Transcription history and settings are stored only on your computer (history can be cleared from the settings window).
- The API key is kept in the OS credential store (macOS Keychain / Windows Credential Manager). It can also be provided via the `COATYPE_API_KEY` environment variable.
- On launch, CoAType contacts GitHub Releases to check for updates.

---

## Troubleshooting

**Shortcuts don't work** — check the Accessibility permission, make sure the top of the General settings shows **Listening Ready** (green), and that no other dictation app uses the same key.

**An error appears on the overlay** — the overlay shows a short summary. Use **録音テスト (Test recording)** in the settings window to see the full reason and what to check (endpoint URL, network, API key, auth type).

**Text is not inserted** — make sure the target app has focus. You can always copy the result from **履歴 (History)**.

**Logs** — please attach them to bug reports:

- macOS: `~/Library/Logs/jp.co.cotapon.coatype/coatype.log`
- Windows: `%LOCALAPPDATA%\jp.co.cotapon.coatype\logs\coatype.log`

---

## Development

Requirements: [Node.js](https://nodejs.org/) 20+, [Rust](https://rustup.rs/) (stable), and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```bash
git clone https://github.com/cotapon/coatype
cd coatype
npm install
npm run tauri dev
```

Checks (same as CI):

```bash
npm run typecheck && npm run lint && npm run format:check
cargo fmt --check --manifest-path src-tauri/Cargo.toml
cargo clippy --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
npm test   # cargo test; HTTP is mocked, no real API calls
```

Architecture notes and macOS pitfalls are in [CLAUDE.md](CLAUDE.md) and [docs/SPEC.md](docs/SPEC.md) (Japanese). Keyboard monitoring uses a modified copy of [rdev](https://github.com/Narsil/rdev); see [src-tauri/vendor/rdev/COATYPE_CHANGES.md](src-tauri/vendor/rdev/COATYPE_CHANGES.md).

Pushing a `v*` tag runs `release.yml`: it builds a signed and notarized macOS app plus the Windows installer into a draft release, and publishes it only after both builds and the updater's `latest.json` are present. If one build fails, nothing is published; re-run it with `gh run rerun <run id> --failed`.

Release assets carry GitHub build provenance attestations (v1.3.1 and later). To check that a download was built from this repository by GitHub Actions:

```bash
gh attestation verify CoAType_<version>_aarch64.dmg -R cotapon/coatype
```

## License

[MIT](LICENSE) © cotapon
