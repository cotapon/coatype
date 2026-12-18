use crate::api::error::UserFacingError;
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
}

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
        let raw = run_stt(&client, &wav, &language, translate).await?;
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
        let raw = run_stt(&client, &wav, &language, translate).await?;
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

/// STT 呼び出しを音声長に応じたタイムアウト付きで実行する。
///
/// HTTP クライアント側の 300 秒タイムアウトだけだと、応答しないサーバーに対して
/// 数秒の録音でも最大 5 分「処理中」のまま待たされる (録音テストのスピナーが
/// 終わらない不具合)。短い音声ほど早く諦めてエラーを返す。
async fn run_stt(
    client: &WhisperClient,
    wav: &[u8],
    language: &str,
    translate: bool,
) -> anyhow::Result<String> {
    run_stt_with_limit(client, wav, language, translate, stt_timeout_for(wav.len())).await
}

async fn run_stt_with_limit(
    client: &WhisperClient,
    wav: &[u8],
    language: &str,
    translate: bool,
    limit: Duration,
) -> anyhow::Result<String> {
    let call = async {
        if translate {
            client.translate(wav).await
        } else {
            client.transcribe(wav, language, None).await
        }
    };
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(e)) => Err(UserFacingError::from(&e).into()),
        Err(_) => Err(UserFacingError::stt_timeout(limit.as_secs()).into()),
    }
}

/// 送信する WAV の長さから STT のタイムアウトを決める。
/// 60 秒 + 音声長の 1.5 倍 (アップロード + 低速なセルフホスト Whisper の処理を見込む)、上限 300 秒。
pub fn stt_timeout_for(wav_len: usize) -> Duration {
    let audio_secs = wav_len.saturating_sub(WAV_HEADER) as f64 / STT_BYTES_PER_SEC;
    let secs = (60.0 + audio_secs * 1.5).min(300.0);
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
    fn stt_timeout_is_short_for_short_clips() {
        assert_eq!(stt_timeout_for(wav_of_secs(5.0)), Duration::from_secs(67));
        assert_eq!(stt_timeout_for(0), Duration::from_secs(60));
    }

    #[test]
    fn stt_timeout_grows_with_audio_and_is_capped() {
        assert_eq!(stt_timeout_for(wav_of_secs(60.0)), Duration::from_secs(150));
        assert_eq!(
            stt_timeout_for(wav_of_secs(12.0 * 60.0)),
            Duration::from_secs(300)
        );
    }

    #[tokio::test]
    async fn run_stt_times_out_on_unresponsive_server() {
        // 接続は受け付けるが応答を返さないサーバー
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        let client = WhisperClient::new(
            format!("http://{addr}"),
            "whisper-1".into(),
            crate::api::auth::AuthKind::None,
            String::new(),
        );
        let wav = vec![0u8; wav_of_secs(1.0)];
        let err = run_stt_with_limit(&client, &wav, "ja", false, Duration::from_millis(300))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("応答がありませんでした"), "{err}");
    }
}
