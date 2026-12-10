use ac_bar::config::{AcConfig, Config, Kind};
use ac_bar::model::{AcState, Command, ErrorCode, ErrorInfo};
use ac_bar::service::{AcBackend, AcView, KindTag, Service};
use futures_util::future::{join_all, BoxFuture};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Fake {
    fail: bool,
    fail_send: AtomicBool,
    send_delay: Duration,
    get_calls: AtomicUsize,
    state: Mutex<AcState>,
    sent: Mutex<Vec<Command>>,
    /// "start:<cmd>" / "end:<cmd>" per send, to assert non-overlap.
    events: Mutex<Vec<String>>,
}

impl Fake {
    fn build(fail: bool, send_delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            fail,
            fail_send: AtomicBool::new(false),
            send_delay,
            get_calls: AtomicUsize::new(0),
            state: Mutex::new(AcState::default_off()),
            sent: Mutex::new(vec![]),
            events: Mutex::new(vec![]),
        })
    }
    fn ok() -> Arc<Self> {
        Self::build(false, Duration::ZERO)
    }
    fn failing() -> Arc<Self> {
        Self::build(true, Duration::ZERO)
    }
    fn slow(d: Duration) -> Arc<Self> {
        Self::build(false, d)
    }
    fn sent(&self) -> Vec<Command> {
        self.sent.lock().unwrap().clone()
    }
    fn gets(&self) -> usize {
        self.get_calls.load(Ordering::SeqCst)
    }
}

fn unreachable() -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Unreachable,
        detail: None,
    }
}

impl AcBackend for Fake {
    fn get(&self) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(async move {
            self.get_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(unreachable())
            } else {
                Ok(self.state.lock().unwrap().clone())
            }
        })
    }
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<AcState, ErrorInfo>> {
        Box::pin(async move {
            if self.fail {
                return Err(unreachable());
            }
            self.events.lock().unwrap().push(format!("start:{cmd:?}"));
            tokio::time::sleep(self.send_delay).await;
            self.events.lock().unwrap().push(format!("end:{cmd:?}"));
            if self.fail_send.load(Ordering::SeqCst) {
                return Err(unreachable());
            }
            self.sent.lock().unwrap().push(cmd);
            let mut s = self.state.lock().unwrap();
            *s = s.apply(&cmd);
            Ok(s.clone())
        })
    }
}

fn cfg(ids: &[&str]) -> Config {
    Config {
        acs: ids
            .iter()
            .map(|id| AcConfig {
                id: id.to_string(),
                name: format!("name_{id}"),
                kind: Kind::TuyaIr {
                    hub_id: "h".into(),
                    remote_id: "r".into(),
                },
            })
            .collect(),
    }
}

fn service(backends: Vec<(&str, Arc<Fake>)>) -> Service {
    let ids: Vec<&str> = backends.iter().map(|(i, _)| *i).collect();
    let map: HashMap<String, Arc<dyn AcBackend>> = backends
        .into_iter()
        .map(|(i, b)| (i.to_string(), b as Arc<dyn AcBackend>))
        .collect();
    Service::with_backends(cfg(&ids), map).with_debounce(Duration::from_millis(400))
}

#[tokio::test(start_paused = true)]
async fn ten_rapid_temp_commands_send_once_with_last_value() {
    // [RF 2]
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    let calls = (0..10u8).map(|i| {
        let svc = &svc;
        async move {
            tokio::time::sleep(Duration::from_millis(100 * i as u64)).await;
            svc.command("a", Command::SetTemp(20 + i)).await
        }
    });
    let results = join_all(calls).await;
    assert_eq!(fake.sent(), vec![Command::SetTemp(29)]);
    // Superseded calls return the optimistic state, the last returns the driver result.
    assert_eq!(results[9].as_ref().unwrap().temp_c, 29);
    assert!(results.iter().all(|r| r.is_ok()));
    assert_eq!(results[0].as_ref().unwrap().temp_c, 20);
}

#[tokio::test(start_paused = true)]
async fn non_temp_commands_are_not_debounced() {
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    svc.command("a", Command::SetPower(true)).await.unwrap();
    svc.command("a", Command::SetPower(false)).await.unwrap();
    assert_eq!(
        fake.sent(),
        vec![Command::SetPower(true), Command::SetPower(false)]
    );
}

#[tokio::test]
async fn snapshot_isolates_one_failing_ac() {
    let svc = service(vec![
        ("a", Fake::ok()),
        ("b", Fake::failing()),
        ("c", Fake::ok()),
    ]);
    let snap = svc.snapshot().await;
    let ids: Vec<_> = snap.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
    assert!(snap[0].state.is_ok());
    assert_eq!(
        snap[1].state.as_ref().unwrap_err().code,
        ErrorCode::Unreachable
    );
    assert!(snap[2].state.is_ok());
}

#[tokio::test]
async fn unknown_ac_is_an_error() {
    let svc = service(vec![("a", Fake::ok())]);
    let e = svc
        .command("zzz", Command::SetPower(true))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Remote);
    assert_eq!(e.detail.as_deref(), Some("unknown_ac"));
}

#[tokio::test]
async fn missing_secret_maps_to_setup_needed() {
    // [RF 5] Empty mock Keychain: no entry -> typed SetupNeeded, per-AC, single attempt.
    keyring_core::set_default_store(keyring_core::mock::Store::new().unwrap());
    let e = ac_bar::secrets::get(ac_bar::secrets::TUYA_SECRET).unwrap_err();
    assert_eq!(e.code, ErrorCode::SetupNeeded);
    assert_eq!(e.detail.as_deref(), Some("no_entry"));

    let svc = Service::from_config(&cfg(&["a"])).unwrap();
    let snap = svc.snapshot().await;
    assert_eq!(
        snap[0].state.as_ref().unwrap_err().code,
        ErrorCode::SetupNeeded
    );

    ac_bar::secrets::set(ac_bar::secrets::TUYA_SECRET, "s").unwrap();
    assert_eq!(
        ac_bar::secrets::get(ac_bar::secrets::TUYA_SECRET).unwrap(),
        "s"
    );
}

#[test]
fn ac_view_serde_shape() {
    let ok = AcView {
        id: "a".into(),
        name: "A".into(),
        kind: KindTag::TuyaIr,
        state: Ok(AcState::default_off()),
    };
    let v = serde_json::to_value(&ok).unwrap();
    assert_eq!(v["kind"], "tuya_ir");
    assert_eq!(v["state"]["ok"]["temp_c"], 24);
    let err = AcView {
        id: "m".into(),
        name: "M".into(),
        kind: KindTag::Midea,
        state: Err(unreachable()),
    };
    let v = serde_json::to_value(&err).unwrap();
    assert_eq!(v["kind"], "midea");
    assert_eq!(v["state"]["err"]["code"], "unreachable");
}

fn temp(r: &Result<AcState, ErrorInfo>) -> u8 {
    r.as_ref().unwrap().temp_c
}

#[tokio::test(start_paused = true)]
async fn snapshot_during_window_keeps_optimistic_temp() {
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    let (_, snap) = tokio::join!(svc.command("a", Command::SetTemp(20)), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        svc.snapshot().await
    });
    assert_eq!(temp(&snap[0].state), 20);
    assert_eq!(fake.sent(), vec![Command::SetTemp(20)]);
}

#[tokio::test(start_paused = true)]
async fn set_power_during_window_keeps_pending_temp() {
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    let (_, power) = tokio::join!(svc.command("a", Command::SetTemp(20)), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        svc.command("a", Command::SetPower(true)).await
    });
    assert_eq!(temp(&power), 20);
    assert!(power.unwrap().power);
    assert_eq!(
        fake.sent(),
        vec![Command::SetPower(true), Command::SetTemp(20)]
    );
}

#[tokio::test(start_paused = true)]
async fn slow_send_then_new_settemp_do_not_overlap() {
    let fake = Fake::slow(Duration::from_millis(1000));
    let svc = service(vec![("a", fake.clone())]);
    let (first, second) = tokio::join!(svc.command("a", Command::SetTemp(20)), async {
        tokio::time::sleep(Duration::from_millis(600)).await;
        svc.command("a", Command::SetTemp(21)).await
    });
    assert_eq!(
        *fake.events.lock().unwrap(),
        [
            "start:SetTemp(20)",
            "end:SetTemp(20)",
            "start:SetTemp(21)",
            "end:SetTemp(21)"
        ]
    );
    // The first result is overlaid with the newer pending temp; the second is the final one.
    assert_eq!(temp(&first), 21);
    assert_eq!(temp(&second), 21);
    // `last` is the second's result: no re-read needed for the next SetTemp.
    let gets = fake.gets();
    svc.command("a", Command::SetTemp(22)).await.unwrap();
    assert_eq!(fake.gets(), gets);
}

#[tokio::test(start_paused = true)]
async fn failed_final_send_resets_cache_and_clears_pending() {
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    fake.fail_send.store(true, Ordering::SeqCst);
    let r = svc.command("a", Command::SetTemp(20)).await;
    assert_eq!(r.unwrap_err().code, ErrorCode::Unreachable);
    fake.fail_send.store(false, Ordering::SeqCst);
    // Cache was reset: the next SetTemp re-reads the device.
    let gets = fake.gets();
    svc.command("a", Command::SetTemp(22)).await.unwrap();
    assert_eq!(fake.gets(), gets + 1);

    // Pending was cleared: a snapshot shows the device temp, not the failed one.
    let fake = Fake::ok();
    let svc = service(vec![("a", fake.clone())]);
    fake.fail_send.store(true, Ordering::SeqCst);
    svc.command("a", Command::SetTemp(20)).await.unwrap_err();
    let snap = svc.snapshot().await;
    assert_eq!(temp(&snap[0].state), 24);
}

#[tokio::test(start_paused = true)]
async fn dropped_last_caller_still_sends() {
    let fake = Fake::ok();
    let svc = Arc::new(service(vec![("a", fake.clone())]));
    let s2 = svc.clone();
    let caller = tokio::spawn(async move { s2.command("a", Command::SetTemp(20)).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    caller.abort();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(fake.sent(), vec![Command::SetTemp(20)]);
}
