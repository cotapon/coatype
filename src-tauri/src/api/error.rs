use thiserror::Error;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("api returned {status}: {body}")]
    Status { status: u16, body: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// ユーザーに見せるためのエラー。
///
/// `short` は録音オーバーレイ (220px 幅) に収まる短い要約、`detail` は設定画面や
/// ログに出す「何が起きて、どうすればよいか」まで含めた説明。
/// Display は `detail` を返すので、従来どおり `e.to_string()` でも詳細が得られる。
#[derive(Debug, Error)]
#[error("{detail}")]
pub struct UserFacingError {
    pub short: String,
    pub detail: String,
}

impl UserFacingError {
    pub fn new(short: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            short: short.into(),
            detail: detail.into(),
        }
    }

    /// 再試行しても STT サーバーが応答しなかった。
    pub fn stt_timeout_after_retry(secs: u64) -> Self {
        Self::new(
            "STT が応答しません",
            format!(
                "STT サーバーから応答がありませんでした (再試行しましたが {secs} 秒待っても応答なし)。\
                 サーバーが混雑・停止している可能性があります。エンドポイント URL とサーバーの状態を確認してください"
            ),
        )
    }

    /// 直前から STT サーバーが応答しておらず、今回も応答が無かった (再試行は省略)。
    pub fn stt_still_unresponsive(secs: u64) -> Self {
        Self::new(
            "STT が応答しません",
            format!(
                "STT サーバーが直前から応答していないため、{secs} 秒で打ち切りました \
                 (再試行は省略しました)。サーバーが混雑・停止している可能性があります。\
                 しばらく待つか、設定画面の「録音テスト」で復旧を確認してください"
            ),
        )
    }

    /// STT 呼び出しのタイムアウト (サーバーが応答しない)。
    pub fn stt_timeout(secs: u64) -> Self {
        Self::new(
            "STT が応答しません",
            format!(
                "STT サーバーから {secs} 秒以内に応答がありませんでした。\
                 エンドポイント URL とサーバーの状態を確認してください"
            ),
        )
    }
}

/// エラー本文はサーバーによっては HTML 全体などになるため、表示用に短く切る。
fn excerpt(body: &str) -> String {
    let one_line = body.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX: usize = 160;
    if one_line.chars().count() > MAX {
        format!("{}…", one_line.chars().take(MAX).collect::<String>())
    } else {
        one_line
    }
}

impl From<&ApiError> for UserFacingError {
    fn from(e: &ApiError) -> Self {
        match e {
            ApiError::Status { status, body } => {
                let body = excerpt(body);
                let with_body = |msg: String| {
                    if body.is_empty() {
                        msg
                    } else {
                        format!("{msg}\nサーバーの応答: {body}")
                    }
                };
                match *status {
                    401 | 403 => Self::new(
                        "API キーが無効です",
                        with_body(format!(
                            "STT サーバーで認証に失敗しました ({status})。\
                             「API キー」タブでキーを確認し、「モデル」タブの認証方式も確認してください"
                        )),
                    ),
                    404 => Self::new(
                        "URL が見つかりません",
                        with_body(
                            "STT のエンドポイントが見つかりません (404)。\
                             「モデル」タブのエンドポイント URL を確認してください \
                             (末尾に /v1 を含めないでください)"
                                .to_string(),
                        ),
                    ),
                    413 => Self::new(
                        "音声が長すぎます",
                        with_body(
                            "音声ファイルが STT サーバーの上限サイズを超えました (413)。\
                             録音を短くしてください"
                                .to_string(),
                        ),
                    ),
                    429 => Self::new(
                        "利用上限に達しました",
                        with_body(
                            "STT サーバーの利用上限・レート制限に達しました (429)。\
                             しばらく待ってから再度お試しください"
                                .to_string(),
                        ),
                    ),
                    400 | 422 => Self::new(
                        format!("リクエストエラー {status}"),
                        with_body(format!(
                            "STT サーバーがリクエストを受け付けませんでした ({status})。\
                             「モデル」タブのモデル名を確認してください"
                        )),
                    ),
                    s if s >= 500 => Self::new(
                        format!("サーバーエラー {s}"),
                        with_body(format!(
                            "STT サーバーでエラーが発生しました ({s})。\
                             時間をおいて再度お試しください"
                        )),
                    ),
                    s => Self::new(
                        format!("STT エラー {s}"),
                        with_body(format!("STT サーバーがエラーを返しました ({s})")),
                    ),
                }
            }
            ApiError::Network(re) => {
                if re.is_timeout() {
                    Self::new(
                        "STT が応答しません",
                        format!(
                            "STT サーバーへの通信がタイムアウトしました。\
                             エンドポイント URL とネットワークを確認してください ({re})"
                        ),
                    )
                } else if re.is_connect() {
                    Self::new(
                        "接続できません",
                        format!(
                            "STT サーバーに接続できませんでした。\
                             エンドポイント URL・ネットワーク・VPN を確認してください ({re})"
                        ),
                    )
                } else if re.is_decode() {
                    Self::new(
                        "応答を解釈できません",
                        format!(
                            "STT サーバーの応答を解釈できませんでした。\
                             OpenAI 互換の /v1/audio/transcriptions エンドポイントか確認してください ({re})"
                        ),
                    )
                } else {
                    Self::new(
                        "通信エラー",
                        format!("STT サーバーとの通信に失敗しました ({re})"),
                    )
                }
            }
            ApiError::Io(io) => {
                Self::new("通信エラー", format!("通信中にエラーが発生しました ({io})"))
            }
        }
    }
}

/// 任意のエラーからオーバーレイ用の短い要約を得る。
pub fn short_message(e: &anyhow::Error) -> String {
    if let Some(u) = e.downcast_ref::<UserFacingError>() {
        return u.short.clone();
    }
    if let Some(api) = e.downcast_ref::<ApiError>() {
        return UserFacingError::from(api).short;
    }
    "エラーが発生しました".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(code: u16, body: &str) -> UserFacingError {
        UserFacingError::from(&ApiError::Status {
            status: code,
            body: body.into(),
        })
    }

    #[test]
    fn unauthorized_points_to_api_key() {
        let u = status(401, r#"{"error":"invalid key"}"#);
        assert_eq!(u.short, "API キーが無効です");
        assert!(u.detail.contains("API キー"));
        assert!(u.detail.contains("invalid key"));
    }

    #[test]
    fn server_error_and_bad_request_include_status() {
        assert_eq!(status(503, "").short, "サーバーエラー 503");
        assert_eq!(status(400, "bad").short, "リクエストエラー 400");
    }

    #[test]
    fn short_messages_fit_overlay() {
        // オーバーレイ (220px, 13px) に収まる文字数
        for code in [400, 401, 403, 404, 413, 422, 429, 500, 502, 418] {
            let s = status(code, "x").short;
            assert!(s.chars().count() <= 12, "{code}: {s}");
        }
        assert!(UserFacingError::stt_timeout(60).short.chars().count() <= 12);
    }

    #[test]
    fn long_body_is_truncated() {
        let u = status(500, &"<html>".repeat(200));
        assert!(u.detail.chars().count() < 300, "{}", u.detail);
    }

    #[test]
    fn short_message_falls_back_for_unknown_errors() {
        let e = anyhow::anyhow!("something");
        assert_eq!(short_message(&e), "エラーが発生しました");
        let e: anyhow::Error = UserFacingError::stt_timeout(10).into();
        assert_eq!(short_message(&e), "STT が応答しません");
    }
}
