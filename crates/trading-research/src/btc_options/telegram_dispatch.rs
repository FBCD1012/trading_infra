use std::{path::PathBuf, time::Duration};

use anyhow::ensure;
use tokio::sync::mpsc;
use trading_infra::{
    storage::jsonl,
    telegram_bot::{TelegramBotClient, TelegramSendOutcome},
};

use super::telegram::TelegramIntentV1;

const QUEUE_CAPACITY: usize = 256;

#[derive(Clone)]
pub struct TelegramDispatcherV1 {
    sender: mpsc::Sender<TelegramIntentV1>,
}

impl TelegramDispatcherV1 {
    pub fn from_environment(output_dir: PathBuf) -> anyhow::Result<Option<Self>> {
        let token = std::env::var("TELEGRAM_BOT_TOKEN").ok();
        let chat_id = std::env::var("TELEGRAM_CHAT_ID").ok();
        match (token, chat_id) {
            (None, None) => Ok(None),
            (Some(_), None) | (None, Some(_)) => anyhow::bail!(
                "Telegram requires both TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID; neither secret is printed"
            ),
            (Some(token), Some(chat_id)) => {
                let client = TelegramBotClient::new(&token, &chat_id)?;
                let (sender, mut receiver) = mpsc::channel::<TelegramIntentV1>(QUEUE_CAPACITY);
                let outbox = output_dir.join("telegram_outbox.v1.jsonl");
                tokio::spawn(async move {
                    while let Some(intent) = receiver.recv().await {
                        let mut delay = Duration::from_secs(1);
                        loop {
                            match client.send_text(&intent.text).await {
                                Ok(TelegramSendOutcome::Delivered) => break,
                                Ok(TelegramSendOutcome::RetryAfter(wait)) => delay = wait,
                                Ok(TelegramSendOutcome::Retryable) => {}
                                Ok(TelegramSendOutcome::Permanent) | Err(_) => {
                                    let _ = jsonl::append_durable(&outbox, &intent);
                                    break;
                                }
                            }
                            tokio::time::sleep(delay.min(Duration::from_secs(60))).await;
                            delay = delay.saturating_mul(2).min(Duration::from_secs(60));
                        }
                    }
                });
                Ok(Some(Self { sender }))
            }
        }
    }

    pub fn submit(&self, intent: TelegramIntentV1) -> bool {
        self.sender.try_send(intent).is_ok()
    }

    pub fn validate_queue_capacity(capacity: usize) -> anyhow::Result<()> {
        ensure!(capacity > 0, "Telegram queue capacity must be positive");
        Ok(())
    }
}
