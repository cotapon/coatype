//! テキスト挿入: クリップボードにテキストを入れて貼り付けキーを送り、後で元の内容に戻す。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_ax;
#[cfg(target_os = "windows")]
mod windows;

use crate::util::lock_or_recover;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
static DIRECT_INSERT: AtomicBool = AtomicBool::new(true);
/// 貼り付けキーを送っている間 (+ 余裕) の期限。UNIX エポックからのミリ秒。0 = 送っていない。
static INJECTING_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

/// 送ったキーがショートカット監視に届き終わるまでの余裕。
const INJECTING_GRACE: Duration = Duration::from_millis(200);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// CoAType 自身が貼り付けキーを送っている最中か。ショートカット監視は、この間の
/// キー押下を自分の合成イベントとみなして無視する (⌘⇧ を押したままの ⌘V が
/// ⌘⇧V に一致して「直前の結果を貼り付け」が連鎖発火するのを防ぐ)。
pub fn is_injecting() -> bool {
    now_ms() < INJECTING_UNTIL_MS.load(Ordering::Relaxed)
}

/// 設定「クリップボードを使わずに入力する」を反映する。
pub fn set_direct_insert(enabled: bool) {
    DIRECT_INSERT.store(enabled, Ordering::Relaxed);
}

pub fn insert(text: &str) -> anyhow::Result<()> {
    // クリップボードは他のアプリ (クリップボード管理ツール・別の音声入力アプリ等) も
    // 書き換えるため、貼り付けの瞬間に無関係な内容に差し替わる恐れがある。
    // 対応アプリではクリップボードを使わずに直接入力する。
    #[cfg(target_os = "macos")]
    if DIRECT_INSERT.load(Ordering::Relaxed) && macos_ax::insert(text) {
        return Ok(());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let mut clipboard = arboard::Clipboard::new()?;
        let original = take_original(clipboard.get_text().ok());
        set_clipboard(&mut clipboard, text)?;
        std::thread::sleep(Duration::from_millis(50));
        // 待っている間に他のアプリがクリップボードを書き換えていたら入れ直す
        for _ in 0..3 {
            if clipboard.get_text().ok().as_deref() == Some(text) {
                break;
            }
            tracing::warn!("inject: clipboard was changed by another app, setting again");
            set_clipboard(&mut clipboard, text)?;
            std::thread::sleep(Duration::from_millis(30));
        }

        // 送信中は u64::MAX にしておき、送り終えてから余裕を持たせた期限に更新する
        INJECTING_UNTIL_MS.store(u64::MAX, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        let sent = macos::send_paste();
        #[cfg(target_os = "windows")]
        let sent = windows::send_paste();
        INJECTING_UNTIL_MS.store(
            now_ms() + INJECTING_GRACE.as_millis() as u64,
            Ordering::Relaxed,
        );

        schedule_restore(original, text.to_string());
        sent
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = text;
        anyhow::bail!("unsupported platform");
    }
}

/// 挿入用テキストをクリップボードに入れる。macOS ではクリップボード管理ツールの
/// 履歴に残らないよう「一時的な内容」として書き込む。
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn set_clipboard(clipboard: &mut arboard::Clipboard, text: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use arboard::SetExtApple;
        clipboard.set().exclude_from_history().text(text)?;
    }
    #[cfg(target_os = "windows")]
    clipboard.set_text(text)?;
    Ok(())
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
