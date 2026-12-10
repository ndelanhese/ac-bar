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
    get_delay: Duration,
    /// get/send currently running on this AC; `overlapped` latches if it ever exceeds 1.
    in_flight: AtomicUsize,
    overlapped: AtomicBool,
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
            get_delay: Duration::ZERO,
            in_flight: AtomicUsize::new(0),
            overlapped: AtomicBool::new(false),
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
    fn slow_io(get: Duration, send: Duration) -> Arc<Self> {
        let mut f = Self::build(false, send);
        Arc::get_mut(&mut f).unwrap().get_delay = get;
        f
    }
    fn enter(&self) {
        if self.in_flight.fetch_add(1, Ordering::SeqCst) > 0 {
            self.overlapped.store(true, Ordering::SeqCst);
        }
    }
    fn leave(&self) {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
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
            self.enter();
            tokio::time::sleep(self.get_delay).await;
            self.leave();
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
            self.enter();
            tokio::time::sleep(self.send_delay).await;
            self.leave();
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
        ..Default::default()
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

    // Hermetic: state.json in a temp dir, never the real ~/.config/ac-bar.
    let dir = tempfile::tempdir().unwrap();
    let keys = ac_bar::secrets::Snapshot::read();
    let svc =
        Service::from_parts(&cfg(&["a"]), &keys, &dir.path().join("state.json"), None).unwrap();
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

// [RF 1] A slow AC must never hold up another AC.
#[tokio::test(start_paused = true)]
async fn slow_get_on_one_ac_does_not_block_command_on_another() {
    let a = Fake::slow_io(Duration::from_secs(3), Duration::ZERO);
    let b = Fake::ok();
    let svc = Arc::new(service(vec![("a", a.clone()), ("b", b.clone())]));
    let snap = tokio::spawn({
        let svc = svc.clone();
        async move { svc.snapshot().await }
    });
    tokio::task::yield_now().await; // let the snapshot start A's 3 s get
    let t0 = tokio::time::Instant::now();
    svc.command("b", Command::SetPower(true)).await.unwrap();
    assert!(
        t0.elapsed() < Duration::from_millis(100),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(b.sent(), vec![Command::SetPower(true)]);
    snap.await.unwrap();
}

// [RF 1] Midea accepts one local connection: get and send on one AC are serialized.
#[tokio::test(start_paused = true)]
async fn get_and_send_on_same_ac_never_overlap() {
    let a = Fake::slow_io(Duration::from_secs(1), Duration::from_secs(1));
    let svc = service(vec![("a", a.clone())]);
    let (views, sent) = tokio::join!(svc.snapshot(), svc.command("a", Command::SetPower(true)));
    assert!(views[0].state.is_ok());
    sent.unwrap();
    // cache-miss get inside a SetTemp, racing another snapshot
    let (_, t) = tokio::join!(svc.snapshot(), svc.command("a", Command::SetTemp(20)));
    t.unwrap();
    assert!(
        !a.overlapped.load(Ordering::SeqCst),
        "get and send overlapped on one AC"
    );
}

#[tokio::test(start_paused = true)]
async fn snapshot_does_not_hold_lock_across_debounce_sleep() {
    let a = Fake::ok();
    let svc = Arc::new(service(vec![("a", a.clone())]));
    let cmd = tokio::spawn({
        let svc = svc.clone();
        async move { svc.command("a", Command::SetTemp(27)).await }
    });
    tokio::time::sleep(Duration::from_millis(10)).await; // inside the 400 ms window
    let t0 = tokio::time::Instant::now();
    let views = svc.snapshot().await;
    assert!(
        t0.elapsed() < Duration::from_millis(100),
        "snapshot waited {:?}",
        t0.elapsed()
    );
    assert_eq!(temp(&views[0].state), 27);
    // a second set_temp can still enter the window and supersede the first
    let t = svc.command("a", Command::SetTemp(28)).await.unwrap();
    assert_eq!(t.temp_c, 28);
    cmd.await.unwrap().unwrap();
    assert_eq!(a.sent(), vec![Command::SetTemp(28)]);
}

#[tokio::test]
async fn corrupt_or_empty_state_json_is_quarantined_and_service_still_builds() {
    // An empty or garbage state.json must not lock the app in the empty state: it is moved
    // aside to state.json.corrupt (replacing an older one) and the service starts empty.
    for content in ["", "{not json"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let corrupt = dir.path().join("state.json.corrupt");
        std::fs::write(&corrupt, "older").unwrap();
        std::fs::write(&path, content).unwrap();
        let svc = Service::from_parts(
            &cfg(&["a"]),
            &ac_bar::secrets::Snapshot::empty(),
            &path,
            None,
        )
        .expect("service builds despite a corrupt state.json");
        assert_eq!(svc.snapshot().await.len(), 1);
        assert_eq!(std::fs::read_to_string(&corrupt).unwrap(), content);
        assert!(!path.exists(), "corrupt file moved aside");
        // And the store is usable again.
        let store = ac_bar::store::StateStore::load(&path).unwrap();
        store.put("k", &AcState::default_off()).unwrap();
        assert!(ac_bar::store::StateStore::load(&path)
            .unwrap()
            .get("k")
            .is_some());
    }
}

/// "a" is a Tuya IR AC, "m" a Midea AC; both fakes count their gets.
fn mixed(a: Arc<Fake>, m: Arc<Fake>) -> Service {
    let mut c = cfg(&["a", "m"]);
    c.acs[1].kind = Kind::Midea {
        host: "192.168.1.50".into(),
        device_id: 1,
    };
    let map: HashMap<String, Arc<dyn AcBackend>> = [
        ("a".to_string(), a as Arc<dyn AcBackend>),
        ("m".to_string(), m as Arc<dyn AcBackend>),
    ]
    .into();
    Service::with_backends(c, map).with_debounce(Duration::from_millis(400))
}

#[tokio::test]
async fn cached_views_after_a_command_do_no_io_and_show_the_new_state() {
    // After a command the UI is refreshed from cache: no extra Midea session per click.
    let (a, m) = (Fake::ok(), Fake::ok());
    let svc = mixed(a.clone(), m.clone());
    assert!(
        svc.cached_views().is_none(),
        "nothing known yet: caller takes a live snapshot"
    );
    svc.snapshot().await;
    svc.command("a", Command::SetPower(true)).await.unwrap();
    let (gets_a, gets_m, sent_m) = (a.gets(), m.gets(), m.sent().len());
    let views = svc.cached_views().expect("every AC has a known view");
    assert_eq!(
        (a.gets(), m.gets(), m.sent().len()),
        (gets_a, gets_m, sent_m),
        "no driver calls"
    );
    assert_eq!(
        m.gets(),
        1,
        "the Midea unit was read once (the snapshot), not again"
    );
    let ids: Vec<_> = views.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["a", "m"]);
    assert_eq!(views[1].kind, KindTag::Midea);
    assert!(
        views[0].state.as_ref().unwrap().power,
        "shows the command's result"
    );
    assert!(views[1].state.is_ok());
}

#[tokio::test]
async fn cached_views_keep_a_failing_ac_failing() {
    let (a, b) = (Fake::ok(), Fake::failing());
    let svc = service(vec![("a", a.clone()), ("b", b.clone())]);
    svc.snapshot().await;
    svc.command("a", Command::SetPower(true)).await.unwrap();
    let views = svc.cached_views().unwrap();
    assert_eq!(
        views[1].state.as_ref().unwrap_err().code,
        ErrorCode::Unreachable
    );
    assert_eq!(b.gets(), 1);
}

#[tokio::test(start_paused = true)]
async fn cached_views_show_the_pending_temp() {
    let a = Fake::ok();
    let svc = service(vec![("a", a.clone())]);
    svc.snapshot().await;
    let (_, views) = tokio::join!(svc.command("a", Command::SetTemp(19)), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        svc.cached_views().unwrap()
    });
    assert_eq!(temp(&views[0].state), 19);
    assert_eq!(a.gets(), 1);
}

#[tokio::test(start_paused = true)]
async fn cold_cache_set_temp_get_serializes_with_a_snapshot() {
    // T8 mutation a2: the get() a cold-cache SetTemp does for its base state holds the per-AC
    // send_lock, so it never overlaps a snapshot's get on the same AC (Midea: one connection).
    let fake = Fake::slow_io(Duration::from_millis(100), Duration::from_millis(100));
    let svc = service(vec![("a", fake.clone())]);
    let (r, _) = tokio::join!(svc.command("a", Command::SetTemp(21)), async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        svc.snapshot().await
    });
    r.unwrap();
    assert_eq!(fake.gets(), 2);
    assert!(
        !fake.overlapped.load(Ordering::SeqCst),
        "get/get overlapped on one AC"
    );
}

#[tokio::test]
async fn a_panicking_task_still_yields_a_reply() {
    // The host's snapshot/command tasks run through `guarded`: a panic must still produce a
    // reply, or `snap_in_flight` stays set and the popover never refreshes again.
    use ac_bar::service::guarded;
    assert_eq!(guarded(async { 7 }).await.unwrap(), 7);
    let e = guarded(async {
        panic!("boom");
        #[allow(unreachable_code)]
        ()
    })
    .await
    .unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_deref()),
        (ErrorCode::Io, Some("task_failed"))
    );
    // The snapshot reply for that case: every AC, each with the error.
    let svc = service(vec![("a", Fake::ok()), ("b", Fake::ok())]);
    let views = svc.failed_views(&e);
    let ids: Vec<_> = views.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert!(views.iter().all(|v| v.state.as_ref().unwrap_err() == &e));
}

fn midea_cfg() -> Config {
    Config {
        acs: vec![AcConfig {
            id: "midea".into(),
            name: "Living room".into(),
            kind: Kind::Midea {
                host: "192.168.1.50".into(),
                device_id: 20015998343868,
            },
        }],
        ..Default::default()
    }
}

/// "Get token and key" checks the pair with a handshake: it must not overlap the AC's own I/O.
#[tokio::test(start_paused = true)]
async fn midea_lock_serializes_the_cloud_check_with_commands() {
    let fake = Fake::ok();
    let map: HashMap<String, Arc<dyn AcBackend>> =
        HashMap::from([("midea".to_string(), fake.clone() as Arc<dyn AcBackend>)]);
    let svc = Arc::new(Service::with_backends(midea_cfg(), map));
    assert!(svc.midea_lock(1).is_none(), "unknown unit: nothing to take");
    let lock = svc.midea_lock(20015998343868).expect("configured unit");
    let guard = lock.lock().await;
    let s = svc.clone();
    let cmd = tokio::spawn(async move { s.command("midea", Command::SetPower(true)).await });
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(fake.sent().is_empty(), "command waited for the check");
    drop(guard);
    cmd.await.unwrap().unwrap();
    assert_eq!(fake.sent().len(), 1);
}
