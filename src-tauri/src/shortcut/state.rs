use crate::shortcut::listener::RecordMode;
use std::time::{Duration, Instant};

/// 押下時間がこれ未満なら「タップ」とみなす (これ以上は長押し=通常 PTT)。
pub const TAP_MAX: Duration = Duration::from_millis(400);
/// タップ後、次の押下をハンズフリー確定として待つ猶予時間。
pub const GRACE: Duration = Duration::from_millis(400);
/// 1 回の録音の上限時間。これを超えたら自動で停止・文字起こしする。
/// 他アプリにキー解放を握り潰されて録音が止まらなくなった場合の安全弁を兼ねる。
/// 16kHz モノラル WAV (約 1.9MB/分) で STT API の 25MB 上限に達する約 13 分より短くしている。
pub const MAX_RECORDING: Duration = Duration::from_secs(12 * 60);

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub double_tap_enabled: bool,
    pub tap_max: Duration,
    pub grace: Duration,
    pub max_recording: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            double_tap_enabled: true,
            tap_max: TAP_MAX,
            grace: GRACE,
            max_recording: MAX_RECORDING,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Input {
    Press {
        binding_id: String,
        mode: RecordMode,
    },
    Release {
        binding_id: String,
    },
    GraceTimeout,
    /// 録音が `Config::max_recording` に達した。
    MaxDurationReached,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    StartRecording,
    StopAndProcess,
    CancelRecording,
    EmitHandsFree,
}

#[derive(Debug, Clone)]
enum State {
    Idle,
    PttRecording {
        binding_id: String,
        pressed_at: Instant,
    },
    TapGrace {
        binding_id: String,
        deadline: Instant,
    },
    HandsFree,
}

/// PTT のダブルタップ検出とハンズフリー確定の状態機械。
///
/// tokio/rdev に依存しない純粋なロジックとして切り出すことで、main ループの
/// 非同期処理と分離してユニットテストできるようにしている。
pub struct TapMachine {
    state: State,
    /// 録音開始時刻 (Idle 以外の間だけ Some)。上限時間の判定に使う。
    recording_since: Option<Instant>,
}

impl Default for TapMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl TapMachine {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            recording_since: None,
        }
    }

    /// TapGrace 中のみ猶予切れの締切時刻を返す。main ループはこれを
    /// `tokio::time::sleep_until` の対象にして GraceTimeout を発火させる。
    pub fn grace_deadline(&self) -> Option<Instant> {
        match &self.state {
            State::TapGrace { deadline, .. } => Some(*deadline),
            _ => None,
        }
    }

    /// 次に発火させるべきタイマーと、その時に投入する Input。
    /// main ループはこれを `tokio::time::sleep_until` の対象にする。
    pub fn next_timer(&self, cfg: Config) -> Option<(Instant, Input)> {
        let grace = self.grace_deadline().map(|d| (d, Input::GraceTimeout));
        let max = self
            .recording_since
            .map(|s| (s + cfg.max_recording, Input::MaxDurationReached));
        match (grace, max) {
            (Some(g), Some(m)) => Some(if g.0 <= m.0 { g } else { m }),
            (g, m) => g.or(m),
        }
    }

    /// pipeline.start() が失敗した場合など、外的要因で Idle に強制復帰させる。
    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.recording_since = None;
    }

    pub fn handle(&mut self, input: Input, now: Instant, cfg: Config) -> Vec<Effect> {
        let effects = self.transition(input, now, cfg);
        if effects.contains(&Effect::StartRecording) {
            self.recording_since = Some(now);
        }
        if matches!(self.state, State::Idle) {
            self.recording_since = None;
        }
        effects
    }

    fn transition(&mut self, input: Input, now: Instant, cfg: Config) -> Vec<Effect> {
        match (&self.state, input) {
            (State::Idle, Input::MaxDurationReached) => vec![],
            (_, Input::MaxDurationReached) => {
                tracing::warn!("recording reached max duration, stopping");
                self.state = State::Idle;
                vec![Effect::StopAndProcess]
            }

            (State::Idle, Input::Press { binding_id, mode }) => match mode {
                RecordMode::PushToTalk => {
                    self.state = State::PttRecording {
                        binding_id,
                        pressed_at: now,
                    };
                    vec![Effect::StartRecording]
                }
                RecordMode::HandsFree => {
                    self.state = State::HandsFree;
                    vec![Effect::StartRecording, Effect::EmitHandsFree]
                }
            },
            (State::Idle, Input::Release { .. }) => vec![],
            (State::Idle, Input::GraceTimeout) => vec![],
            (State::Idle, Input::Cancel) => vec![],

            (
                State::PttRecording {
                    binding_id,
                    pressed_at,
                },
                Input::Release { binding_id: rid },
            ) if *binding_id == rid => {
                let is_tap = now.saturating_duration_since(*pressed_at) < cfg.tap_max;
                if is_tap && cfg.double_tap_enabled {
                    self.state = State::TapGrace {
                        binding_id: rid,
                        deadline: now + cfg.grace,
                    };
                    vec![]
                } else {
                    self.state = State::Idle;
                    vec![Effect::StopAndProcess]
                }
            }
            (State::PttRecording { .. }, Input::Release { .. }) => vec![],
            (
                State::PttRecording { .. },
                Input::Press {
                    mode: RecordMode::PushToTalk,
                    ..
                },
            ) => {
                vec![]
            }
            // 録音キーを押しながらハンズフリーキー (例: 録音キー+Space) → ハンズフリーに固定。
            // 録音は止めずに継続し、以後キーを離しても止まらない。
            (
                State::PttRecording { .. },
                Input::Press {
                    mode: RecordMode::HandsFree,
                    ..
                },
            ) => {
                self.state = State::HandsFree;
                vec![Effect::EmitHandsFree]
            }
            (State::PttRecording { .. }, Input::Cancel) => {
                self.state = State::Idle;
                vec![Effect::CancelRecording]
            }
            (State::PttRecording { .. }, Input::GraceTimeout) => vec![],

            (
                State::TapGrace { binding_id, .. },
                Input::Press {
                    binding_id: pid,
                    mode: RecordMode::PushToTalk,
                },
            ) if *binding_id == pid => {
                self.state = State::HandsFree;
                vec![Effect::EmitHandsFree]
            }
            (
                State::TapGrace { .. },
                Input::Press {
                    binding_id,
                    mode: RecordMode::PushToTalk,
                },
            ) => {
                self.state = State::PttRecording {
                    binding_id,
                    pressed_at: now,
                };
                vec![]
            }
            (
                State::TapGrace { .. },
                Input::Press {
                    mode: RecordMode::HandsFree,
                    ..
                },
            ) => {
                self.state = State::HandsFree;
                vec![Effect::EmitHandsFree]
            }
            (State::TapGrace { .. }, Input::Release { .. }) => vec![],
            (State::TapGrace { .. }, Input::GraceTimeout) => {
                self.state = State::Idle;
                vec![Effect::StopAndProcess]
            }
            (State::TapGrace { .. }, Input::Cancel) => {
                self.state = State::Idle;
                vec![Effect::CancelRecording]
            }

            (State::HandsFree, Input::Press { .. }) => {
                self.state = State::Idle;
                vec![Effect::StopAndProcess]
            }
            (State::HandsFree, Input::Release { .. }) => vec![],
            (State::HandsFree, Input::GraceTimeout) => vec![],
            (State::HandsFree, Input::Cancel) => {
                self.state = State::Idle;
                vec![Effect::CancelRecording]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    fn cfg_disabled() -> Config {
        Config {
            double_tap_enabled: false,
            ..Config::default()
        }
    }

    fn press(id: &str) -> Input {
        Input::Press {
            binding_id: id.to_string(),
            mode: RecordMode::PushToTalk,
        }
    }

    fn press_hf(id: &str) -> Input {
        Input::Press {
            binding_id: id.to_string(),
            mode: RecordMode::HandsFree,
        }
    }

    fn release(id: &str) -> Input {
        Input::Release {
            binding_id: id.to_string(),
        }
    }

    #[test]
    fn long_press_stops_immediately() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        assert_eq!(
            m.handle(press("a"), t0, cfg()),
            vec![Effect::StartRecording]
        );
        let t1 = t0 + Duration::from_millis(500);
        assert_eq!(
            m.handle(release("a"), t1, cfg()),
            vec![Effect::StopAndProcess]
        );
        assert!(m.grace_deadline().is_none());
    }

    #[test]
    fn tap_enters_grace_without_effect() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(m.handle(release("a"), t1, cfg()), vec![]);
        assert!(m.grace_deadline().is_some());
    }

    #[test]
    fn grace_timeout_processes_as_normal_ptt() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        let t1 = t0 + Duration::from_millis(100);
        m.handle(release("a"), t1, cfg());
        let t2 = t1 + Duration::from_millis(400);
        assert_eq!(
            m.handle(Input::GraceTimeout, t2, cfg()),
            vec![Effect::StopAndProcess]
        );
        assert!(m.grace_deadline().is_none());
    }

    #[test]
    fn double_tap_locks_hands_free_and_swallows_releases() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        let t1 = t0 + Duration::from_millis(100);
        m.handle(release("a"), t1, cfg());
        let t2 = t1 + Duration::from_millis(100);
        assert_eq!(m.handle(press("a"), t2, cfg()), vec![Effect::EmitHandsFree]);
        // 2回目押下の release は握り潰される
        assert_eq!(m.handle(release("a"), t2, cfg()), vec![]);
        // 3回目押下で停止
        let t3 = t2 + Duration::from_millis(200);
        assert_eq!(
            m.handle(press("a"), t3, cfg()),
            vec![Effect::StopAndProcess]
        );
        // 3回目押下の release も握り潰される
        assert_eq!(m.handle(release("a"), t3, cfg()), vec![]);
    }

    #[test]
    fn press_duration_exactly_tap_max_is_long_press() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        let t1 = t0 + TAP_MAX;
        assert_eq!(
            m.handle(release("a"), t1, cfg()),
            vec![Effect::StopAndProcess]
        );
    }

    #[test]
    fn double_tap_disabled_processes_tap_immediately() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg_disabled());
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            m.handle(release("a"), t1, cfg_disabled()),
            vec![Effect::StopAndProcess]
        );
    }

    #[test]
    fn cancel_from_each_recording_state_discards() {
        for setup in [
            (|m: &mut TapMachine, t0: Instant| {
                m.handle(press("a"), t0, cfg());
            }) as fn(&mut TapMachine, Instant),
            |m: &mut TapMachine, t0: Instant| {
                m.handle(press("a"), t0, cfg());
                m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
            },
            |m: &mut TapMachine, t0: Instant| {
                m.handle(press("a"), t0, cfg());
                m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
                m.handle(press("a"), t0 + Duration::from_millis(200), cfg());
            },
        ] {
            let mut m = TapMachine::new();
            let t0 = Instant::now();
            setup(&mut m, t0);
            assert_eq!(
                m.handle(Input::Cancel, t0, cfg()),
                vec![Effect::CancelRecording]
            );
            assert!(m.grace_deadline().is_none());
        }
    }

    #[test]
    fn tap_grace_takeover_by_different_binding() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
        let t1 = t0 + Duration::from_millis(150);
        assert_eq!(m.handle(press("b"), t1, cfg()), vec![]);
        assert!(m.grace_deadline().is_none());
        // 新バインドの release は通常の PTT として処理される
        let t2 = t1 + Duration::from_millis(500);
        assert_eq!(
            m.handle(release("b"), t2, cfg()),
            vec![Effect::StopAndProcess]
        );
    }

    #[test]
    fn hands_free_action_key_toggles_from_idle_and_stops_while_recording() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        assert_eq!(
            m.handle(press_hf("h"), t0, cfg()),
            vec![Effect::StartRecording, Effect::EmitHandsFree]
        );
        assert_eq!(m.handle(release("h"), t0, cfg()), vec![]);
        assert_eq!(
            m.handle(press_hf("h"), t0 + Duration::from_millis(500), cfg()),
            vec![Effect::StopAndProcess]
        );
    }

    #[test]
    fn hands_free_key_during_ptt_locks_hands_free_without_stopping() {
        // 録音キーを押しながらハンズフリーキー → 録音を継続したままハンズフリーに固定
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        assert_eq!(
            m.handle(press_hf("h"), t0, cfg()),
            vec![Effect::EmitHandsFree]
        );
        // キーを離しても止まらない
        assert_eq!(
            m.handle(release("a"), t0 + Duration::from_secs(1), cfg()),
            vec![]
        );
        // もう一度ハンズフリーキーで停止
        assert_eq!(
            m.handle(press_hf("h"), t0 + Duration::from_secs(5), cfg()),
            vec![Effect::StopAndProcess]
        );

        let mut m2 = TapMachine::new();
        m2.handle(press("a"), t0, cfg());
        m2.handle(release("a"), t0 + Duration::from_millis(100), cfg());
        assert_eq!(
            m2.handle(press_hf("h"), t0 + Duration::from_millis(150), cfg()),
            vec![Effect::EmitHandsFree]
        );
        assert_eq!(
            m2.handle(Input::GraceTimeout, t0 + Duration::from_secs(1), cfg()),
            vec![]
        );
    }

    #[test]
    fn unrelated_binding_release_and_press_during_ptt_recording_are_ignored() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        assert_eq!(m.handle(release("b"), t0, cfg()), vec![]);
        assert_eq!(m.handle(press("b"), t0, cfg()), vec![]);
    }

    #[test]
    fn stale_grace_timeout_in_idle_or_hands_free_has_no_effect() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        assert_eq!(m.handle(Input::GraceTimeout, t0, cfg()), vec![]);

        m.handle(press("a"), t0, cfg());
        m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
        m.handle(press("a"), t0 + Duration::from_millis(150), cfg());
        assert_eq!(
            m.handle(Input::GraceTimeout, t0 + Duration::from_millis(200), cfg()),
            vec![]
        );
    }

    #[test]
    fn max_duration_timer_stops_any_recording_state() {
        let t0 = Instant::now();
        // PTT 押しっぱなし (解放取りこぼし含む)
        let mut m = TapMachine::new();
        m.handle(press("a"), t0, cfg());
        let (at, input) = m.next_timer(cfg()).unwrap();
        assert_eq!(at, t0 + MAX_RECORDING);
        assert!(matches!(input, Input::MaxDurationReached));
        assert_eq!(m.handle(input, at, cfg()), vec![Effect::StopAndProcess]);
        assert!(m.next_timer(cfg()).is_none());

        // ハンズフリー
        let mut m = TapMachine::new();
        m.handle(press_hf("h"), t0, cfg());
        assert_eq!(
            m.handle(Input::MaxDurationReached, t0 + MAX_RECORDING, cfg()),
            vec![Effect::StopAndProcess]
        );
        // 後から押しても Idle からの新規録音になる
        assert_eq!(
            m.handle(press_hf("h"), t0 + MAX_RECORDING, cfg()),
            vec![Effect::StartRecording, Effect::EmitHandsFree]
        );
    }

    #[test]
    fn next_timer_prefers_earlier_grace_and_keeps_original_start() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
        let (at, input) = m.next_timer(cfg()).unwrap();
        assert!(matches!(input, Input::GraceTimeout));
        assert_eq!(at, t0 + Duration::from_millis(100) + GRACE);
        // ダブルタップでハンズフリーに入っても上限は最初の録音開始から数える
        m.handle(press("a"), t0 + Duration::from_millis(200), cfg());
        let (at, input) = m.next_timer(cfg()).unwrap();
        assert!(matches!(input, Input::MaxDurationReached));
        assert_eq!(at, t0 + MAX_RECORDING);
    }

    #[test]
    fn max_duration_in_idle_is_noop_and_no_timer_when_idle() {
        let mut m = TapMachine::new();
        assert!(m.next_timer(cfg()).is_none());
        assert_eq!(
            m.handle(Input::MaxDurationReached, Instant::now(), cfg()),
            vec![]
        );
    }

    #[test]
    fn reset_returns_to_idle() {
        let mut m = TapMachine::new();
        let t0 = Instant::now();
        m.handle(press("a"), t0, cfg());
        m.handle(release("a"), t0 + Duration::from_millis(100), cfg());
        assert!(m.grace_deadline().is_some());
        m.reset();
        assert!(m.grace_deadline().is_none());
        assert_eq!(m.handle(release("a"), t0, cfg()), vec![]);
    }
}
