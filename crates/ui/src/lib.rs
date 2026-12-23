use std::rc::Rc;

use dominator::{clone, events, html, Dom};
use futures_signals::signal::{Mutable, SignalExt};
use gloo_net::http::Request;
use gloo_timers::future::TimeoutFuture;
use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[derive(Clone, Default, Deserialize)]
struct FleetSnapshot {
    published: u64,
    buffered: u64,
}

struct App {
    snapshot: Mutable<FleetSnapshot>,
    status: Mutable<String>,
}

impl App {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            snapshot: Mutable::new(FleetSnapshot::default()),
            status: Mutable::new("Connected".to_string()),
        })
    }

    fn start_polling(state: Rc<Self>) {
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                match Request::get("/api/fleet").send().await {
                    Ok(resp) => {
                        if let Ok(data) = resp.json::<FleetSnapshot>().await {
                            state.snapshot.set(data);
                            state.status.set("Online".to_string());
                        }
                    }
                    Err(_) => state.status.set("Gateway unreachable".to_string()),
                }
                TimeoutFuture::new(1_000).await;
            }
        });
    }

    fn send_command(state: &Rc<Self>, payload: &'static str) {
        let state = Rc::clone(state);
        wasm_bindgen_futures::spawn_local(async move {
            let request = match Request::post("/api/command")
                .header("Content-Type", "application/json")
                .body(payload)
            {
                Ok(request) => request,
                Err(_) => {
                    state.status.set("Command failed".to_string());
                    return;
                }
            };

            let res = request.send().await;

            match res {
                Ok(r) if r.ok() => state.status.set(format!("Dispatched: {payload}")),
                _ => state.status.set("Command failed".to_string()),
            }
        });
    }

    fn render(state: &Rc<Self>) -> Dom {
        html!("div", {
            .style("font-family", "system-ui, sans-serif")
            .style("max-width", "480px")
            .style("margin", "2rem auto")
            .children(&mut [
                html!("h2", { .text("Verse Edge Fleet Controller") }),
                html!("p", {
                    .text_signal(state.status.signal_cloned().map(|s| format!("Status: {s}")))
                }),
                html!("p", {
                    .text_signal(state.snapshot.signal_cloned().map(|s| {
                        format!("Published: {} | SQLite Buffered: {}", s.published, s.buffered)
                    }))
                }),
                html!("div", {
                    .style("display", "flex")
                    .style("gap", "0.5rem")
                    .children(&mut [
                        Self::action_btn(state, "Charge 25 kW", r#"{"action":"charge","kw":25}"#),
                        Self::action_btn(state, "Discharge 25 kW", r#"{"action":"discharge","kw":25}"#),
                        Self::action_btn(state, "Stop", r#"{"action":"stop"}"#),
                        Self::action_btn(state, "Clear Fault", r#"{"action":"clear_fault"}"#),
                    ])
                }),
            ])
        })
    }

    fn action_btn(state: &Rc<Self>, label: &str, payload: &'static str) -> Dom {
        html!("button", {
            .text(label)
            .event(clone!(state => move |_: events::Click| {
                Self::send_command(&state, payload);
            }))
        })
    }
}

#[wasm_bindgen(start)]
pub fn main_js() {
    let app = App::new();
    App::start_polling(Rc::clone(&app));
    dominator::append_dom(&dominator::body(), App::render(&app));
}
