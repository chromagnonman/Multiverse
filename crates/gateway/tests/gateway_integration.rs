use std::{
    error::Error,
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use storage::TelemetryStore;

struct TestDatabase(PathBuf);

impl TestDatabase {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self(std::env::temp_dir().join(format!(
            "multiverse-gateway-integration-{}-{nonce}.db",
            std::process::id()
        )))
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(format!("{}-wal", self.0.display()));
        let _ = fs::remove_file(format!("{}-shm", self.0.display()));
    }
}

struct GatewayProcess(Child);

impl Drop for GatewayProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http_request(
    address: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> std::io::Result<(u16, String)> {
    let body = body.unwrap_or("");
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(200))?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    )?;
    if !body.is_empty() {
        write!(stream, "Content-Type: application/json\r\n")?;
    }
    write!(stream, "\r\n{body}")?;

    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("HTTP response has no header terminator"))?;
    let status = headers
        .lines()
        .next()
        .and_then(|status| status.split_whitespace().nth(1))
        .ok_or_else(|| std::io::Error::other("HTTP response has no status code"))?
        .parse()
        .map_err(|error| std::io::Error::other(format!("invalid HTTP status: {error}")))?;

    Ok((status, body.to_owned()))
}

fn wait_for_gateway(
    child: &mut Child,
    api_address: SocketAddr,
    metrics_address: SocketAddr,
) -> Result<(), Box<dyn Error>> {
    for _ in 0..40 {
        if let Some(status) = child.try_wait()? {
            return Err(format!("gateway exited before becoming ready: {status}").into());
        }

        let api_ready = http_request(api_address, "GET", "/api/fleet", None)
            .is_ok_and(|(status, _)| status == 200);
        let metrics_ready = http_request(metrics_address, "GET", "/metrics", None)
            .is_ok_and(|(status, _)| status == 200);
        if api_ready && metrics_ready {
            return Ok(());
        }

        thread::sleep(Duration::from_millis(250));
    }

    Err("gateway did not become ready within 10 seconds".into())
}

#[test]
fn integration_gateway_api_commands_metrics_and_buffered_telemetry_work_end_to_end()
-> Result<(), Box<dyn Error>> {
    let database = TestDatabase::new();
    let mut child = GatewayProcess(
        Command::new(env!("CARGO_BIN_EXE_gateway"))
            .env("TELEMETRY_DB_PATH", &database.0)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let api_address = SocketAddr::from(([127, 0, 0, 1], 8080));
    let metrics_address = SocketAddr::from(([127, 0, 0, 1], 9090));

    wait_for_gateway(&mut child.0, api_address, metrics_address)?;

    let (status, snapshot) = http_request(api_address, "GET", "/api/fleet", None)?;
    assert_eq!(status, 200);
    let snapshot: serde_json::Value = serde_json::from_str(&snapshot)?;
    assert!(
        snapshot["published"].is_u64(),
        "invalid fleet snapshot: {snapshot}"
    );
    assert!(
        snapshot["buffered"].is_u64(),
        "invalid fleet snapshot: {snapshot}"
    );

    for (action, command) in [
        ("charge", r#"{"action":"charge","kw":25}"#),
        ("discharge", r#"{"action":"discharge","kw":25}"#),
        ("stop", r#"{"action":"stop"}"#),
        ("clear_fault", r#"{"action":"clear_fault"}"#),
    ] {
        let (status, _) = http_request(api_address, "POST", "/api/command", Some(command))?;
        assert_eq!(status, 202, "gateway did not accept the {action} command");
    }

    let mut command_metrics = String::new();
    for _ in 0..20 {
        let (status, metrics) = http_request(metrics_address, "GET", "/metrics", None)?;
        assert_eq!(status, 200);
        command_metrics = metrics;
        let all_commands_dispatched =
            ["charge", "discharge", "stop", "clear_fault"]
                .iter()
                .all(|action| {
                    command_metrics.contains(&format!(
                        "gateway_commands_dispatched_total{{action=\"{action}\"}} 1"
                    ))
                });
        if all_commands_dispatched {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    for action in ["charge", "discharge", "stop", "clear_fault"] {
        assert!(
            command_metrics.contains(&format!(
                "gateway_commands_dispatched_total{{action=\"{action}\"}} 1"
            )),
            "missing dispatched command metric for {action}"
        );
    }

    let store = TelemetryStore::open(&database.0)?;
    let mut buffered_frames = Vec::new();
    for _ in 0..40 {
        if store.pending_count()? > 0 {
            buffered_frames = store.peek_batch(10)?;
            if !buffered_frames.is_empty() {
                break;
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    assert!(
        !buffered_frames.is_empty(),
        "gateway did not buffer telemetry during the offline uplink cycle"
    );

    let (status, metrics) = http_request(metrics_address, "GET", "/metrics", None)?;
    assert_eq!(status, 200);
    assert!(metrics.contains("asset_read_duration_count "));

    drop(child);
    Ok(())
}
