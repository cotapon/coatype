//! テキスト挿入: クリップボードにテキストを入れて貼り付けキーを送り、後で元の内容に戻す。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use crate::util::lock_or_recover;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// 貼り付けキーを送ってから元のクリップボードに戻すまでの待ち時間。
///
/// 貼り付け先アプリがクリップボードを読むのは ⌘V を受け取った後の非同期処理で、
/// Electron 系アプリや長文の貼り付けでは 100ms 以上かかることがある。以前は 100ms で
/// 戻していたため、読まれる前に元の内容 (直前の文字起こし結果など) へ戻り、
/// 「前回の履歴」が貼り付けられていた。戻す処理は別スレッドで行い、挿入自体は待たせない。
const RESTORE_DELAY: Duration = Duration::from_millis(1500);

/// 元に戻す予定のクリップボード内容。
struct PendingRestore {
    gen: u64,
    /// 挿入前にユーザーがクリップボードに持っていたテキスト
    original: Option<String>,
    /// CoAType が挿入のために入れたテキスト
    injected: String,
}

static PENDING: Mutex<Option<PendingRestore>> = Mutex::new(None);
static GEN: AtomicU64 = AtomicU64::new(0);

pub fn insert(text: &str) -> anyhow::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let mut clipboard = arboard::Clipboard::new()?;
        let original = take_original(clipboard.get_text().ok());
        clipboard.set_text(text)?;
        std::thread::sleep(Duration::from_millis(50));

        #[cfg(target_os = "macos")]
        let sent = macos::send_paste();
        #[cfg(target_os = "windows")]
        let sent = windows::send_paste();

        schedule_restore(original, text.to_string());
        sent
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = text;
        anyhow::bail!("unsupported platform");
    }
}

/// 今回の挿入前の「ユーザー本来のクリップボード内容」を決める。
///
/// 直前の挿入の復元待ち中に次の挿入が来た場合、クリップボードには直前の文字起こし
/// 結果が入っている。それを元の内容として覚えると復元後も文字起こし結果が残るため、
/// 直前の挿入が覚えていた本来の内容を引き継ぐ。
fn take_original(current: Option<String>) -> Option<String> {
    let pending = lock_or_recover(&PENDING).take();
    match pending {
        Some(p) if current.as_deref() == Some(p.injected.as_str()) => p.original,
        _ => current,
    }
}

fn schedule_restore(original: Option<String>, injected: String) {
    let gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
    *lock_or_recover(&PENDING) = Some(PendingRestore {
        gen,
        original,
        injected,
    });
    std::thread::spawn(move || {
        std::thread::sleep(RESTORE_DELAY);
        // ロックを保持したまま復元し、次の挿入の take_original と競合しないようにする
        let mut slot = lock_or_recover(&PENDING);
        if slot.as_ref().map(|p| p.gen) != Some(gen) {
            return; // 新しい挿入が始まっている: そちらが元の内容を引き継ぐ
        }
        if let Some(p) = slot.take() {
            restore_if_unchanged(p);
        }
    });
}

/// クリップボードがまだ CoAType の挿入テキストのままなら元に戻す。
/// その間にユーザーが別の内容をコピーしていたら上書きしない。
fn restore_if_unchanged(p: PendingRestore) {
    let Some(original) = p.original else {
        return;
    };
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return;
    };
    if clipboard.get_text().ok().as_deref() == Some(p.injected.as_str()) {
        let _ = clipboard.set_text(original);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // PENDING はグローバルなので、このモジュールのテストは 1 つにまとめて直列に実行する
    #[test]
    fn take_original_inherits_from_pending_restore() {
        *lock_or_recover(&PENDING) = None;
        assert_eq!(take_original(Some("user".into())), Some("user".into()));

        // 直前の挿入の復元待ち中: クリップボードは直前の文字起こし結果
        *lock_or_recover(&PENDING) = Some(PendingRestore {
            gen: 1,
            original: Some("user".into()),
            injected: "前回の結果".into(),
        });
        assert_eq!(
            take_original(Some("前回の結果".into())),
            Some("user".into())
        );
        assert!(lock_or_recover(&PENDING).is_none());

        // 復元待ち中にユーザーが別の内容をコピーしていた場合はそちらを元の内容とする
        *lock_or_recover(&PENDING) = Some(PendingRestore {
            gen: 2,
            original: Some("user".into()),
            injected: "前回の結果".into(),
        });
        assert_eq!(
            take_original(Some("new copy".into())),
            Some("new copy".into())
        );
    }
}
