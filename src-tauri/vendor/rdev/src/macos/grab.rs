#![allow(improper_ctypes_definitions)]
use crate::macos::common::*;
use crate::rdev::{Event, GrabError};
use cocoa::base::nil;
use cocoa::foundation::NSAutoreleasePool;
use core_graphics::event::{CGEventTapLocation, CGEventType, EventField};
use std::os::raw::c_void;

static mut GLOBAL_CALLBACK: Option<Box<dyn FnMut(Event) -> Option<Event>>> = None;
/// 作成したイベントタップ。macOS に無効化されたときコールバックから再有効化するために保持する。
static mut GLOBAL_TAP: CFMachPortRef = std::ptr::null();

#[link(name = "Cocoa", kind = "framework")]
extern "C" {}

unsafe extern "C" fn raw_callback(
    _proxy: CGEventTapProxy,
    _type: CGEventType,
    cg_event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    // CoAType 変更: コールバックが遅い (他の常駐アプリのタップと重なった場合など) と
    // macOS はタップを無効化し、以後キーイベントが一切届かなくなる。
    // 無効化通知を受けたらその場で再有効化して、アプリ再起動なしで復帰させる。
    if matches!(
        _type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        if !GLOBAL_TAP.is_null() {
            CGEventTapEnable(GLOBAL_TAP, true);
        }
        return cg_event;
    }

    // CoAType 変更: キーリピートの KeyDown はコールバックに渡さない (イベント自体は素通し)。
    // これにより「既に押下中のキーの KeyPress」は解放イベントの取りこぼしを意味するようになり、
    // 上位で押しっぱなし状態からの回復判定に使える。
    if matches!(_type, CGEventType::KeyDown)
        && cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0
    {
        return cg_event;
    }

    let opt = KEYBOARD_STATE.lock();
    if let Ok(mut keyboard) = opt {
        if let Some(event) = convert(_type, &cg_event, &mut keyboard) {
            if let Some(callback) = &mut GLOBAL_CALLBACK {
                if callback(event).is_none() {
                    cg_event.set_type(CGEventType::Null);
                }
            }
        }
    }
    cg_event
}

pub fn grab<T>(callback: T) -> Result<(), GrabError>
where
    T: FnMut(Event) -> Option<Event> + 'static,
{
    unsafe {
        GLOBAL_CALLBACK = Some(Box::new(callback));
        let _pool = NSAutoreleasePool::new(nil);
        let tap = CGEventTapCreate(
            CGEventTapLocation::Session, // Session で keyboard events を受け取る
            kCGHeadInsertEventTap,
            CGEventTapOption::Default,
            // CoAType 変更: マウス系を除外しキーボード系のみ購読する (負荷とタップ無効化の抑制)
            kCGEventMaskForKeyboardEvents,
            raw_callback,
            nil,
        );
        if tap.is_null() {
            return Err(GrabError::EventTapError);
        }
        GLOBAL_TAP = tap;
        let _loop = CFMachPortCreateRunLoopSource(nil, tap, 0);
        if _loop.is_null() {
            return Err(GrabError::LoopSourceError);
        }

        let current_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(current_loop, _loop, kCFRunLoopCommonModes);

        CGEventTapEnable(tap, true);
        CFRunLoopRun();
    }
    Ok(())
}
