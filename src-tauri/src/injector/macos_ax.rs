//! アクセシビリティ API による直接入力 (クリップボードを使わない)。
//!
//! フォーカス中のテキスト要素の `AXSelectedText` を置き換えることで、カーソル位置に
//! 文字を挿入する (選択範囲があれば置き換える)。Cocoa ネイティブのテキスト欄
//! (メモ・メール・テキストエディット・Xcode 等) で使える。
//! Electron アプリやターミナルなど非対応の要素では何もせず `false` を返し、
//! 呼び出し側がクリップボード経由の貼り付けにフォールバックする。
//!
//! 二重入力を避けるため「入力できたことを確認できた場合だけ成功」とし、
//! 挿入前の文字数が読めない要素では挿入自体を試みない。

use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use std::os::raw::c_void;
use std::time::{Duration, Instant};

type AXUIElementRef = *const c_void;
type AXError = i32;
const AX_SUCCESS: AXError = 0;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: *const c_void,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: *const c_void,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: *const c_void,
        settable: *mut u8,
    ) -> AXError;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout: f32) -> AXError;
    fn AXUIElementGetTypeID() -> usize;
}

/// 直接入力を試す対象ロール。これ以外 (Web の汎用要素・ターミナル等) は貼り付けに任せる。
const TEXT_ROLES: &[&str] = &["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];

/// 挿入後、文字数の変化を待つ最大時間 (アプリ側の AX 反映が非同期な場合に備える)。
const VERIFY_TIMEOUT: Duration = Duration::from_millis(300);

/// 所有権を持つ AXUIElementRef。drop で CFRelease する。
struct Element(AXUIElementRef);

impl Drop for Element {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

impl Element {
    fn copy_attr(&self, name: &str) -> Option<CFType> {
        let attr = CFString::new(name);
        let mut value: CFTypeRef = std::ptr::null();
        let err = unsafe {
            AXUIElementCopyAttributeValue(self.0, attr.as_concrete_TypeRef() as _, &mut value)
        };
        if err != AX_SUCCESS || value.is_null() {
            return None;
        }
        Some(unsafe { CFType::wrap_under_create_rule(value) })
    }

    fn string_attr(&self, name: &str) -> Option<String> {
        self.copy_attr(name)?
            .downcast::<CFString>()
            .map(|s| s.to_string())
    }

    fn is_settable(&self, name: &str) -> bool {
        let attr = CFString::new(name);
        let mut settable: u8 = 0;
        let err = unsafe {
            AXUIElementIsAttributeSettable(self.0, attr.as_concrete_TypeRef() as _, &mut settable)
        };
        err == AX_SUCCESS && settable != 0
    }

    fn set_string_attr(&self, name: &str, value: &str) -> bool {
        let attr = CFString::new(name);
        let v = CFString::new(value);
        let err = unsafe {
            AXUIElementSetAttributeValue(
                self.0,
                attr.as_concrete_TypeRef() as _,
                v.as_concrete_TypeRef() as CFTypeRef,
            )
        };
        err == AX_SUCCESS
    }

    /// テキストの文字数 (UTF-16 単位)。`AXNumberOfCharacters` が無ければ `AXValue` の長さ。
    fn char_count(&self) -> Option<i64> {
        if let Some(n) = self
            .copy_attr("AXNumberOfCharacters")
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
        {
            return Some(n);
        }
        self.string_attr("AXValue").map(|s| utf16_len(&s))
    }
}

fn utf16_len(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

fn focused_element() -> Option<Element> {
    let system = Element(unsafe { AXUIElementCreateSystemWide() });
    if system.0.is_null() {
        return None;
    }
    // 応答しないアプリで長時間ブロックしないようにする
    unsafe { AXUIElementSetMessagingTimeout(system.0, 0.5) };
    let focused = system.copy_attr("AXFocusedUIElement")?;
    if focused.type_of() as usize != unsafe { AXUIElementGetTypeID() } {
        return None;
    }
    let ptr = focused.as_CFTypeRef();
    // CFType の所有権を Element に移す (CFType の drop で解放されないよう forget する)
    std::mem::forget(focused);
    let el = Element(ptr);
    unsafe { AXUIElementSetMessagingTimeout(el.0, 0.5) };
    Some(el)
}

/// フォーカス中のテキスト欄に直接入力する。入力できたと確認できた場合のみ `true`。
pub fn insert(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let Some(el) = focused_element() else {
        tracing::info!("inject: no focused accessibility element, fallback to paste");
        return false;
    };
    let role = el.string_attr("AXRole").unwrap_or_default();
    if !TEXT_ROLES.contains(&role.as_str()) {
        tracing::info!("inject: role {role:?} is not a text field, fallback to paste");
        return false;
    }
    if !el.is_settable("AXSelectedText") {
        tracing::info!("inject: AXSelectedText not settable ({role}), fallback to paste");
        return false;
    }
    // 挿入結果を確認できない要素では試さない (確認できないまま貼り付けると二重入力になる)
    let Some(before) = el.char_count() else {
        tracing::info!("inject: character count unavailable ({role}), fallback to paste");
        return false;
    };
    let selected = el
        .string_attr("AXSelectedText")
        .map(|s| utf16_len(&s))
        .unwrap_or(0);
    let expected = before - selected + utf16_len(text);

    if !el.set_string_attr("AXSelectedText", text) {
        tracing::info!("inject: setting AXSelectedText failed ({role}), fallback to paste");
        return false;
    }

    // 反映を待って確認する
    let start = Instant::now();
    loop {
        match el.char_count() {
            Some(after) if after == expected => {
                tracing::info!("inject: inserted via accessibility ({role})");
                return true;
            }
            // 文字数が変わっていれば (自動整形などで期待値と違っても) 入力はされている。
            // ここで貼り付けにフォールバックすると二重入力になるため成功扱いにする。
            Some(after) if after != before => {
                tracing::info!(
                    "inject: inserted via accessibility ({role}), count {before}->{after} (expected {expected})"
                );
                return true;
            }
            _ => {}
        }
        if start.elapsed() >= VERIFY_TIMEOUT {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    if expected == before {
        // 選択範囲と同じ長さの置換: 文字数では判定できないが、設定は成功している
        tracing::info!("inject: inserted via accessibility ({role}), same-length replace");
        return true;
    }
    tracing::info!("inject: accessibility insert had no effect ({role}), fallback to paste");
    false
}
