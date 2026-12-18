use anyhow::{anyhow, Result};
use arboard::Clipboard;
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGKeyCode};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use std::time::Duration;

/// kVK_Command / kVK_ANSI_V (Carbon HIToolbox/Events.h)
const KEY_COMMAND: CGKeyCode = 0x37;
const KEY_V: CGKeyCode = 0x09;

pub fn insert_text(text: &str) -> Result<()> {
    let mut clipboard = Clipboard::new()?;
    let prev = clipboard.get_text().ok();
    clipboard.set_text(text)?;

    std::thread::sleep(Duration::from_millis(50));

    send_cmd_v()?;

    // ペーストがクリップボードを読み終わるのを待ってから元の内容に戻す (Windows 版と同じ挙動)
    std::thread::sleep(Duration::from_millis(100));
    if let Some(p) = prev {
        let _ = clipboard.set_text(p);
    }
    Ok(())
}

/// ⌘V を送る。
///
/// 以前は enigo で「⌘押下 → V → ⌘解放」を送っていたが、enigo は V のイベントに
/// ⌘ フラグを明示せず、イベントソースの共有状態 (CombinedSessionState) に頼っていた。
/// ⌘押下がまだ状態に反映されないうちに V が作られると、ただの「v」として入力され、
/// 日本語入力中は「V」「ｖ」が挿入されていた。
///
/// ここでは物理キー状態と切り離したプライベートなイベントソースを使い、全イベントに
/// フラグを明示する。キーコードもキーボード配列や IME に依存しない kVK_ANSI_V を使う。
/// 録音キー (右 Option 等) がまだ押されていても ⌥⌘V にならない。
fn send_cmd_v() -> Result<()> {
    let source = CGEventSource::new(CGEventSourceStateID::Private)
        .map_err(|_| anyhow!("CGEventSource の作成に失敗しました"))?;
    let post = |keycode: CGKeyCode, down: bool, flags: CGEventFlags| -> Result<()> {
        let ev = CGEvent::new_keyboard_event(source.clone(), keycode, down)
            .map_err(|_| anyhow!("キーイベントの作成に失敗しました"))?;
        ev.set_flags(flags);
        ev.post(CGEventTapLocation::HID);
        std::thread::sleep(Duration::from_millis(8));
        Ok(())
    };
    let cmd = CGEventFlags::CGEventFlagCommand;
    post(KEY_COMMAND, true, cmd)?;
    post(KEY_V, true, cmd)?;
    post(KEY_V, false, cmd)?;
    post(KEY_COMMAND, false, CGEventFlags::CGEventFlagNull)?;
    Ok(())
}
