use crate::api::error::{ApiError, UserFacingError};
use crate::api::whisper::WhisperClient;
use crate::audio::recorder::{LevelCb, Recorder, STT_SAMPLE_RATE};
use crate::config::settings::ProviderConfig;
use crate::dictionary::replace::Dictionary;
use crate::history::store::HistoryStore;
use crate::util::lock_or_recover;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

pub struct CurrentTask {
    pub join: JoinHandle<()>,
    /// 採番された世代。完了時のクリーンアップが「自分が登録したタスク」の
    /// ときだけ current_task を解放するための照合キー。これがないと、
    /// 旧タスクの完了処理が後から登録された新タスクのハンドルを握り潰し、
    /// Cancel が新タスクに効かなくなる。
    pub gen: u64,
}

pub struct Pipeline {
    pub recorder: Mutex<Recorder>,
    // ダブル Arc パターン: 外側の Mutex で swap、内側の Arc でクローン後に非同期呼び出し
    pub client: Arc<Mutex<Arc<WhisperClient>>>,
    pub dict: Arc<Mutex<Dictionary>>,
    pub history: Arc<HistoryStore>,
    pub translate: Arc<Mutex<bool>>,
    pub language: Arc<Mutex<String>>,
    /// 選択中の入力デバイス名。None ならシステムのデフォルトマイクを使う。
    /// save_settings から update_input_device 経由で即時反映される (api_key と同じパターン)。
    pub input_device: Arc<Mutex<Option<String>>>,
    started_at: Mutex<Option<Instant>>,
    pub current_task: Mutex<Option<CurrentTask>>,
    task_gen: AtomicU64,
    /// STT を再試行するときに呼ぶ通知 (UI に「再試行中」を出す)。
    on_stt_retry: Mutex<Option<RetryCb>>,
    /// 直近の STT の応答状況。応答なしが続いているときは再試行せず早めにエラーにする。
    stt_health: Mutex<SttHealth>,
}

/// STT 再試行の通知コールバック。
pub type RetryCb = Arc<dyn Fn() + Send + Sync>;

impl Pipeline {
    pub fn new(
        client: WhisperClient,
        dict: Dictionary,
        history: Arc<HistoryStore>,
        language: String,
        translate: bool,
        input_device: Option<String>,
    ) -> Self {
        Self {
            recorder: Mutex::new(Recorder::new()),
            client: Arc::new(Mutex::new(Arc::new(client))),
            dict: Arc::new(Mutex::new(dict)),
            history,
            translate: Arc::new(Mutex::new(translate)),
            language: Arc::new(Mutex::new(language)),
            input_device: Arc::new(Mutex::new(input_device)),
            started_at: Mutex::new(None),
            current_task: Mutex::new(None),
            task_gen: AtomicU64::new(0),
            on_stt_retry: Mutex::new(None),
            stt_health: Mutex::new(SttHealth::default()),
        }
    }

    /// STT を再試行するときの通知先を設定する。
    pub fn set_on_stt_retry(&self, cb: RetryCb) {
        *lock_or_recover(&self.on_stt_retry) = Some(cb);
    }

    fn notify_stt_retry(&self) {
        let cb = lock_or_recover(&self.on_stt_retry).clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    /// current_task 用の世代番号を採番する。
    pub fn next_task_gen(&self) -> u64 {
        self.task_gen.fetch_add(1, Ordering::Relaxed)
    }

    /// 現在までに採番された世代数。処理タスクが新しく始まったかの比較に使う。
    pub fn current_task_gen(&self) -> u64 {
        self.task_gen.load(Ordering::Relaxed)
    }

    /// `gen` が最後に採番された世代か (後から新しい処理タスクが始まっていないか)。
    pub fn is_latest_task_gen(&self, gen: u64) -> bool {
        self.task_gen.load(Ordering::Relaxed) == gen + 1
    }

    /// 録音中 (start 済みで stop/cancel 前) かどうか。
    /// 旧タスクの完了処理が進行中の新録音の UI を巻き戻さないための判定に使う。
    pub fn is_recording(&self) -> bool {
        lock_or_recover(&self.started_at).is_some()
    }

    // ── API キー更新 ──────────────────────────────────────────────

    pub fn update_api_key(&self, key: String) {
        lock_or_recover(&self.client).set_api_key(key);
    }

    // ── 入力デバイス更新 ──────────────────────────────────────────

    /// 選択中の入力デバイスを更新する。次回の録音開始から反映される (再起動不要)。
    pub fn update_input_device(&self, device: Option<String>) {
        *lock_or_recover(&self.input_device) = device;
    }

    // ── クライアント再構築 ───────────────────────────────────────

    pub fn rebuild_stt_client(&self, config: &ProviderConfig, api_key: String) {
        let new_client = Arc::new(WhisperClient::new(
            config.base_url.clone(),
            config.model.clone(),
            config.auth_kind.clone(),
            api_key,
        ));
        *lock_or_recover(&self.client) = new_client;
    }

    // ── 録音 / 処理 ───────────────────────────────────────────────

    pub fn start(&self, on_level: Option<LevelCb>) -> anyhow::Result<()> {
        // 未設定のまま録音 → HTTP 401 で初めて失敗、という体験を避けるための事前ガード
        if !lock_or_recover(&self.client).is_configured() {
            anyhow::bail!(
                "STT の設定が未完了です。設定画面でエンドポイントと API キーを確認してください"
            );
        }
        tracing::info!("recording: start");
        let device = lock_or_recover(&self.input_device).clone();
        lock_or_recover(&self.recorder).start(device.as_deref(), on_level)?;
        *lock_or_recover(&self.started_at) = Some(Instant::now());
        Ok(())
    }

    pub async fn stop_and_process(&self) -> anyhow::Result<String> {
        tracing::info!("stop_and_process: acquiring recorder lock");
        let wav = {
            let mut rec = lock_or_recover(&self.recorder);
            tracing::info!("stop_and_process: lock acquired, calling stop()");
            rec.stop()
        };
        tracing::info!("stop_and_process: recorder.stop() returned");
        let elapsed = lock_or_recover(&self.started_at)
            .take()
            .map(|s| s.elapsed().as_millis() as i64)
            .unwrap_or(0);
        tracing::info!("recording: stop ({elapsed}ms, {} bytes)", wav.len());

        if wav.len() <= 44 {
            tracing::debug!("wav too short, skipping");
            return Ok(String::new());
        }
        let (rms, peak) = wav_stats(&wav);
        tracing::info!(
            "recording: rms={:.1}, peak={} (skip if rms<{} & peak<{})",
            rms,
            peak,
            SILENCE_THRESHOLD_RMS,
            SILENCE_THRESHOLD_PEAK
        );
        // 無音スキップは RMS とピーク振幅の両方が低いときだけ行う。
        // 低ゲインのマイクで音量が小さい実発話を、RMS だけで弾いてしまうのを防ぐ。
        // 発話があれば子音・破裂音などでピークが立つため、ピークが閾値を超えていれば通す。
        if rms < SILENCE_THRESHOLD_RMS && (peak as f64) < SILENCE_THRESHOLD_PEAK {
            tracing::info!("silent audio, skipping transcription");
            return Ok(String::new());
        }

        let translate = *lock_or_recover(&self.translate);
        let language = lock_or_recover(&self.language).clone();

        tracing::info!("stt: request (translate={translate}, language={language})");
        let client = lock_or_recover(&self.client).clone();
        // 直前に STT サーバーが応答しなかった場合は再試行せず、早めにエラーにする
        // (サーバー停止中に話すたびに 40 秒近く待たされないように)
        let allow_retry = !lock_or_recover(&self.stt_health).recently_unresponsive(Instant::now());
        if !allow_retry {
            tracing::info!("stt: server was unresponsive recently, not retrying this time");
        }
        let res = run_stt(&client, &wav, &language, translate, allow_retry, || {
            self.notify_stt_retry()
        })
        .await;
        lock_or_recover(&self.stt_health).record(&res, Instant::now());
        let raw = res.map_err(|e| e.error)?;
        tracing::info!("stt: response {:?}", raw);

        let after_dict = lock_or_recover(&self.dict).apply(&raw);
        if after_dict != raw {
            tracing::debug!("dict: {:?} -> {:?}", raw, after_dict);
        }

        let final_text = after_dict;

        self.history
            .insert(&final_text, &language, translate, elapsed)?;
        Ok(final_text)
    }

    /// 録音テスト用: 録音を停止して文字起こしのみ行う。
    /// 履歴への保存・LLM 補正・テキスト挿入は行わず、辞書置換のみ適用して結果を返す。
    /// 設定画面の「録音テスト」ボタンから呼ばれる。
    ///
    /// 本番の `stop_and_process` と違い、無音スキップは行わない。
    /// テストはユーザーが明示的に開始するものなので、捕捉した音声はそのまま STT に送る。
    /// マイクからサンプルを 1 件も取得できなかった場合のみエラーを返す
    /// (マイク権限やデバイス選択の問題を切り分けやすくするため)。
    pub async fn stop_and_transcribe_test(&self) -> anyhow::Result<String> {
        let wav = {
            let mut rec = lock_or_recover(&self.recorder);
            rec.stop()
        };
        *lock_or_recover(&self.started_at) = None;

        let sample_count = wav.len().saturating_sub(44) / 2;
        tracing::info!(
            "test recording: stop ({} bytes, ~{} samples)",
            wav.len(),
            sample_count
        );

        if sample_count == 0 {
            anyhow::bail!(
                "マイクから音声を取得できませんでした。マイクの権限と入力デバイスを確認してください"
            );
        }

        let translate = *lock_or_recover(&self.translate);
        let language = lock_or_recover(&self.language).clone();
        let client = lock_or_recover(&self.client).clone();
        // 録音テストはサーバーの復旧確認にも使うため、常に再試行を許可する
        let res = run_stt(&client, &wav, &language, translate, true, || {
            self.notify_stt_retry()
        })
        .await;
        lock_or_recover(&self.stt_health).record(&res, Instant::now());
        let raw = res
            .map_err(|e| e.error)
            .inspect_err(|e| tracing::error!("test recording: stt error: {e:#}"))?;
        tracing::info!("test recording: stt result {:?}", raw);
        Ok(lock_or_recover(&self.dict).apply(&raw))
    }

    /// 録音を破棄し、処理中タスクを強制終了する。
    pub fn cancel(&self) {
        lock_or_recover(&self.recorder).stop();
        *lock_or_recover(&self.started_at) = None;
        if let Some(task) = lock_or_recover(&self.current_task).take() {
            task.join.abort();
        }
    }
}

/// STT を呼び出す。応答が無い・一時的なエラーのときは 1 回だけ自動で再試行する。
///
/// 1 回目は短めの待ち時間で打ち切る (正常なら数秒で返るため)。STT サーバーは
/// まれに応答しない・一時的なエラーを返すことがあるが、送り直すと成功する
/// ことが多い。再試行の前に `on_retry` を呼んで UI に「再試行中」を出す。
/// 認証エラーや URL 誤りなど、送り直しても結果が変わらないエラーは再試行しない。
/// `allow_retry` が false のとき (直前にサーバーが応答しなかったとき) は再試行しない。
async fn run_stt(
    client: &WhisperClient,
    wav: &[u8],
    language: &str,
    translate: bool,
    allow_retry: bool,
    on_retry: impl Fn(),
) -> Result<String, SttError> {
    run_stt_with_retry(
        client,
        wav,
        language,
        translate,
        [
            stt_first_timeout_for(wav.len()),
            stt_retry_timeout_for(wav.len()),
        ],
        allow_retry,
        RETRY_DELAY,
        on_retry,
    )
    .await
}

/// 再試行までの待ち時間。
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// STT 呼び出しの最終的な失敗。
#[derive(Debug)]
pub struct SttError {
    pub error: anyhow::Error,
    /// サーバーが応答しなかった (待ち時間切れ) ことによる失敗か
    pub unresponsive: bool,
}

impl std::fmt::Display for SttError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.error)
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_stt_with_retry(
    client: &WhisperClient,
    wav: &[u8],
    language: &str,
    translate: bool,
    limits: [Duration; 2],
    allow_retry: bool,
    retry_delay: Duration,
    on_retry: impl Fn(),
) -> Result<String, SttError> {
    let first = stt_attempt(client, wav, language, translate, limits[0]).await;
    let failure = match first {
        Ok(text) => return Ok(text),
        Err(f) if !allow_retry && f.is_unresponsive() => {
            return Err(SttError {
                error: UserFacingError::stt_still_unresponsive(limits[0].as_secs()).into(),
                unresponsive: true,
            });
        }
        Err(f) if allow_retry && f.is_retryable() => f,
        Err(f) => return Err(f.into_stt_error(false)),
    };
    tracing::warn!("stt: attempt 1 failed ({failure}), retrying");
    on_retry();
    tokio::time::sleep(retry_delay).await;
    match stt_attempt(client, wav, language, translate, limits[1]).await {
        Ok(text) => {
            tracing::info!("stt: retry succeeded");
            Ok(text)
        }
        Err(f) => Err(f.into_stt_error(true)),
    }
}

/// 直近の STT の応答状況。
///
/// サーバーが応答しなかった直後の録音は、再試行しても応答しない可能性が高い。
/// 一定時間内に応答なしで失敗していたら再試行を省き、早めにエラーを返す。
/// 1 度でも応答があれば (成功・エラー応答いずれも) 通常に戻す。
#[derive(Debug, Default)]
pub struct SttHealth {
    last_unresponsive: Option<Instant>,
}

/// 応答なしの失敗から、再試行を省く期間。
const UNRESPONSIVE_WINDOW: Duration = Duration::from_secs(120);

impl SttHealth {
    pub fn recently_unresponsive(&self, now: Instant) -> bool {
        self.last_unresponsive
            .is_some_and(|t| now.saturating_duration_since(t) < UNRESPONSIVE_WINDOW)
    }

    pub fn record(&mut self, res: &Result<String, SttError>, now: Instant) {
        match res {
            Err(e) if e.unresponsive => self.last_unresponsive = Some(now),
            _ => self.last_unresponsive = None,
        }
    }
}

/// 1 回分の STT 呼び出しの失敗。
#[derive(Debug)]
enum SttFailure {
    /// 待ち時間内に応答が無かった
    Timeout(Duration),
    Api(ApiError),
}

impl std::fmt::Display for SttFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SttFailure::Timeout(d) => write!(f, "no response within {}s", d.as_secs()),
            SttFailure::Api(e) => write!(f, "{e}"),
        }
    }
}

impl SttFailure {
    /// 送り直せば成功する見込みがあるか。
    fn is_retryable(&self) -> bool {
        match self {
            SttFailure::Timeout(_) => true,
            // 応答の形式が違う (互換エンドポイントでない) 場合は送り直しても同じ
            SttFailure::Api(ApiError::Network(e)) => !e.is_decode(),
            SttFailure::Api(ApiError::Io(_)) => true,
            // 5xx はサーバー側の一時的な不調。本文の無い 400 も一部のサーバーが一時的に返すことがある
            SttFailure::Api(ApiError::Status { status, body }) => {
                *status >= 500 || (*status == 400 && body.trim().is_empty())
            }
        }
    }

    /// サーバーが応答しなかった (待ち時間切れ) か。
    fn is_unresponsive(&self) -> bool {
        match self {
            SttFailure::Timeout(_) => true,
            SttFailure::Api(ApiError::Network(e)) => e.is_timeout(),
            _ => false,
        }
    }

    fn into_stt_error(self, retried: bool) -> SttError {
        let unresponsive = self.is_unresponsive();
        SttError {
            error: self.into_error(retried),
            unresponsive,
        }
    }

    fn into_error(self, retried: bool) -> anyhow::Error {
        match self {
            SttFailure::Timeout(d) if retried => {
                UserFacingError::stt_timeout_after_retry(d.as_secs()).into()
            }
            SttFailure::Timeout(d) => UserFacingError::stt_timeout(d.as_secs()).into(),
            SttFailure::Api(e) => UserFacingError::from(&e).into(),
        }
    }
}

async fn stt_attempt(
    client: &WhisperClient,
    wav: &[u8],
    language: &str,
    translate: bool,
    limit: Duration,
) -> Result<String, SttFailure> {
    let call = async {
        if translate {
            client.translate(wav).await
        } else {
            client.transcribe(wav, language, None).await
        }
    };
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(e)) => Err(SttFailure::Api(e)),
        Err(_) => Err(SttFailure::Timeout(limit)),
    }
}

fn audio_secs_of(wav_len: usize) -> f64 {
    wav_len.saturating_sub(WAV_HEADER) as f64 / STT_BYTES_PER_SEC
}

/// 1 回目の待ち時間: 10 秒 + 音声長 (上限 300 秒)。
/// 正常な STT は音声長よりずっと短い時間で返るため、これを超えたら不調とみなして再試行する。
pub fn stt_first_timeout_for(wav_len: usize) -> Duration {
    let secs = (10.0 + audio_secs_of(wav_len)).min(300.0);
    Duration::from_secs(secs as u64)
}

/// 再試行の待ち時間: 20 秒 + 音声長の 2 倍 (上限 300 秒)。
/// 長い音声や低速なセルフホスト Whisper でも処理しきれるよう 1 回目より長く待つ。
pub fn stt_retry_timeout_for(wav_len: usize) -> Duration {
    let secs = (20.0 + audio_secs_of(wav_len) * 2.0).min(300.0);
    Duration::from_secs(secs as u64)
}

/// STT 送信用 WAV (16kHz・モノラル・16bit) の 1 秒あたりのバイト数。
const STT_BYTES_PER_SEC: f64 = (STT_SAMPLE_RATE as f64) * 2.0;

const WAV_HEADER: usize = 44;
/// 無音判定の RMS 閾値。i16::MAX (32767) の約 1%。
const SILENCE_THRESHOLD_RMS: f64 = 300.0;
/// 無音判定のピーク振幅閾値。実発話なら子音・破裂音でこの値を超える。
/// RMS が低くてもピークがこれを超えていれば「無音ではない」と判断する。
const SILENCE_THRESHOLD_PEAK: f64 = 1200.0;

/// WAV の i16 サンプルから RMS とピーク絶対値を計算する。
/// Whisper は無音・環境音のみの音声に対して「ありがとうございます」などを幻覚するため、
/// 送信前にこの統計値で無音を弾く。
fn wav_stats(wav: &[u8]) -> (f64, i32) {
    let header = WAV_HEADER.min(wav.len());
    let sample_bytes = &wav[header..];
    if sample_bytes.len() < 2 {
        return (0.0, 0);
    }
    let mut sum_sq = 0.0_f64;
    let mut peak = 0_i32;
    for c in sample_bytes.chunks_exact(2) {
        let s = i16::from_le_bytes([c[0], c[1]]) as i32;
        sum_sq += (s as f64) * (s as f64);
        let a = s.abs();
        if a > peak {
            peak = a;
        }
    }
    let count = (sample_bytes.len() / 2) as f64;
    ((sum_sq / count).sqrt(), peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_of_secs(secs: f64) -> usize {
        WAV_HEADER + (secs * STT_BYTES_PER_SEC) as usize
    }

    #[test]
    fn stt_timeouts_are_short_for_short_clips() {
        // 3 秒の録音: 1 回目 13 秒 + 再試行 26 秒 = 最大でも約 40 秒でエラーになる
        assert_eq!(
            stt_first_timeout_for(wav_of_secs(3.0)),
            Duration::from_secs(13)
        );
        assert_eq!(
            stt_retry_timeout_for(wav_of_secs(3.0)),
            Duration::from_secs(26)
        );
        assert_eq!(stt_first_timeout_for(0), Duration::from_secs(10));
        assert_eq!(stt_retry_timeout_for(0), Duration::from_secs(20));
    }

    #[test]
    fn stt_timeouts_grow_with_audio_and_are_capped() {
        assert_eq!(
            stt_first_timeout_for(wav_of_secs(60.0)),
            Duration::from_secs(70)
        );
        assert_eq!(
            stt_retry_timeout_for(wav_of_secs(60.0)),
            Duration::from_secs(140)
        );
        assert_eq!(
            stt_retry_timeout_for(wav_of_secs(12.0 * 60.0)),
            Duration::from_secs(300)
        );
    }

    /// 接続ごとに決めた応答を返すテスト用 HTTP サーバー。
    enum Reply {
        /// 接続を受け付けるが応答しない
        Hang,
        Status(u16, &'static str),
        Text(&'static str),
    }

    async fn scripted_server(replies: Vec<Reply>) -> (String, Arc<AtomicU64>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let count = Arc::new(AtomicU64::new(0));
        let count_srv = count.clone();
        tokio::spawn(async move {
            for reply in replies {
                let (mut sock, _) = listener.accept().await.unwrap();
                count_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    // リクエスト (ヘッダー + Content-Length 分の本文) を読み切ってから応答する
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let len = text[..end]
                                .lines()
                                .find_map(|l| {
                                    let l = l.to_ascii_lowercase();
                                    l.strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if buf.len() >= end + 4 + len {
                                break;
                            }
                        }
                    }
                    let (status, body) = match reply {
                        Reply::Hang => {
                            tokio::time::sleep(Duration::from_secs(3600)).await;
                            return;
                        }
                        Reply::Status(s, b) => (s, b.to_string()),
                        Reply::Text(t) => (200, format!("{{\"text\":\"{t}\"}}")),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), count)
    }

    async fn run_scripted(replies: Vec<Reply>) -> (Result<String, SttError>, u64, u64) {
        run_scripted_with(replies, true).await
    }

    async fn run_scripted_with(
        replies: Vec<Reply>,
        allow_retry: bool,
    ) -> (Result<String, SttError>, u64, u64) {
        let (url, connections) = scripted_server(replies).await;
        let client = WhisperClient::new(
            url,
            "whisper-1".into(),
            crate::api::auth::AuthKind::None,
            String::new(),
        );
        let wav = vec![0u8; wav_of_secs(1.0)];
        let retries = AtomicU64::new(0);
        let res = run_stt_with_retry(
            &client,
            &wav,
            "ja",
            false,
            [Duration::from_millis(300), Duration::from_millis(1500)],
            allow_retry,
            Duration::from_millis(10),
            || {
                retries.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
        (
            res,
            retries.load(Ordering::SeqCst),
            connections.load(Ordering::SeqCst),
        )
    }

    #[tokio::test]
    async fn stt_retries_once_after_no_response() {
        let (res, retries, conns) = run_scripted(vec![Reply::Hang, Reply::Text("ok")]).await;
        assert_eq!(res.unwrap(), "ok");
        assert_eq!((retries, conns), (1, 2));
    }

    #[tokio::test]
    async fn stt_retries_server_errors_and_bare_400() {
        let (res, retries, _) = run_scripted(vec![Reply::Status(503, ""), Reply::Text("a")]).await;
        assert_eq!(res.unwrap(), "a");
        assert_eq!(retries, 1);

        let (res, retries, _) = run_scripted(vec![Reply::Status(400, ""), Reply::Text("b")]).await;
        assert_eq!(res.unwrap(), "b");
        assert_eq!(retries, 1);
    }

    #[tokio::test]
    async fn stt_does_not_retry_config_errors() {
        let (res, retries, conns) =
            run_scripted(vec![Reply::Status(401, "bad key"), Reply::Text("x")]).await;
        let err = res.unwrap_err().to_string();
        assert!(err.contains("認証"), "{err}");
        assert_eq!((retries, conns), (0, 1));

        // 本文のある 400 (モデル名誤り等) も送り直さない
        let (res, retries, _) =
            run_scripted(vec![Reply::Status(400, "unknown model"), Reply::Text("x")]).await;
        assert!(res.is_err());
        assert_eq!(retries, 0);
    }

    #[tokio::test]
    async fn stt_gives_up_after_one_retry() {
        let (res, retries, conns) =
            run_scripted(vec![Reply::Hang, Reply::Hang, Reply::Text("never")]).await;
        let err = res.unwrap_err().to_string();
        assert!(err.contains("応答がありませんでした"), "{err}");
        assert!(err.contains("再試行"), "{err}");
        assert_eq!((retries, conns), (1, 2));
    }

    #[tokio::test]
    async fn stt_fails_fast_without_retry_when_server_was_unresponsive() {
        let (res, retries, conns) =
            run_scripted_with(vec![Reply::Hang, Reply::Text("never")], false).await;
        let err = res.unwrap_err();
        assert!(err.unresponsive);
        assert!(err.to_string().contains("応答"), "{err}");
        assert_eq!((retries, conns), (0, 1));

        // 再試行しないモードでも、応答があれば普通に成功する
        let (res, _, _) = run_scripted_with(vec![Reply::Text("ok")], false).await;
        assert_eq!(res.unwrap(), "ok");
    }

    #[tokio::test]
    async fn stt_unresponsive_flag_only_for_no_response() {
        let (res, _, _) = run_scripted(vec![Reply::Hang, Reply::Hang]).await;
        assert!(res.unwrap_err().unresponsive);
        let (res, _, _) = run_scripted(vec![Reply::Status(401, "bad key")]).await;
        assert!(!res.unwrap_err().unresponsive);
    }

    #[test]
    fn stt_health_skips_retry_only_shortly_after_no_response() {
        let t0 = Instant::now();
        let mut h = SttHealth::default();
        assert!(!h.recently_unresponsive(t0));

        let unresponsive = Err(SttError {
            error: anyhow::anyhow!("x"),
            unresponsive: true,
        });
        h.record(&unresponsive, t0);
        assert!(h.recently_unresponsive(t0 + Duration::from_secs(60)));
        assert!(!h.recently_unresponsive(t0 + UNRESPONSIVE_WINDOW));

        // 応答があれば (エラー応答でも) 通常に戻る
        h.record(&unresponsive, t0);
        let auth_error = Err(SttError {
            error: anyhow::anyhow!("401"),
            unresponsive: false,
        });
        h.record(&auth_error, t0);
        assert!(!h.recently_unresponsive(t0));

        h.record(&unresponsive, t0);
        h.record(&Ok("text".into()), t0);
        assert!(!h.recently_unresponsive(t0));
    }
}
