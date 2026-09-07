use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

use trading_infra::telegram_bot::{TelegramBotClient, TelegramSendOutcome};

fn one_response(status: &str, headers: &str, body: &str) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let headers = headers.to_owned();
    let body = body.to_owned();
    let handle = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut bytes = [0_u8; 8192];
        let count = socket.read(&mut bytes).unwrap();
        let request = String::from_utf8_lossy(&bytes[..count]).into_owned();
        write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        )
        .unwrap();
        request
    });
    (base, handle)
}

#[tokio::test]
async fn sends_plain_text_to_chat_without_exposing_token() {
    let (base, server) = one_response("200 OK", "", r#"{"ok":true,"result":{"message_id":1}}"#);
    let client =
        TelegramBotClient::new_for_base_url("very-secret-token", "-100123", &base).unwrap();

    assert_eq!(
        client.send_text("line one\nline two").await.unwrap(),
        TelegramSendOutcome::Delivered
    );
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /botvery-secret-token/sendMessage HTTP/1.1"));
    assert!(request.contains("\"chat_id\":\"-100123\""));
    assert!(request.contains("\"disable_web_page_preview\":true"));
    assert!(request.contains("line one\\nline two"));
}

#[tokio::test]
async fn extracts_retry_after_from_telegram_rate_limit() {
    let (base, server) = one_response(
        "429 Too Many Requests",
        "Retry-After: 17\r\n",
        r#"{"ok":false,"error_code":429,"parameters":{"retry_after":12}}"#,
    );
    let client =
        TelegramBotClient::new_for_base_url("very-secret-token", "-100123", &base).unwrap();

    assert_eq!(
        client.send_text("hello").await.unwrap(),
        TelegramSendOutcome::RetryAfter(std::time::Duration::from_secs(12))
    );
    let _ = server.join().unwrap();
}

#[test]
fn redacts_bot_tokens_in_errors() {
    assert_eq!(
        TelegramBotClient::redact(
            "POST https://api.telegram.org/bot123456:abcdef/sendMessage failed",
            "123456:abcdef"
        ),
        "POST https://api.telegram.org/bot[REDACTED]/sendMessage failed"
    );
}
