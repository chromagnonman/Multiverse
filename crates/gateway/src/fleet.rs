use driver_ffi::HardwareDriver;
use metrics::{Unit, describe_histogram, histogram};
use protocol::{
    TelemetryFrame,
    fsm::{AssetState, BatteryController, Command},
};
use std::future::Future;
use std::sync::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use storage::TelemetryStore;

#[derive(Debug)]
pub struct AssetReading {
    pub asset_id: u8,
    pub frame: TelemetryFrame,
    pub asset_state: AssetState,
    pub recorded_at: i64,
    pub online: bool,
}

#[derive(Debug)]
pub struct TelemetryMetrics {
    pub published: AtomicU64,
    pub buffered: AtomicU64,
}

impl TelemetryMetrics {
    pub fn from_store(telemetry_store: &TelemetryStore) -> anyhow::Result<Self> {
        let buffered = u64::try_from(telemetry_store.pending_count()?)?;
        Ok(Self {
            published: AtomicU64::new(0),
            buffered: AtomicU64::new(buffered),
        })
    }

    pub async fn run_asset_worker(
        asset_id: u8,
        read_asset_tx: tokio::sync::mpsc::Sender<AssetReading>,
        mut cmd_rx: tokio::sync::broadcast::Receiver<Command>,
    ) -> anyhow::Result<()> {
        let hw_driver = Arc::new(Mutex::new(HardwareDriver::new(asset_id, 80)?));
        let mut battery_controller = BatteryController::new(100, 80);

        let mut interval = tokio::time::interval(Duration::from_millis(500));
        let mut tick_count = 0_u64;

        describe_histogram!(
            "asset_read_duration",
            Unit::Seconds,
            "Asset reading duration"
        );

        loop {
            tokio::select! {
                command = cmd_rx.recv() => {
                    match command {
                        Ok(cmd) => {
                            match battery_controller.apply_command(cmd) {
                                Ok(AssetState::Charging { target_kw }) => {
                                    set_hardware_target(Arc::clone(&hw_driver), i32::from(target_kw)).await;
                                }
                                Ok(AssetState::Discharging { target_kw }) => {
                                    set_hardware_target(Arc::clone(&hw_driver), -i32::from(target_kw)).await;
                                }
                                Ok(AssetState::Idle | AssetState::Faulted { .. }) => {
                                    set_hardware_target(Arc::clone(&hw_driver), 0).await;
                                }
                                Err(error) => tracing::warn!(%error, "Rejected battery command"),
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::warn!(skipped, "Command receiver lagged");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                // Read the telemetry frame every 500 milliseconds
                _ = interval.tick() => {
                    tick_count += 1;
                    let uplink_online = tick_count % 10 < 5;

                    let read_started = Instant::now();
                    let telemetry_result = tokio::time::timeout(
                        Duration::from_millis(200),
                        read_telemetry(Arc::clone(&hw_driver)),
                    ).await;
                    histogram!("asset_read_duration")
                        .record(read_started.elapsed().as_secs_f64());

                    let frame = match telemetry_result {
                        Ok(Ok(frame)) => frame,
                        Ok(Err(error)) => {
                            tracing::error!(%error, "Failed to read telemetry");
                            continue;
                        }
                        Err(_) => {
                            tracing::warn!("Timed out reading telemetry");
                            continue;
                        }
                    };

                    let previous_state = battery_controller.state();
                    let asset_state = battery_controller.on_telemetry(&frame);
                    let was_active = matches!(
                        previous_state,
                        AssetState::Charging { .. } | AssetState::Discharging { .. }
                    );
                    if matches!(asset_state, AssetState::Faulted { .. })
                        || (was_active && matches!(asset_state, AssetState::Idle))
                    {
                        set_hardware_target(Arc::clone(&hw_driver), 0).await;
                    }
                    tracing::info!("Sending asset reading: {asset_state:?}");

                    let asset_read = AssetReading {
                        asset_id: frame.asset_id,
                        frame,
                        asset_state,
                        recorded_at: unix_timestamp(),
                        online: uplink_online,
                    };

                    if read_asset_tx.send(asset_read).await.is_err() {
                        tracing::warn!("Uplink actor has stopped receiving asset readings");
                    }
                }
            }
        }

        Ok(())
    }

    pub async fn run_uplink_actor(
        &self,
        asset_rcv: &mut tokio::sync::mpsc::Receiver<AssetReading>,
        telemetry_store: Arc<Mutex<TelemetryStore>>,
    ) -> anyhow::Result<()> {
        while let Some(asset) = asset_rcv.recv().await {
            // Attempt to publish
            if publish_to_cloud(&asset.frame, asset.online).await.is_ok() {
                // Increment published metric
                self.published.fetch_add(1, Ordering::Relaxed);
                metrics::counter!("telemetry_published_total").increment(1);

                // Peek batch
                let store = Arc::clone(&telemetry_store);
                let batch = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let store = store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Telemetry store mutex poisoned"))?;
                    Ok(store.peek_batch(10)?)
                })
                .await??;

                let ack_ids = publish_buffered_batch(&batch, |frame| async move {
                    publish_to_cloud(&frame, true).await
                })
                .await;

                let acked = if ack_ids.is_empty() {
                    0
                } else {
                    let store = Arc::clone(&telemetry_store);
                    tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                        let mut store = store
                            .lock()
                            .map_err(|_| anyhow::anyhow!("Telemetry store mutex poisoned"))?;
                        Ok(store.ack_batch(&ack_ids)?)
                    })
                    .await??
                };
                self.buffered.fetch_sub(acked as u64, Ordering::Relaxed);
            } else {
                let store = Arc::clone(&telemetry_store);
                tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let store = store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Telemetry store mutex poisoned"))?;
                    Ok(store.enqueue(asset.recorded_at, &asset.frame)?)
                })
                .await??;
                self.buffered.fetch_add(1, Ordering::Relaxed);
            }
        }

        Ok(())
    }
}

async fn set_hardware_target(hw_driver: Arc<Mutex<HardwareDriver>>, target_kw: i32) {
    match tokio::task::spawn_blocking(move || {
        let mut driver = hw_driver
            .lock()
            .map_err(|_| anyhow::anyhow!("Hardware driver corrupted!"))?;
        driver.set_target_kw(target_kw)?;
        Ok::<(), anyhow::Error>(())
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "Failed to update hardware target"),
        Err(error) => tracing::warn!(%error, "Hardware target task failed"),
    }
}

async fn publish_buffered_batch<F, Fut>(batch: &[(i64, TelemetryFrame)], mut publish: F) -> Vec<i64>
where
    F: FnMut(TelemetryFrame) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let mut ack_ids = Vec::with_capacity(batch.len());
    for (id, frame) in batch {
        if let Err(error) = publish(*frame).await {
            tracing::warn!(%error, "Failed to publish buffered telemetry batch");
            break;
        }
        ack_ids.push(*id);
    }
    ack_ids
}

async fn publish_to_cloud(_frame: &TelemetryFrame, online: bool) -> anyhow::Result<()> {
    if !online {
        return Err(anyhow::anyhow!("Uplink offline"));
    }

    tokio::time::sleep(Duration::from_millis(20)).await;
    Ok(())
}

async fn read_telemetry(hw_driver: Arc<Mutex<HardwareDriver>>) -> anyhow::Result<TelemetryFrame> {
    tokio::task::spawn_blocking(move || {
        let mut driver = hw_driver
            .lock()
            .map_err(|_| anyhow::anyhow!("Hardware driver corrupted!"))?;
        Ok(driver.read_telemetry()?)
    })
    .await?
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod integration_tests {
    use super::{AssetReading, TelemetryMetrics};
    use protocol::{
        TelemetryFrame,
        fsm::{AssetState, Command},
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    };
    use storage::TelemetryStore;
    use tokio::time::{Duration, sleep, timeout};

    #[tokio::test]
    async fn charge_command_updates_hardware_telemetry() -> anyhow::Result<()> {
        let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel(8);
        let (cmd_tx, _) = tokio::sync::broadcast::channel(4);
        let worker = tokio::spawn(TelemetryMetrics::run_asset_worker(
            1,
            asset_tx,
            cmd_tx.subscribe(),
        ));

        cmd_tx.send(Command::SetCharge { kw: 25 })?;
        timeout(Duration::from_secs(3), async {
            loop {
                let reading = asset_rx.recv().await.expect("worker remains active");
                if reading.frame.current_ma == 5_000 && reading.frame.temp_deci_c == 252 {
                    break;
                }
            }
        })
        .await?;

        drop(cmd_tx);
        worker.await??;
        Ok(())
    }

    #[tokio::test]
    async fn discharge_command_sets_negative_hardware_current() -> anyhow::Result<()> {
        let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel(8);
        let (cmd_tx, _) = tokio::sync::broadcast::channel(4);
        let worker = tokio::spawn(TelemetryMetrics::run_asset_worker(
            1,
            asset_tx,
            cmd_tx.subscribe(),
        ));

        cmd_tx.send(Command::SetDischarge { kw: 25 })?;
        timeout(Duration::from_secs(3), async {
            loop {
                let reading = asset_rx.recv().await.expect("worker remains active");
                if reading.frame.current_ma == -5_000 && reading.frame.temp_deci_c == 252 {
                    break;
                }
            }
        })
        .await?;

        drop(cmd_tx);
        worker.await??;
        Ok(())
    }

    #[tokio::test]
    async fn stop_command_resets_hardware_current() -> anyhow::Result<()> {
        let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel(8);
        let (cmd_tx, _) = tokio::sync::broadcast::channel(4);
        let worker = tokio::spawn(TelemetryMetrics::run_asset_worker(
            1,
            asset_tx,
            cmd_tx.subscribe(),
        ));

        cmd_tx.send(Command::SetCharge { kw: 25 })?;
        timeout(Duration::from_secs(3), async {
            loop {
                let reading = asset_rx.recv().await.expect("worker remains active");
                if reading.frame.current_ma == 5_000 {
                    break;
                }
            }
        })
        .await?;

        cmd_tx.send(Command::Stop)?;
        timeout(Duration::from_secs(3), async {
            loop {
                let reading = asset_rx.recv().await.expect("worker remains active");
                if reading.frame.current_ma == 0 {
                    break;
                }
            }
        })
        .await?;

        drop(cmd_tx);
        worker.await??;
        Ok(())
    }

    #[tokio::test]
    async fn buffered_batch_acknowledges_only_successfully_published_prefix() {
        let frame = TelemetryFrame {
            asset_id: 1,
            voltage_mv: 48_000,
            current_ma: 1_000,
            temp_deci_c: 250,
            soc_percent: 50,
        };
        let batch = (1..=5)
            .map(|id| {
                (
                    id,
                    TelemetryFrame {
                        asset_id: id as u8,
                        ..frame
                    },
                )
            })
            .collect::<Vec<_>>();
        let ack_ids = super::publish_buffered_batch(&batch, |frame| async move {
            if frame.asset_id == 4 {
                anyhow::bail!("simulated cloud failure");
            }
            Ok(())
        })
        .await;

        assert_eq!(ack_ids, vec![1, 2, 3]);
    }

    #[tokio::test]
    async fn uplink_publishes_and_acknowledges_buffered_batch() -> anyhow::Result<()> {
        let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel(1);
        let store = TelemetryStore::open_in_memory()?;
        let frame = TelemetryFrame {
            asset_id: 1,
            voltage_mv: 48_000,
            current_ma: 1_000,
            temp_deci_c: 250,
            soc_percent: 50,
        };
        {
            for recorded_at in 1..=3 {
                store.enqueue(recorded_at, &frame)?;
            }
        }
        let metrics = Arc::new(TelemetryMetrics::from_store(&store)?);
        let store = Arc::new(Mutex::new(store));

        asset_tx
            .send(AssetReading {
                asset_id: 1,
                frame,
                asset_state: AssetState::Idle,
                recorded_at: 4,
                online: true,
            })
            .await?;
        drop(asset_tx);

        metrics
            .run_uplink_actor(&mut asset_rx, Arc::clone(&store))
            .await?;

        assert_eq!(store.lock().unwrap().pending_count()?, 0);
        assert_eq!(metrics.buffered.load(Ordering::Relaxed), 0);
        assert_eq!(metrics.published.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[tokio::test]
    async fn asset_workers_buffer_offline_telemetry_and_uplink_drains_it() -> anyhow::Result<()> {
        let (asset_tx, mut asset_rx) = tokio::sync::mpsc::channel(64);
        let (cmd_tx, _) = tokio::sync::broadcast::channel(16);
        let metrics = Arc::new(TelemetryMetrics {
            published: AtomicU64::new(0),
            buffered: AtomicU64::new(0),
        });
        let store = Arc::new(Mutex::new(TelemetryStore::open_in_memory()?));

        let mut workers = Vec::new();
        for asset_id in 1..=2 {
            let tx = asset_tx.clone();
            let commands = cmd_tx.subscribe();
            workers.push(tokio::spawn(async move {
                TelemetryMetrics::run_asset_worker(asset_id, tx, commands).await
            }));
        }
        drop(asset_tx);

        let actor_metrics = Arc::clone(&metrics);
        let actor_store = Arc::clone(&store);
        let actor = tokio::spawn(async move {
            actor_metrics
                .run_uplink_actor(&mut asset_rx, actor_store)
                .await
        });

        cmd_tx.send(Command::SetCharge { kw: 25 })?;

        timeout(Duration::from_secs(8), async {
            loop {
                if metrics.buffered.load(Ordering::Relaxed) > 0 {
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        assert!(store.lock().unwrap().pending_count()? > 0);

        timeout(Duration::from_secs(8), async {
            loop {
                if metrics.buffered.load(Ordering::Relaxed) == 0
                    && metrics.published.load(Ordering::Relaxed) > 0
                {
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;

        drop(cmd_tx);
        for worker in workers {
            worker.await??;
        }
        actor.await??;

        assert_eq!(store.lock().unwrap().pending_count()?, 0);
        assert_eq!(metrics.buffered.load(Ordering::Relaxed), 0);
        Ok(())
    }
}
