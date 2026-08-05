use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownReason {
    Interrupt,
    Terminate,
}

pub const fn exit_status_for_reason(reason: ShutdownReason) -> i32 {
    match reason {
        ShutdownReason::Interrupt => 130,
        ShutdownReason::Terminate => 143,
    }
}

#[cfg(unix)]
pub async fn wait_for_shutdown() -> io::Result<ShutdownReason> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            result?;
            Ok(ShutdownReason::Interrupt)
        }
        _ = terminate.recv() => Ok(ShutdownReason::Terminate),
    }
}

#[cfg(not(unix))]
pub async fn wait_for_shutdown() -> io::Result<ShutdownReason> {
    tokio::signal::ctrl_c().await?;
    Ok(ShutdownReason::Interrupt)
}

#[cfg(test)]
mod tests {
    use super::{ShutdownReason, exit_status_for_reason};

    #[test]
    fn interrupt_and_terminate_share_the_shutdown_contract() {
        assert_eq!(exit_status_for_reason(ShutdownReason::Interrupt), 130);
        assert_eq!(exit_status_for_reason(ShutdownReason::Terminate), 143);
    }
}
