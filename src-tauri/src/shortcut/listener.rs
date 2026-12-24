use crate::commands::ActiveShortcut;
use crate::config::settings::ActionKind;
use crate::util::lock_or_recover;
use rdev::{grab, Event, EventType, Key};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::UnboundedSender as Sender;

#[derive(Debug, Clone)]
pub enum RecordMode {
    PushToTalk,
    HandsFree,
}

#[derive(Debug, Clone)]
pub enum ShortcutEvent {
    StartRecording {
        binding_id: String,
        mode: RecordMode,
    },
    StopRecording {
        binding_id: String,
    },
    Cancel,
    /// 直近の文字起こし結果をもう一度入力する
    PasteLast,
}

#[derive(Debug, Clone)]
pub enum ShortcutKey {
    Single(Key),
    Combo { modifiers: Vec<Key>, key: Key },
}

impl ShortcutKey {
    fn matches_press(&self, pressed: Key, held: &HashSet<Key>) -> bool {
        match self {
            ShortcutKey::Single(k) => *k == pressed,
            ShortcutKey::Combo { modifiers, key } => {
                // 押されたキーがこのコンボの構成キーであり、かつコンボの全キーが
                // 押下中(held)なら、押した順序に関係なく発火する。
                // held には呼び出し側で pressed が挿入済みのため、どちらのキーを
                // 最後に押しても全キーが揃った瞬間に一致する。
                // is_part を必須にすることで、コンボ成立中に無関係なキーを押しても
                // 再発火しない(HandsFree / Cancel の誤発火防止)。
                // コンボ内の Shift / ⌘ / Ctrl は左右どちらでも一致させる (⌘⇧V を右 Shift で
                // 押しても効くように)。Option は単独キーとして左右を区別して使うため区別したまま。
                let is_part =
                    *key == pressed || modifiers.iter().any(|m| same_modifier(*m, pressed));
                is_part
                    && held.contains(key)
                    && modifiers
                        .iter()
                        .all(|m| held.iter().any(|h| same_modifier(*m, *h)))
            }
        }
    }

    fn is_part_of(&self, k: Key) -> bool {
        match self {
            ShortcutKey::Single(sk) => *sk == k,
            ShortcutKey::Combo { modifiers, key } => {
                *key == k || modifiers.iter().any(|m| same_modifier(*m, k))
            }
        }
    }
}

/// コンボの修飾キーとして同一視するか (Shift / Meta / Control は左右を区別しない)。
fn same_modifier(a: Key, b: Key) -> bool {
    use Key::*;
    a == b
        || matches!(
            (a, b),
            (ShiftLeft, ShiftRight)
                | (ShiftRight, ShiftLeft)
                | (MetaLeft, MetaRight)
                | (MetaRight, MetaLeft)
                | (ControlLeft, ControlRight)
                | (ControlRight, ControlLeft)
        )
}

pub struct RegisteredBinding {
    pub id: String,
    pub action: ActionKind,
    pub shortcut: ShortcutKey,
    pub enabled: bool,
}

/// キーイベントからショートカットイベントを導出する状態機械。
///
/// rdev の grab コールバックから切り出した純粋ロジック (テスト可能にするため)。
pub struct KeyTracker {
    held_keys: HashSet<Key>,
    /// id → is_held: PTT バインドごとに押し下げ状態を追跡
    binding_held: HashMap<String, bool>,
    /// 押下中キーの KeyPress を「解放の取りこぼし」とみなして回復するか。
    /// macOS は vendor rdev でキーリピートを除外しているので、押下中キーの KeyPress は
    /// 他の常駐アプリ (Aqua Voice 等) に KeyRelease を握り潰されたことを意味する。
    /// Windows はキーリピートがそのまま届くため無効にする。
    recover_missed_release: bool,
    /// 他のアプリに渡さず握り潰したキー。押下を握り潰したキーは解放も握り潰す。
    swallowed_keys: HashSet<Key>,
    /// 直前に処理したイベントを握り潰すべきか ([`Self::should_swallow`])。
    swallow_last: bool,
}

impl KeyTracker {
    pub fn new(recover_missed_release: bool) -> Self {
        Self {
            held_keys: HashSet::new(),
            binding_held: HashMap::new(),
            recover_missed_release,
            swallowed_keys: HashSet::new(),
            swallow_last: false,
        }
    }

    /// 直前の `on_event` のイベントを他のアプリに渡さず握り潰すべきか。
    ///
    /// CoAType は基本的にキーを奪わないが、「直前の結果を貼り付け」は貼り付け先
    /// アプリで同じキーに割り当てられた操作と二重に動かないよう、一致したキーを握り潰す。
    pub fn should_swallow(&self) -> bool {
        self.swallow_last
    }

    pub fn on_event(
        &mut self,
        event_type: &EventType,
        bindings: &[RegisteredBinding],
    ) -> Vec<ShortcutEvent> {
        let mut out = Vec::new();
        self.swallow_last = false;
        match *event_type {
            EventType::KeyPress(k) => {
                let mut already_held = self.held_keys.contains(&k);
                if already_held && self.recover_missed_release {
                    // ショートカットに関係ないキー (文字キー等) の取りこぼしは日常的に起きるうえ
                    // 動作に影響しないので、ログを汚さないよう debug に留める
                    if bindings
                        .iter()
                        .any(|b| b.enabled && b.shortcut.is_part_of(k))
                    {
                        tracing::warn!(
                            "shortcut: missed release detected for {:?}, treating as re-press",
                            k
                        );
                    } else {
                        tracing::debug!("shortcut: missed release detected for {:?}", k);
                    }
                    self.release(k, bindings, &mut out);
                    already_held = false;
                }
                self.held_keys.insert(k);

                // 同じ押下で録音開始とハンズフリーの両方に一致した場合 (同じキーを両方に
                // 割り当てた場合) はハンズフリーを優先する。両方送ると「開始→即停止」に
                // なり録音が 0 秒で終わってしまう。
                let hands_free_matched = bindings.iter().any(|b| {
                    b.enabled
                        && b.action == ActionKind::HandsFree
                        && b.shortcut.matches_press(k, &self.held_keys)
                });

                for binding in bindings.iter().filter(|b| b.enabled) {
                    if !binding.shortcut.matches_press(k, &self.held_keys) {
                        continue;
                    }
                    match binding.action {
                        ActionKind::StartRecord if hands_free_matched => {}
                        ActionKind::StartRecord => {
                            let held = self.binding_held.entry(binding.id.clone()).or_insert(false);
                            if !already_held && !*held {
                                *held = true;
                                out.push(ShortcutEvent::StartRecording {
                                    binding_id: binding.id.clone(),
                                    mode: RecordMode::PushToTalk,
                                });
                            }
                        }
                        ActionKind::HandsFree => {
                            if !already_held {
                                tracing::info!("shortcut: hands_free key detected ({:?})", k);
                                out.push(ShortcutEvent::StartRecording {
                                    binding_id: binding.id.clone(),
                                    mode: RecordMode::HandsFree,
                                });
                            }
                        }
                        ActionKind::Cancel => {
                            if !already_held {
                                out.push(ShortcutEvent::Cancel);
                            }
                        }
                        ActionKind::PasteLast => {
                            // キーリピート (Windows) も含めて握り潰し、発火は最初の押下だけ
                            self.swallow_last = true;
                            self.swallowed_keys.insert(k);
                            if !already_held {
                                out.push(ShortcutEvent::PasteLast);
                            }
                        }
                        ActionKind::Unknown => {}
                    }
                }
            }
            EventType::KeyRelease(k) => self.release(k, bindings, &mut out),
            _ => {}
        }
        out
    }

    fn release(&mut self, k: Key, bindings: &[RegisteredBinding], out: &mut Vec<ShortcutEvent>) {
        self.held_keys.remove(&k);
        if self.swallowed_keys.remove(&k) {
            self.swallow_last = true;
        }
        for binding in bindings.iter().filter(|b| b.enabled) {
            if binding.action == ActionKind::StartRecord {
                let held = self.binding_held.entry(binding.id.clone()).or_insert(false);
                if *held && binding.shortcut.is_part_of(k) {
                    *held = false;
                    out.push(ShortcutEvent::StopRecording {
                        binding_id: binding.id.clone(),
                    });
                }
            }
        }
    }
}

pub fn start(
    bindings: Arc<Mutex<Vec<RegisteredBinding>>>,
    paused: Arc<AtomicBool>,
    tx: Sender<ShortcutEvent>,
    active: Arc<Mutex<ActiveShortcut>>,
    handle: AppHandle,
) {
    std::thread::spawn(move || {
        // アクセシビリティ権限が無いとタップ作成に失敗する。権限を許可した後に
        // アプリを再起動しなくても使えるよう、失敗後は権限付与を待って作成を再試行する。
        let mut failed_before = false;
        // 権限があるのに失敗し続ける場合 (権限以外の原因) に備えた再試行間隔の倍率
        let mut backoff: u32 = 1;
        loop {
            if failed_before && !crate::permissions::is_accessibility_trusted() {
                std::thread::sleep(TAP_RETRY_INTERVAL);
                continue;
            }

            set_active(&active, "ok", None);
            if failed_before {
                tracing::info!("shortcut: retrying event tap after permission change");
                let _ = handle.emit("shortcut-status", "ok");
            }

            let mut tracker = KeyTracker::new(cfg!(target_os = "macos"));
            let bindings = bindings.clone();
            let paused = paused.clone();
            let tx = tx.clone();

            // grab は成功するとランループに入って戻らない。戻ってきた = タップ作成失敗
            let result = grab(move |event: Event| {
                // キャプチャモーダルが開いているときはイベントを処理しない
                if paused.load(Ordering::Relaxed) {
                    return Some(event);
                }

                // CoAType 自身が送った貼り付けキー (⌘V / Ctrl+V) の押下には反応しない。
                // ユーザーが修飾キーを押したままだと「直前の結果を貼り付け」のキー
                // (⌃⌘V 等) に一致して連鎖発火するため。
                if matches!(event.event_type, EventType::KeyPress(_))
                    && crate::injector::is_injecting()
                {
                    return Some(event);
                }

                let (events, swallow) = {
                    let bindings_guard = lock_or_recover(&bindings);
                    let events = tracker.on_event(&event.event_type, &bindings_guard);
                    (events, tracker.should_swallow())
                };
                for ev in events {
                    let _ = tx.send(ev);
                }
                // CoAType は基本的にキーを奪わず他のアプリにもそのまま流す
                // (例外は「直前の結果を貼り付け」のキーのみ)
                if swallow {
                    None
                } else {
                    Some(event)
                }
            });

            if let Err(e) = result {
                let msg = format!("イベントタップ作成失敗: {e:?}");
                set_active(&active, "tap_failed", Some(msg.clone()));
                if !failed_before {
                    tracing::error!(
                        "{msg} (アクセシビリティ権限を確認してください。許可されると自動で再試行します)"
                    );
                    let _ = handle.emit("shortcut-error", msg);
                } else {
                    let _ = handle.emit("shortcut-status", "tap_failed");
                }
                if failed_before && crate::permissions::is_accessibility_trusted() {
                    backoff = (backoff * 2).min(15);
                }
                failed_before = true;
            }
            std::thread::sleep(TAP_RETRY_INTERVAL * backoff);
        }
    });
}

/// イベントタップ作成に失敗したときの再試行間隔。
const TAP_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

fn set_active(active: &Arc<Mutex<ActiveShortcut>>, status: &str, error: Option<String>) {
    if let Ok(mut a) = active.lock() {
        a.status = status.into();
        a.error = error;
    }
}

pub fn parse_shortcut(s: &str) -> Option<ShortcutKey> {
    let s = s.to_lowercase();
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    if parts.len() == 1 {
        return parse_single_key(parts[0]).map(ShortcutKey::Single);
    }
    let key = parse_single_key(parts.last()?)?;
    let modifiers: Vec<Key> = parts[..parts.len() - 1]
        .iter()
        .filter_map(|p| parse_single_key(p))
        .collect();
    // モディファイアのパースに失敗したものがあれば None を返す
    if modifiers.len() != parts.len() - 1 {
        return None;
    }
    Some(ShortcutKey::Combo { modifiers, key })
}

pub fn parse_single_key(s: &str) -> Option<Key> {
    match s {
        "fn" | "function" => Some(Key::Function),
        "rightoption" | "ralt" => Some(Key::AltGr),
        "leftoption" | "lalt" | "alt" => Some(Key::Alt),
        "rightcontrol" | "rctrl" => Some(Key::ControlRight),
        "leftcontrol" | "lctrl" | "ctrl" => Some(Key::ControlLeft),
        "leftshift" | "lshift" | "shift" => Some(Key::ShiftLeft),
        "rightshift" | "rshift" => Some(Key::ShiftRight),
        "space" => Some(Key::Space),
        "leftmeta" | "lmeta" | "lcmd" | "leftcmd" | "metacmd" => Some(Key::MetaLeft),
        "rightmeta" | "rmeta" | "rcmd" | "rightcmd" => Some(Key::MetaRight),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "escape" | "esc" => Some(Key::Escape),
        "enter" | "return" => Some(Key::Return),
        "tab" => Some(Key::Tab),
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        "a" => Some(Key::KeyA),
        "b" => Some(Key::KeyB),
        "c" => Some(Key::KeyC),
        "d" => Some(Key::KeyD),
        "e" => Some(Key::KeyE),
        "f" => Some(Key::KeyF),
        "g" => Some(Key::KeyG),
        "h" => Some(Key::KeyH),
        "i" => Some(Key::KeyI),
        "j" => Some(Key::KeyJ),
        "k" => Some(Key::KeyK),
        "l" => Some(Key::KeyL),
        "m" => Some(Key::KeyM),
        "n" => Some(Key::KeyN),
        "o" => Some(Key::KeyO),
        "p" => Some(Key::KeyP),
        "q" => Some(Key::KeyQ),
        "r" => Some(Key::KeyR),
        "s" => Some(Key::KeyS),
        "t" => Some(Key::KeyT),
        "u" => Some(Key::KeyU),
        "v" => Some(Key::KeyV),
        "w" => Some(Key::KeyW),
        "x" => Some(Key::KeyX),
        "y" => Some(Key::KeyY),
        "z" => Some(Key::KeyZ),
        "0" => Some(Key::Num0),
        "1" => Some(Key::Num1),
        "2" => Some(Key::Num2),
        "3" => Some(Key::Num3),
        "4" => Some(Key::Num4),
        "5" => Some(Key::Num5),
        "6" => Some(Key::Num6),
        "7" => Some(Key::Num7),
        "8" => Some(Key::Num8),
        "9" => Some(Key::Num9),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_keys() {
        assert!(matches!(parse_single_key("rightoption"), Some(Key::AltGr)));
        assert!(matches!(parse_single_key("leftoption"), Some(Key::Alt)));
        assert!(matches!(
            parse_single_key("leftcontrol"),
            Some(Key::ControlLeft)
        ));
        assert!(matches!(parse_single_key("leftmeta"), Some(Key::MetaLeft)));
        assert!(matches!(parse_single_key("escape"), Some(Key::Escape)));
        assert!(matches!(parse_single_key("f5"), Some(Key::F5)));
        assert!(matches!(parse_single_key("a"), Some(Key::KeyA)));
        assert!(matches!(parse_single_key("z"), Some(Key::KeyZ)));
        assert!(matches!(parse_single_key("0"), Some(Key::Num0)));
        assert!(matches!(parse_single_key("9"), Some(Key::Num9)));
        assert!(parse_single_key("unknown_key").is_none());
    }

    #[test]
    fn parse_shortcut_single() {
        assert!(matches!(
            parse_shortcut("rightoption"),
            Some(ShortcutKey::Single(Key::AltGr))
        ));
        assert!(matches!(
            parse_shortcut("f5"),
            Some(ShortcutKey::Single(Key::F5))
        ));
        assert!(parse_shortcut("bad_key").is_none());
    }

    #[test]
    fn parse_shortcut_combo_single_modifier() {
        let sk = parse_shortcut("leftcontrol+r").unwrap();
        assert!(matches!(sk, ShortcutKey::Combo { key: Key::KeyR, .. }));
        if let ShortcutKey::Combo { modifiers, .. } = sk {
            assert_eq!(modifiers.len(), 1);
            assert!(matches!(modifiers[0], Key::ControlLeft));
        }
    }

    #[test]
    fn parse_shortcut_combo_multi_modifier() {
        let sk = parse_shortcut("leftmeta+leftcontrol+v").unwrap();
        if let ShortcutKey::Combo { modifiers, key } = sk {
            assert_eq!(key, Key::KeyV);
            assert_eq!(modifiers.len(), 2);
            assert!(modifiers.contains(&Key::MetaLeft));
            assert!(modifiers.contains(&Key::ControlLeft));
        } else {
            panic!("expected Combo");
        }
    }

    #[test]
    fn parse_shortcut_combo_bad_modifier() {
        assert!(parse_shortcut("badmod+r").is_none());
        assert!(parse_shortcut("leftcontrol+badkey").is_none());
    }

    #[test]
    fn parse_shortcut_case_insensitive() {
        assert!(parse_shortcut("RightOption").is_some());
        assert!(parse_shortcut("LeftMeta+LeftControl+V").is_some());
    }

    #[test]
    fn matches_press_order_independent_modifier_then_key() {
        // Right Option → Right Shift の順(主キーを最後に押す、従来から動くケース)
        let sk = parse_shortcut("rightoption+rightshift").unwrap();
        let mut held: HashSet<Key> = HashSet::new();
        held.insert(Key::AltGr);
        assert!(
            !sk.matches_press(Key::AltGr, &held),
            "1つ目のキーだけでは発火しない"
        );

        held.insert(Key::ShiftRight);
        assert!(
            sk.matches_press(Key::ShiftRight, &held),
            "両方揃ったら発火する"
        );
    }

    #[test]
    fn matches_press_order_independent_key_then_modifier() {
        // Right Shift → Right Option の順(従来は発火しなかった逆順ケース)
        let sk = parse_shortcut("rightoption+rightshift").unwrap();
        let mut held: HashSet<Key> = HashSet::new();
        held.insert(Key::ShiftRight);
        assert!(
            !sk.matches_press(Key::ShiftRight, &held),
            "1つ目のキーだけでは発火しない"
        );

        held.insert(Key::AltGr);
        assert!(
            sk.matches_press(Key::AltGr, &held),
            "逆順で完成しても発火する"
        );
    }

    #[test]
    fn matches_press_unrelated_key_does_not_trigger() {
        let sk = parse_shortcut("rightoption+rightshift").unwrap();
        let mut held: HashSet<Key> = HashSet::new();
        held.insert(Key::AltGr);
        held.insert(Key::ShiftRight);
        // コンボが揃った状態で、コンボと無関係なキーを押しても発火しない
        assert!(!sk.matches_press(Key::KeyA, &held));
    }

    #[test]
    fn matches_press_multi_modifier_any_completion_order() {
        let sk = parse_shortcut("leftmeta+leftcontrol+v").unwrap();

        // 3キーの完成順を入れ替えても、揃った瞬間に発火する
        let mut held: HashSet<Key> = HashSet::new();
        held.insert(Key::KeyV);
        assert!(!sk.matches_press(Key::KeyV, &held));

        held.insert(Key::ControlLeft);
        assert!(!sk.matches_press(Key::ControlLeft, &held));

        held.insert(Key::MetaLeft);
        assert!(sk.matches_press(Key::MetaLeft, &held));
    }
    fn binding(id: &str, action: ActionKind, combo: &str) -> RegisteredBinding {
        RegisteredBinding {
            id: id.to_string(),
            action,
            shortcut: parse_shortcut(combo).unwrap(),
            enabled: true,
        }
    }

    fn is_start(ev: &ShortcutEvent, id: &str) -> bool {
        matches!(ev, ShortcutEvent::StartRecording { binding_id, mode: RecordMode::PushToTalk } if binding_id == id)
    }

    fn is_stop(ev: &ShortcutEvent, id: &str) -> bool {
        matches!(ev, ShortcutEvent::StopRecording { binding_id } if binding_id == id)
    }

    #[test]
    fn tracker_press_release_emits_start_and_stop() {
        let b = vec![binding("a", ActionKind::StartRecord, "rightoption")];
        let mut t = KeyTracker::new(true);
        let ev = t.on_event(&EventType::KeyPress(Key::AltGr), &b);
        assert_eq!(ev.len(), 1);
        assert!(is_start(&ev[0], "a"));
        let ev = t.on_event(&EventType::KeyRelease(Key::AltGr), &b);
        assert_eq!(ev.len(), 1);
        assert!(is_stop(&ev[0], "a"));
    }

    #[test]
    fn tracker_recovers_from_missed_release() {
        // 他アプリに KeyRelease を握り潰されたケース: Press → (Release 欠落) → Press
        let b = vec![binding("a", ActionKind::StartRecord, "rightoption")];
        let mut t = KeyTracker::new(true);
        t.on_event(&EventType::KeyPress(Key::AltGr), &b);
        let ev = t.on_event(&EventType::KeyPress(Key::AltGr), &b);
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert!(is_stop(&ev[0], "a"));
        assert!(is_start(&ev[1], "a"));
        // 以後の通常の Release も正しく処理される
        let ev = t.on_event(&EventType::KeyRelease(Key::AltGr), &b);
        assert_eq!(ev.len(), 1);
        assert!(is_stop(&ev[0], "a"));
    }

    #[test]
    fn tracker_without_recovery_ignores_repeat_press() {
        // Windows: キーリピートで押下中キーの KeyPress が届くため、無視しなければならない
        let b = vec![binding("a", ActionKind::StartRecord, "rightcontrol")];
        let mut t = KeyTracker::new(false);
        t.on_event(&EventType::KeyPress(Key::ControlRight), &b);
        let ev = t.on_event(&EventType::KeyPress(Key::ControlRight), &b);
        assert!(ev.is_empty(), "{ev:?}");
    }

    #[test]
    fn tracker_same_key_for_ptt_and_hands_free_prefers_hands_free() {
        let b = vec![
            binding("ptt", ActionKind::StartRecord, "rightoption"),
            binding("hf", ActionKind::HandsFree, "rightoption"),
        ];
        let mut t = KeyTracker::new(true);
        let ev = t.on_event(&EventType::KeyPress(Key::AltGr), &b);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert!(matches!(
            &ev[0],
            ShortcutEvent::StartRecording { binding_id, mode: RecordMode::HandsFree } if binding_id == "hf"
        ));
        // PTT として押下中扱いにしていないので、離しても停止イベントは出ない
        assert!(t
            .on_event(&EventType::KeyRelease(Key::AltGr), &b)
            .is_empty());
    }

    #[test]
    fn tracker_ptt_then_hands_free_combo_emits_both_in_order() {
        // 録音キー (右 Option) を押しながら Space → PTT 開始 → ハンズフリー
        let b = vec![
            binding("ptt", ActionKind::StartRecord, "rightoption"),
            binding("hf", ActionKind::HandsFree, "rightoption+space"),
        ];
        let mut t = KeyTracker::new(true);
        let ev = t.on_event(&EventType::KeyPress(Key::AltGr), &b);
        assert!(is_start(&ev[0], "ptt"));
        let ev = t.on_event(&EventType::KeyPress(Key::Space), &b);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert!(matches!(
            &ev[0],
            ShortcutEvent::StartRecording {
                mode: RecordMode::HandsFree,
                ..
            }
        ));
    }

    #[test]
    fn tracker_paste_last_fires_once_and_swallows_key() {
        let b = vec![binding("p", ActionKind::PasteLast, "leftmeta+leftshift+v")];
        let mut t = KeyTracker::new(false);
        t.on_event(&EventType::KeyPress(Key::MetaLeft), &b);
        assert!(!t.should_swallow(), "修飾キーは握り潰さない");
        // 右 Shift でも一致する
        t.on_event(&EventType::KeyPress(Key::ShiftRight), &b);
        let ev = t.on_event(&EventType::KeyPress(Key::KeyV), &b);
        assert!(
            matches!(ev.as_slice(), [ShortcutEvent::PasteLast]),
            "{ev:?}"
        );
        assert!(t.should_swallow());
        // キーリピート (Windows): 発火しないが握り潰す
        let ev = t.on_event(&EventType::KeyPress(Key::KeyV), &b);
        assert!(ev.is_empty());
        assert!(t.should_swallow());
        // V の解放も握り潰し、修飾キーの解放は通す
        t.on_event(&EventType::KeyRelease(Key::KeyV), &b);
        assert!(t.should_swallow());
        t.on_event(&EventType::KeyRelease(Key::ShiftRight), &b);
        assert!(!t.should_swallow());
    }

    #[test]
    fn tracker_plain_v_and_cmd_v_are_not_swallowed() {
        let b = vec![binding("p", ActionKind::PasteLast, "leftmeta+leftshift+v")];
        let mut t = KeyTracker::new(false);
        let ev = t.on_event(&EventType::KeyPress(Key::KeyV), &b);
        assert!(ev.is_empty() && !t.should_swallow());
        t.on_event(&EventType::KeyRelease(Key::KeyV), &b);
        t.on_event(&EventType::KeyPress(Key::MetaLeft), &b);
        let ev = t.on_event(&EventType::KeyPress(Key::KeyV), &b);
        assert!(ev.is_empty() && !t.should_swallow());
    }
}
