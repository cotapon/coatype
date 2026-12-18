use anyhow::{anyhow, Result};
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGKeyCode, EventField};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use std::time::Duration;

/// kVK_Command / kVK_ANSI_V (Carbon HIToolbox/Events.h)
const KEY_COMMAND: CGKeyCode = 0x37;
const KEY_V: CGKeyCode = 0x09;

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
pub fn send_paste() -> Result<()> {
    let source = CGEventSource::new(CGEventSourceStateID::Private)
        .map_err(|_| anyhow!("CGEventSource の作成に失敗しました"))?;
    let post = |keycode: CGKeyCode, down: bool, flags: CGEventFlags| -> Result<()> {
        let ev = CGEvent::new_keyboard_event(source.clone(), keycode, down)
            .map_err(|_| anyhow!("キーイベントの作成に失敗しました"))?;
        ev.set_flags(flags);
        // CoAType 自身の合成イベントだと分かるよう印を付ける (vendor rdev の grab が無視する)
        ev.set_integer_value_field(
            EventField::EVENT_SOURCE_USER_DATA,
            rdev::COATYPE_SYNTHETIC_EVENT_MARKER,
        );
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
