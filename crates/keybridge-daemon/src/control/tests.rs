use super::*;
use keybridge_ipc::call_blocking;
use std::{thread, time::Instant};

const EMPTY: &str = "schema_version=1\nprofile='idle'\nrules=[]\n";
const APPS: &str = include_str!("../../../../examples/apps.toml");

#[test]
fn daemon_handles_real_ipc_and_external_edits_without_capturing_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, EMPTY).unwrap();
    let endpoint = format!("test-controller-{}", std::process::id());
    let stop = AtomicBool::new(false);
    let call = |request| call_blocking(&endpoint, &request).unwrap();
    let status = || match call(Request::GetStatus) {
        Reply::Status(status) => status,
        _ => panic!("服务没有返回状态"),
    };
    let wait_until = |condition: fn(&Status) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let current = status();
            if condition(&current) {
                break current;
            }
            assert!(Instant::now() < deadline, "{current:?}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    struct Shutdown<'a>(&'a AtomicBool);
    impl Drop for Shutdown<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    thread::scope(|scope| {
        let service = scope.spawn(|| run(&path, false, false, &endpoint, &stop));
        let shutdown = Shutdown(&stop);
        let deadline = Instant::now() + Duration::from_secs(5);
        while call_blocking(&endpoint, &Request::GetStatus).is_err() {
            assert!(Instant::now() < deadline && !service.is_finished());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(status().capture, "NotRequested");
        assert!(matches!(
            call(Request::GetPermissions),
            Reply::Permissions(_)
        ));
        assert!(
            matches!(call(Request::GetCapabilities), Reply::Capabilities(c) if c.keyboard && !c.mouse && !c.device_rules)
        );
        for _ in 0..2 {
            assert!(matches!(call(Request::Pause),Reply::Status(s) if s.paused));
        }
        let base = revision(EMPTY);
        assert!(
            matches!(call(Request::ValidateConfig {source:APPS.into()}),Reply::Valid {revision: rev} if rev == revision(APPS))
        );
        assert_eq!(status().active_revision, base);
        let apply = |text: &str| {
            call(Request::ApplyConfig {
                source: text.into(),
                expected_revision: base.clone(),
            })
        };
        assert!(matches!(apply("schema_version=["), Reply::Invalid(d) if d.code == "parse"));
        assert_eq!(fs::read_to_string(&path).unwrap(), EMPTY);
        let preview = |source| {
            call(Request::PreviewRule {
                key: 63,
                app_id: None,
                modifiers: vec![],
                source,
            })
        };
        assert!(matches!(preview(None), Reply::Preview(Preview::Forward)));
        assert!(matches!(
            preview(Some(APPS.into())),
            Reply::Preview(Preview::Rule { rule_number: 1, .. })
        ));
        assert!(matches!(apply(APPS), Reply::Applied {revision: rev} if rev == revision(APPS)));
        assert!(matches!(
            preview(None),
            Reply::Preview(Preview::Rule { rule_number: 1, .. })
        ));
        assert!(matches!(apply(EMPTY), Reply::Error(ErrorCode::Conflict)));
        assert_eq!(fs::read_to_string(&path).unwrap(), APPS);
        assert!(status().paused);

        fs::write(&path, "schema_version=[").unwrap();
        let rejected = wait_until(|s| s.reload_error.is_some());
        assert!(rejected.paused);
        assert_eq!(rejected.active_revision, revision(APPS));
        assert!(
            matches!(call(Request::GetConfig),Reply::Config {source, disk_source:Some(other), ..} if source==APPS && other=="schema_version=[")
        );
        fs::write(&path, EMPTY).unwrap();
        assert!(wait_until(|s| s.profile == "idle" && s.reload_error.is_none()).paused);
        for _ in 0..2 {
            assert!(
                matches!(call(Request::Resume),Reply::Status(s) if !s.paused && s.capture=="NotRequested")
            );
        }
        drop(shutdown);
        service.join().unwrap().unwrap();
    });
    assert!(call_blocking(&endpoint, &Request::GetStatus).is_err());
}

#[test]
fn release_failure_blocks_resume_and_replacement() {
    let config = Arc::new(compile_with_diagnostics(EMPTY).unwrap());
    let mut controller = Controller::new(Path::new("unused"), false, true, config);
    controller.capture = Capture::ReleaseFailed;
    assert!(controller.resume().is_err());
    assert!(
        controller
            .install(Arc::new(compile_with_diagnostics(APPS).unwrap()))
            .is_err()
    );
    assert!(
        matches!(controller.status(),Reply::Status(s) if s.active_revision == revision(EMPTY) && s.paused && s.capture=="ReleaseFailed")
    );
}

#[test]
fn platform_excluded_rules_do_not_require_capture() {
    let platform = if cfg!(windows) { "macos" } else { "windows" };
    let source = format!(
        "schema_version=1\nprofile='test'\n[apps.other]\n{platform}=['other']\n[[rules]]\napp='other'\nfrom=4\naction={{type='key',to=5}}"
    );
    let config = compile_with_diagnostics(&source).unwrap();
    assert!(!config.engine.has_keyboard_rules());
    assert!(
        compile_with_diagnostics(APPS)
            .unwrap()
            .engine
            .has_keyboard_rules()
    );
}

#[test]
fn control_options_are_exclusive() {
    let parse = |args: &[&str]| crate::parse_arguments(args.iter().map(|s| s.to_string()));
    for arg in ["--status", "--pause", "--resume"] {
        assert!(parse(&[arg]).unwrap().control.is_some());
        assert!(parse(&[arg, "--pause"]).is_err());
        assert!(parse(&[arg, "--check-config"]).is_err());
        assert!(parse(&[arg, "--config", "other"]).is_err());
    }
    assert!(parse(&["--start-paused", "--diagnose"]).is_err());
}

#[test]
fn failed_backend_switch_preserves_active_snapshot_and_allows_explicit_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, EMPTY).unwrap();
    let endpoint = format!("test-fallback-{}", std::process::id());
    let server = Server::bind(&endpoint).unwrap();
    let mut controller = Controller::new(
        &path,
        false,
        false,
        Arc::new(compile_with_diagnostics(EMPTY).unwrap()),
    );
    controller.start = |config, _| {
        if config.engine.has_keyboard_rules() {
            Err("模拟缺少捕获权限".into())
        } else {
            Ok(Capture::Idle)
        }
    };
    let apply = |expected_revision| Request::ApplyConfig {
        expected_revision,
        source: APPS.into(),
    };
    assert!(matches!(
        controller.request(&apply(revision(EMPTY)), &server),
        Reply::Error(ErrorCode::Unavailable)
    ));
    assert!(
        matches!(controller.status(), Reply::Status(s) if s.capture == "NotRequested" && s.active_revision == revision(EMPTY) && s.reload_error.as_deref() == Some("backend_switch_failed"))
    );
    assert!(
        matches!(controller.request(&Request::GetConfig, &server), Reply::Config {source, disk_source: Some(on_disk), disk_revision: Some(version), ..} if source == EMPTY && on_disk == APPS && version == revision(APPS))
    );
    assert!(matches!(controller.request(&Request::Pause, &server), Reply::Status(s) if s.paused));
    assert!(matches!(
        controller.request(&apply(revision(APPS)), &server),
        Reply::Applied { .. }
    ));
    assert!(controller.resume().is_err());
    assert!(
        matches!(controller.status(), Reply::Status(s) if s.capture == "Unavailable" && !s.paused && s.reload_error.is_none())
    );
    controller.start = |_, _| Ok(Capture::Idle);
    controller.resume().unwrap();
    assert!(
        matches!(controller.status(), Reply::Status(s) if s.service == "running" && s.active_revision == revision(APPS))
    );
}
