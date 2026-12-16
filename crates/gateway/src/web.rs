use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};

use protocol::fsm::Command;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;
use tower_http::services::ServeDir;

use crate::fleet::TelemetryMetrics;

#[derive(Clone)]
pub struct AppState {
    pub metrics: Arc<TelemetryMetrics>,
    pub cmd_tx: broadcast::Sender<Command>,
}

#[derive(Serialize)]
pub struct FleetSnapshot {
    published: u64,
    buffered: u64,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CommandRequest {
    Charge { kw: u16 },
    Discharge { kw: u16 },
    Stop,
    ClearFault,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/fleet", get(get_fleet))
        .route("/api/command", post(post_command))
        .fallback_service(ServeDir::new("crates/ui/dist"))
        .with_state(state)
}

async fn get_fleet(State(state): State<AppState>) -> Json<FleetSnapshot> {
    Json(FleetSnapshot {
        published: state.metrics.published.load(Ordering::Relaxed),
        buffered: state.metrics.buffered.load(Ordering::Relaxed),
    })
}

async fn post_command(
    State(state): State<AppState>,
    Json(req): Json<CommandRequest>,
) -> StatusCode {
    let (action_label, cmd) = match req {
        CommandRequest::Charge { kw } => ("charge", Command::SetCharge { kw }),
        CommandRequest::Discharge { kw } => ("discharge", Command::SetDischarge { kw }),
        CommandRequest::Stop => ("stop", Command::Stop),
        CommandRequest::ClearFault => ("clear_fault", Command::ClearFault),
    };

    match state.cmd_tx.send(cmd) {
        Ok(_) => {
            metrics::counter!("gateway_commands_dispatched_total", "action" => action_label)
                .increment(1);
            StatusCode::ACCEPTED
        }
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}
