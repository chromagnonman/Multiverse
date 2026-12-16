pub mod fleet;
pub mod web;

use fleet::TelemetryMetrics;
use std::sync::{Arc, Mutex, atomic::AtomicU64};
use storage::TelemetryStore;
use web::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    metrics_exporter_prometheus::PrometheusBuilder::new()
        .with_http_listener(([0, 0, 0, 0], 9090))
        .install()?;

    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;

    let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel::<fleet::AssetReading>(64);

    let (cmd_tx, _) = tokio::sync::broadcast::channel::<protocol::fsm::Command>(16);

    let fleet_metrics = Arc::new(TelemetryMetrics {
        published: AtomicU64::new(0),
        buffered: AtomicU64::new(0),
    });

    let telemetry_store = match std::env::var("TELEMETRY_DB_PATH") {
        Ok(path) => Arc::new(Mutex::new(TelemetryStore::open(path)?)),
        Err(_) => Arc::new(Mutex::new(TelemetryStore::open_in_memory()?)),
    };

    let asset_workers = (1..=3)
        .map(|asset_id| {
            let read_asset_tx = asset_tx.clone();
            let cmd_rx = cmd_tx.subscribe();
            tokio::spawn(async move {
                TelemetryMetrics::run_asset_worker(asset_id, read_asset_tx, cmd_rx).await
            })
        })
        .collect::<Vec<_>>();

    drop(asset_tx);
    let metrics = Arc::clone(&fleet_metrics);
    let uplink_actor = tokio::spawn(async move {
        metrics
            .run_uplink_actor(&mut asset_rx, telemetry_store)
            .await
    });

    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    let metrics = Arc::clone(&fleet_metrics);
    let app_state = AppState {
        metrics,
        cmd_tx: cmd_tx.clone(),
    };

    axum::serve(listener, web::router(app_state))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("Received ctrl+c signal; terminating process.");
                }
                _ = terminate.recv() => {
                    tracing::info!("Received terminate signal; terminating process.");
                }
            }
        })
        .await?;

    // Closing the command channel asks the asset workers to stop. Awaiting them
    // lets their telemetry senders close before the uplink actor is drained.
    drop(cmd_tx);
    for worker in asset_workers {
        worker.await??;
    }
    uplink_actor.await??;

    Ok(())
}
