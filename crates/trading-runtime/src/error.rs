pub fn concise_error(err: &anyhow::Error) -> String {
    let mut messages = err
        .chain()
        .map(|cause| sanitize_error_message(&cause.to_string()))
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>();
    messages.dedup();
    messages.join(": ")
}

fn sanitize_error_message(message: &str) -> String {
    message
        .split("https://")
        .next()
        .unwrap_or(message)
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string()
}
