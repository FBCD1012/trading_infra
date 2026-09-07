use std::time::Duration;

use anyhow::{Context, ensure};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};

pub const DEFAULT_TELEGRAM_BOT_API: &str = "https://api.telegram.org";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelegramSendOutcome {
    Delivered,
    RetryAfter(Duration),
    Retryable,
    Permanent,
}

#[derive(Clone)]
pub struct TelegramBotClient {
    client: Client,
    token: String,
    chat_id: String,
    base_url: String,
}

#[derive(Serialize)]
struct SendMessageRequest<'a> {
    chat_id: &'a str,
    text: &'a str,
    disable_web_page_preview: bool,
}

#[derive(Deserialize)]
struct TelegramErrorResponse {
    parameters: Option<TelegramErrorParameters>,
}

#[derive(Deserialize)]
struct TelegramErrorParameters {
    retry_after: Option<u64>,
}

impl TelegramBotClient {
    pub fn new(token: &str, chat_id: &str) -> anyhow::Result<Self> {
        Self::new_for_base_url(token, chat_id, DEFAULT_TELEGRAM_BOT_API)
    }

    pub fn new_for_base_url(token: &str, chat_id: &str, base_url: &str) -> anyhow::Result<Self> {
        ensure!(!token.trim().is_empty(), "Telegram bot token is empty");
        ensure!(!chat_id.trim().is_empty(), "Telegram chat ID is empty");
        ensure!(
            base_url.starts_with("http://") || base_url.starts_with("https://"),
            "invalid Telegram API base URL"
        );
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .context("failed to build Telegram HTTP client")?,
            token: token.into(),
            chat_id: chat_id.into(),
            base_url: base_url.trim_end_matches('/').into(),
        })
    }

    pub async fn send_text(&self, text: &str) -> anyhow::Result<TelegramSendOutcome> {
        ensure!(!text.trim().is_empty(), "Telegram message is empty");
        ensure!(text.len() <= 4_096, "Telegram message exceeds 4096 bytes");
        let url = format!("{}/bot{}/sendMessage", self.base_url, self.token);
        let response = self
            .client
            .post(&url)
            .json(&SendMessageRequest {
                chat_id: &self.chat_id,
                text,
                disable_web_page_preview: true,
            })
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) if error.is_timeout() || error.is_connect() => {
                return Ok(TelegramSendOutcome::Retryable);
            }
            Err(error) => {
                return Err(anyhow::anyhow!(Self::redact(
                    &error.to_string(),
                    &self.token
                )));
            }
        };
        if response.status().is_success() {
            return Ok(TelegramSendOutcome::Delivered);
        }
        let status = response.status();
        let header_wait = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let body = response.text().await.unwrap_or_default();
        let body_wait = serde_json::from_str::<TelegramErrorResponse>(&body)
            .ok()
            .and_then(|row| row.parameters)
            .and_then(|row| row.retry_after);
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Ok(TelegramSendOutcome::RetryAfter(Duration::from_secs(
                body_wait.or(header_wait).unwrap_or(1).max(1),
            )));
        }
        if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT {
            return Ok(TelegramSendOutcome::Retryable);
        }
        Ok(TelegramSendOutcome::Permanent)
    }

    pub fn redact(value: &str, token: &str) -> String {
        value.replace(token, "[REDACTED]")
    }
}
