pub mod acp;
pub mod bridge;
pub mod cli;
pub mod cli_stream;
pub mod cli_version;
pub mod local;
mod local_tools;
pub mod prompt;
pub mod registry;
pub mod runner;
pub mod telemetry;

/// Runs `fut` until completion or until `cancel_rx` observes `true`.
/// Uses `watch::Receiver::wait_for` (and checks current value first) so
/// cancellations sent before entering `select!` are never lost.
pub(crate) async fn run_with_watch_cancel<F, T>(
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    fut: F,
) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    if *cancel_rx.borrow() {
        return None;
    }
    tokio::select! {
        biased;
        () = async {
            if cancel_rx.wait_for(|&c| c).await.is_err() {
                std::future::pending::<()>().await;
            }
        } => None,
        res = fut => Some(res),
    }
}
