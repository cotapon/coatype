#![allow(clippy::upper_case_acronyms)]
use crate::macos::keyboard::Keyboard;
use crate::rdev::{Button, Event, EventType};
use cocoa::base::id;
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, EventField};
use lazy_static::lazy_static;
use std::convert::TryInto;
use std::os::raw::c_void;
use std::sync::Mutex;
use std::time::SystemTime;

use crate::macos::keycodes::key_from_code;

pub type CFMachPortRef = *const c_void;
pub type CFIndex = u64;
pub type CFAllocatorRef = id;
pub type CFRunLoopSourceRef = id;
pub type CFRunLoopRef = id;
pub type CFRunLoopMode = id;
pub type CGEventTapProxy = id;
pub type CGEventRef = CGEvent;

// https://developer.apple.com/documentation/coregraphics/cgeventtapplacement?language=objc
pub type CGEventTapPlacement = u32;
#[allow(non_upper_case_globals)]
pub const kCGHeadInsertEventTap: u32 = 0;

// https://developer.apple.com/documentation/coregraphics/cgeventtapoptions?language=objc
#[allow(non_upper_case_globals)]
#[repr(u32)]
pub enum CGEventTapOption {
    Default = 0,
    ListenOnly = 1,
}

pub static mut LAST_FLAGS: CGEventFlags = CGEventFlags::CGEventFlagNull;
lazy_static! {
    pub static ref KEYBOARD_STATE: Mutex<Keyboard> = Mutex::new(Keyboard::new().unwrap());
}

// https://developer.apple.com/documentation/coregraphics/cgeventmask?language=objc
pub type CGEventMask = u64;
#[allow(non_upper_case_globals)]
pub const kCGEventMaskForAllEvents: u64 = (1 << CGEventType::LeftMouseDown as u64)
    + (1 << CGEventType::LeftMouseUp as u64)
    + (1 << CGEventType::RightMouseDown as u64)
    + (1 << CGEventType::RightMouseUp as u64)
    + (1 << CGEventType::MouseMoved as u64)
    + (1 << CGEventType::LeftMouseDragged as u64)
    + (1 << CGEventType::RightMouseDragged as u64)
    + (1 << CGEventType::KeyDown as u64)
    + (1 << CGEventType::KeyUp as u64)
    + (1 << CGEventType::FlagsChanged as u64)
    + (1 << CGEventType::ScrollWheel as u64);

/// キーボード系イベントのみのマスク (CoAType 変更)。
/// CoAType はキー入力しか使わないため、マウス移動・スクロールをタップに流さない。
/// 全イベントを流すとマウスを動かすたびにコールバックが走り、他の常駐アプリの
/// タップと合わせて処理が遅れたとき macOS にタップを無効化されやすくなる。
#[allow(non_upper_case_globals)]
pub const kCGEventMaskForKeyboardEvents: u64 = (1 << CGEventType::KeyDown as u64)
    + (1 << CGEventType::KeyUp as u64)
    + (1 << CGEventType::FlagsChanged as u64);

#[cfg(target_os = "macos")]
#[link(name = "Cocoa", kind = "framework")]
extern "C" {
    #[allow(improper_ctypes)]
    pub fn CGEventTapCreate(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOption,
        eventsOfInterest: CGEventMask,
        callback: QCallback,
        user_info: id,
    ) -> CFMachPortRef;
    pub fn CFMachPortCreateRunLoopSource(
        allocator: CFAllocatorRef,
        tap: CFMachPortRef,
        order: CFIndex,
    ) -> CFRunLoopSourceRef;
    pub fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFRunLoopMode);
    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CFRunLoopRun();

    pub static kCFRunLoopCommonModes: CFRunLoopMode;

}
pub type QCallback = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    _type: CGEventType,
    cg_event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

pub unsafe fn convert(
    _type: CGEventType,
    cg_event: &CGEvent,
    keyboard_state: &mut Keyboard,
) -> Option<Event> {
    let option_type = match _type {
        CGEventType::LeftMouseDown => Some(EventType::ButtonPress(Button::Left)),
        CGEventType::LeftMouseUp => Some(EventType::ButtonRelease(Button::Left)),
        CGEventType::RightMouseDown => Some(EventType::ButtonPress(Button::Right)),
        CGEventType::RightMouseUp => Some(EventType::ButtonRelease(Button::Right)),
        CGEventType::MouseMoved => {
            let point = cg_event.location();
            Some(EventType::MouseMove {
                x: point.x,
                y: point.y,
            })
        }
        CGEventType::KeyDown => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            Some(EventType::KeyPress(key_from_code(code.try_into().ok()?)))
        }
        CGEventType::KeyUp => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            Some(EventType::KeyRelease(key_from_code(code.try_into().ok()?)))
        }
        CGEventType::FlagsChanged => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            let code = code.try_into().ok()?;
            let flags = cg_event.get_flags();
            let is_release = modifier_is_release(code, flags.bits(), LAST_FLAGS.bits());
            LAST_FLAGS = flags;
            if is_release {
                Some(EventType::KeyRelease(key_from_code(code)))
            } else {
                Some(EventType::KeyPress(key_from_code(code)))
            }
        }
        CGEventType::ScrollWheel => {
            let delta_y =
                cg_event.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1);
            let delta_x =
                cg_event.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2);
            Some(EventType::Wheel { delta_x, delta_y })
        }
        _ => None,
    };
    if let Some(event_type) = option_type {
        let name = match event_type {
            EventType::KeyPress(_) => {
                let code =
                    cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u32;
                let flags = cg_event.get_flags();
                keyboard_state.create_string_for_key(code, flags)
            }
            _ => None,
        };
        return Some(Event {
            event_type,
            time: SystemTime::now(),
            name,
        });
    }
    None
}

/// FlagsChanged イベントが修飾キーの「離した」を表すかを判定する。
///
/// 左右別のデバイス依存ビット (NX_DEVICE*KEYMASK) が立っていれば、それだけで
/// 押下/解放を判定する。直前状態 (LAST_FLAGS) に依存しないため、他の常駐アプリに
/// イベントを握り潰されて状態がずれても次のイベントで自己回復し、
/// 左 Option を押したまま右 Option を離した場合も正しく解放と判定できる。
/// デバイスビットを持たない合成イベント向けに、従来の汎用ビット比較へフォールバックする。
pub fn modifier_is_release(code: u16, flags: u64, last_flags: u64) -> bool {
    let (device_bit, other_side_bit) = device_bits_for_keycode(code);
    let generic_bit = flag_bit_for_keycode(code);
    if device_bit != 0 && (flags & (device_bit | other_side_bit)) != 0 {
        // デバイスビットが有効なイベント: 自分のビットが落ちていれば解放
        return (flags & device_bit) == 0;
    }
    if device_bit != 0 && (flags & generic_bit) == 0 {
        // 左右どちらのデバイスビットも汎用ビットも立っていない = 全解放
        return true;
    }
    if generic_bit != 0 {
        (last_flags & generic_bit) != 0 && (flags & generic_bit) == 0
    } else {
        flags < last_flags
    }
}

/// macOS キーコード → (自分側のデバイス依存ビット, 反対側のデバイス依存ビット)。
/// IOKit の NX_DEVICE{L,R}{CTL,SHIFT,CMD,ALT}KEYMASK に対応する。
fn device_bits_for_keycode(code: u16) -> (u64, u64) {
    const LCTL: u64 = 0x0000_0001;
    const LSHIFT: u64 = 0x0000_0002;
    const RSHIFT: u64 = 0x0000_0004;
    const LCMD: u64 = 0x0000_0008;
    const RCMD: u64 = 0x0000_0010;
    const LALT: u64 = 0x0000_0020;
    const RALT: u64 = 0x0000_0040;
    const RCTL: u64 = 0x0000_2000;
    match code {
        56 => (LSHIFT, RSHIFT),
        60 => (RSHIFT, LSHIFT),
        59 => (LCTL, RCTL),
        62 => (RCTL, LCTL),
        58 => (LALT, RALT),
        61 => (RALT, LALT),
        55 => (LCMD, RCMD),
        54 => (RCMD, LCMD),
        _ => (0, 0),
    }
}

/// macOS キーコード → 対応する CGEventFlags ビット。
/// FlagsChanged イベントで KeyRelease を正確に判定するために使用する。
fn flag_bit_for_keycode(code: u16) -> u64 {
    match code {
        56 | 60 => CGEventFlags::CGEventFlagShift.bits(),
        59 | 62 => CGEventFlags::CGEventFlagControl.bits(),
        58 | 61 => CGEventFlags::CGEventFlagAlternate.bits(),
        54 | 55 => CGEventFlags::CGEventFlagCommand.bits(),
        57 => CGEventFlags::CGEventFlagAlphaShift.bits(),
        63 => CGEventFlags::CGEventFlagSecondaryFn.bits(),
        _ => 0,
    }
}

#[cfg(test)]
mod coatype_tests {
    use super::modifier_is_release;

    const ALT: u64 = 0x0008_0000; // CGEventFlagAlternate
    const LALT: u64 = 0x20;
    const RALT: u64 = 0x40;
    const RIGHT_OPTION: u16 = 61;

    #[test]
    fn right_option_press_and_release_with_device_bits() {
        assert!(!modifier_is_release(RIGHT_OPTION, ALT | RALT, 0));
        assert!(modifier_is_release(RIGHT_OPTION, 0, ALT | RALT));
    }

    #[test]
    fn right_option_release_while_left_option_held() {
        // 左 Option を押したまま右 Option を離す: 汎用ビットは残るが右のデバイスビットが落ちる
        assert!(modifier_is_release(RIGHT_OPTION, ALT | LALT, ALT | LALT | RALT));
        assert!(!modifier_is_release(RIGHT_OPTION, ALT | LALT | RALT, ALT | LALT));
    }

    #[test]
    fn self_heals_when_previous_release_was_swallowed() {
        // 直前の解放が握り潰され last_flags に右 Option が残っていても、押下として判定する
        assert!(!modifier_is_release(RIGHT_OPTION, ALT | RALT, ALT | RALT));
    }

    #[test]
    fn synthetic_events_without_device_bits_fall_back() {
        assert!(!modifier_is_release(RIGHT_OPTION, ALT, 0));
        assert!(modifier_is_release(RIGHT_OPTION, 0, ALT));
    }
}
