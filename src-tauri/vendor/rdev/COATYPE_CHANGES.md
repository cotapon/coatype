# CoAType による変更点 / Changes made by CoAType

このディレクトリは [rdev](https://github.com/Narsil/rdev) 0.5.3 (MIT License, © 2020 Nicolas Patry)
のコピーに、CoAType 向けの変更を加えたものです。元のライセンスは [LICENSE](LICENSE) を参照してください。
`src-tauri/Cargo.toml` の `[patch.crates-io]` で crates.io 版と差し替えています。

This directory is a modified copy of [rdev](https://github.com/Narsil/rdev) 0.5.3
(MIT License, © 2020 Nicolas Patry). See [LICENSE](LICENSE) for the original license.
It replaces the crates.io version via `[patch.crates-io]` in `src-tauri/Cargo.toml`.

ソース中の変更箇所には `CoAType 変更` というコメントを付けています。
Modified places in the source are marked with a `CoAType 変更` comment.

## 変更点 / Changes (macOS)

| ファイル / File | 変更 / Change | 理由 / Why |
|---|---|---|
| `src/macos/grab.rs` | イベントタップを HID レベルから **Session** レベルに変更 / Event tap location HID → **Session** | macOS 26 (Darwin 25.4+) ではキーボードイベントが HID レベルのタップに届かない / Keyboard events are no longer delivered to HID-level taps on macOS 26 |
| `src/macos/grab.rs` | タップがタイムアウト等で無効化されたら即座に再有効化 / Re-enable the tap when the system disables it (`TapDisabledByTimeout` / `TapDisabledByUserInput`) | 他の音声入力アプリ等のタップと併用するとショートカットが効かなくなっていた / Shortcuts stopped working when other apps' event taps were running |
| `src/macos/grab.rs`, `src/macos/common.rs` | キーボード系イベントのみ購読 / Subscribe to keyboard events only | 負荷とタップ無効化の抑制 / Lower overhead, fewer tap timeouts |
| `src/macos/grab.rs` | キーリピートの KeyDown をコールバックに渡さない (押下を握り潰したキーのリピートは握り潰す) / Don't pass auto-repeat KeyDown to the callback (and swallow repeats of a swallowed key) | 解放イベントの取りこぼし検出と、ショートカットキーの二重動作防止 / Missed-release detection; prevent repeats of a consumed shortcut from reaching apps |
| `src/macos/grab.rs`, `src/lib.rs` | `COATYPE_SYNTHETIC_EVENT_MARKER` の付いた合成イベントをコールバックに渡さない / Skip synthetic events marked with `COATYPE_SYNTHETIC_EVENT_MARKER` | CoAType 自身が送る ⌘V に反応しないため / Ignore CoAType's own ⌘V |
| `src/macos/common.rs` | 修飾キーの押下/解放を左右別のデバイス依存フラグで判定 / Detect modifier press/release from the side-specific device flags | 左右の修飾キーを同時に使うと押下/解放を取り違えていた / Press/release was misdetected when both sides were held |
| `src/macos/common.rs` | `CGEventTapOption::Default` の feature gate を除去 / Remove the feature gate on `CGEventTapOption::Default` | `ListenOnly` では一部のキーが届かない / Some keys are not delivered with `ListenOnly` |
| `src/macos/mod.rs` | `grab` を `unstable_grab` feature なしで公開 / Expose `grab` without the `unstable_grab` feature | — |
| `src/lib.rs` | `grab` のコールバックを `Fn` → `FnMut` に変更 / `grab` callback `Fn` → `FnMut` | コールバック内で状態を持つため / Allow mutable state in the callback |
| `src/macos/keycodes.rs` | `CONTROL_RIGHT => Key::ControlRight` を追加 / Add `CONTROL_RIGHT => Key::ControlRight` | 右 Control が `Key::Unknown(62)` になっていた / Right Control was reported as `Key::Unknown(62)` |
