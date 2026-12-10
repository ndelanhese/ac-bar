use ac_bar::model::{Command, ErrorCode, Source};

#[tokio::test(flavor = "multi_thread")]
async fn demo_service_changes_state_and_has_one_failing_ac() {
    let svc = ac_bar::demo::service().with_debounce(std::time::Duration::from_millis(1));
    let views = svc.snapshot().await;
    assert_eq!(views.len(), 3);
    assert!(views.iter().all(|v| v.state.is_ok()));

    let s = svc
        .command("living", Command::SetPower(false))
        .await
        .unwrap();
    assert!(!s.power);
    assert_eq!(s.source, Source::Live);

    let s = svc.command("bedroom", Command::SetTemp(19)).await.unwrap();
    assert_eq!(s.temp_c, 19);
    assert!(matches!(s.source, Source::LastSent { at_unix } if at_unix > 0));

    let err = svc
        .command("garage", Command::SetPower(true))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Remote);
}
