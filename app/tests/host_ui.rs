use lobocode_app::{
    backend::{CoreBackend, Result},
    commands, host,
    notify::Notifier,
    types::{Note, Phase},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use zgx_script::{ScriptHost, Value, testing::TestApp};

const PROBE: &str = r#"--!strict
local host = require("@ui/lib/host")
local result: State<string> = ui.state("result", "")
local message: State<string> = ui.state("message", "")
local done: State<boolean> = ui.state("done", false)

return ui.column {
	ui.button {
		id = "probe",
		on_click = function()
			ui.task(function()
				local req = ui.call_sync("probe_req")
				local arg = if req.arg_json ~= "" then ui.json.decode(req.arg_json) else nil
				local r = host.call(req.name, arg)
				local kind = if r.error ~= nil and type(r.error.kind) == "string" then r.error.kind else ""
				result:set(tostring(r.ok) .. ":" .. kind)
				message:set(if r.error ~= nil and type(r.error.message) == "string" then r.error.message else "")
				done:set(true)
			end)
		end,
		"probe",
	},
	ui.text { id = "result", result, literal = true },
	ui.text { id = "message", message, literal = true },
	ui.text {
		id = "done",
		function(): string
			return if done:get() then "yes" else ""
		end,
	},
}
"#;

struct Quiet;
impl Notifier for Quiet {
    fn send(&self, _n: &Note) {}
}

#[derive(Default)]
struct FakeDesktop {
    calls: Mutex<Vec<String>>,
}

impl commands::Desktop for FakeDesktop {
    fn copy_text(&self, text: &str) -> Result<()> {
        self.calls.lock().unwrap().push(format!("copy:{text}"));
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("reveal:{}", path.display()));
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("open:{}", path.display()));
        Ok(())
    }
}

#[allow(dead_code)]
struct Fixture {
    root: tempfile::TempDir,
    config: PathBuf,
    prefs_dir: PathBuf,
    weights: PathBuf,
    runtime: tokio::runtime::Runtime,
}

fn build_fixture(legacy_config: bool) -> Fixture {
    let root = tempfile::tempdir().expect("tempdir");
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).expect("chmod root");
    let config = root.path().join("config.env");
    let prefs_dir = root.path().join("preferences");
    fs::create_dir(&prefs_dir).expect("create preferences");
    fs::write(prefs_dir.join("prefs.json"), "{\"target\":\"local\"}\n").expect("write prefs");
    let weights = root.path().join("existing-weights");
    fs::create_dir(&weights).expect("create weights");
    fs::write(weights.join("preserve.txt"), "existing CLI model data\n").expect("write preserve");

    if legacy_config {
        let env_text = format!(
            "# Legacy CLI configuration. No provider credentials.\n\
             LOBO_API_KEY=sk-isolated-native-app-e2e\n\
             LOBO_PROVIDER=local\n\
             LOBO_MODEL=q6\n\
             LOBO_CTX=8192\n\
             LOBO_IDLE_MIN=30\n\
             LOBO_MAX_HOURS=1\n\
             LOBO_WEIGHTS_DIR={}\n\
             LOBO_LOCAL_PORT=17891\n",
            weights.display()
        );
        fs::write(&config, env_text).expect("write config.env");
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).expect("chmod config.env");

        let owner = config.with_extension("app-runtime.json");
        let owner_text = serde_json::json!({
            "provider": "local",
            "boot_id": "legacy",
            "instance_id": "4242",
            "local_pid": 4242,
            "local_start_id": 100,
            "agent_url": null,
            "api_url": null,
        })
        .to_string()
            + "\n";
        fs::write(&owner, owner_text).expect("write owner");
        fs::set_permissions(&owner, fs::Permissions::from_mode(0o600)).expect("chmod owner");
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    Fixture {
        root,
        config,
        prefs_dir,
        weights,
        runtime,
    }
}

fn legacy_fixture() -> Fixture {
    build_fixture(true)
}

fn fresh_fixture() -> Fixture {
    build_fixture(false)
}

fn mount(f: &Fixture, desktop: Arc<FakeDesktop>) -> (TestApp, host::Core, Rc<host::Ctx>) {
    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );
    let ctx = host::Ctx::new(&core, desktop, f.runtime.handle().clone(), None, None);
    let register_ctx = Rc::clone(&ctx);
    let app = TestApp::new(|rt| {
        let h = ScriptHost::new(rt, concat!(env!("CARGO_MANIFEST_DIR"), "/ui/app.luau"));
        host::register(&h, register_ctx);
        h
    });
    (app, core, ctx)
}

fn probe(
    core: &host::Core,
    runtime: tokio::runtime::Handle,
    desktop: Arc<FakeDesktop>,
    name: &str,
    arg_json: &str,
) -> (String, String) {
    let dir = tempfile::tempdir().expect("probe tempdir");
    let probe_path = dir.path().join("probe.luau");
    fs::write(&probe_path, PROBE).expect("write probe.luau");
    let req_name = name.to_owned();
    let req_arg = arg_json.to_owned();
    let ctx = host::Ctx::new(core, desktop, runtime, None, None);
    let mut app = TestApp::new(|rt| {
        let h = ScriptHost::new(rt, &probe_path)
            .package("ui", concat!(env!("CARGO_MANIFEST_DIR"), "/ui"));
        host::register(&h, ctx);
        h.function("probe_req", move |_| {
            Value::record([
                ("name", Value::Str(req_name.clone().into())),
                ("arg_json", Value::Str(req_arg.clone().into())),
            ])
        });
        h
    });
    app.click("probe");
    assert!(
        app.wait_until(|app| app.text("done") == "yes"),
        "probe did not settle; error={:?}",
        app.error()
    );
    assert_eq!(app.error(), None);
    (app.text("result"), app.text("message"))
}

fn resize(app: &TestApp, w: f32, h: f32) {
    app.ui.scene.borrow_mut().resize(w, h);
    app.frames(1);
}

fn find_state(app: &TestApp, name: &str) -> Option<Value> {
    let suffix = format!("::{name}");
    app.host
        .states()
        .into_iter()
        .find(|(n, _)| n == name || n.ends_with(&suffix))
        .map(|(_, v)| v)
}

fn state_bool(app: &TestApp, name: &str) -> Option<bool> {
    match find_state(app, name)? {
        Value::Bool(b) => Some(b),
        _ => None,
    }
}

#[test]
fn legacy_config_opens_setup_and_preserves_files() {
    let f = legacy_fixture();
    let owner_path = f.config.with_extension("app-runtime.json");
    let prefs_path = f.prefs_dir.join("prefs.json");
    let preserve_path = f.weights.join("preserve.txt");

    let before_config = fs::read(&f.config).expect("read config before");
    let before_owner = fs::read(&owner_path).expect("read owner before");
    let before_prefs = fs::read(&prefs_path).expect("read prefs before");
    let before_preserve = fs::read(&preserve_path).expect("read preserve before");

    let desktop = Arc::new(FakeDesktop::default());
    let (mut app, core, ctx) = mount(&f, desktop);

    assert!(
        app.wait_until(|app| app.text("phase-word") == "SETUP"),
        "expected phase-word to reach SETUP, got {:?}",
        app.text("phase-word")
    );
    assert!(app.shown("setup"), "expected setup button to be shown");
    assert_eq!(app.text("setup"), "[ SETUP ]");
    assert!(app.find("\"[ START ]\"").is_none());

    assert!(
        app.wait_until(|_| {
            matches!(ctx.last_fit_size(), Some((w, h)) if (w - 340.0).abs() < 0.5 && h >= 160.0)
        }),
        "expected panel fit size (340.0, >=160.0), got {:?}",
        ctx.last_fit_size()
    );

    core.hub
        .update(|m| m.notice = Some("Quit failed: pod busy".into()));
    assert!(
        app.wait_until(|app| app.shown("notice") && app.text("notice") == "Quit failed: pod busy"),
        "expected notice to be shown before navigation"
    );

    app.click("setup");
    assert!(
        app.wait_until(|_| matches!(ctx.last_fit_size(), Some((w, _)) if (w - 520.0).abs() < 0.5)),
        "expected settings fit size (520.0, _), got {:?}",
        ctx.last_fit_size()
    );
    assert!(
        app.wait_until(|app| !app.shown("notice") && core.hub.current().notice.is_none()),
        "expected navigation to clear notice"
    );

    assert_eq!(
        fs::read(&f.config).expect("read config after"),
        before_config
    );
    assert_eq!(
        fs::read(&owner_path).expect("read owner after"),
        before_owner
    );
    assert_eq!(
        fs::read(&prefs_path).expect("read prefs after"),
        before_prefs
    );
    assert_eq!(
        fs::read(&preserve_path).expect("read preserve after"),
        before_preserve
    );

    let log_dir = f.config.with_extension("app-logs");
    let log_file = log_dir.join("app.jsonl");
    let dir_mode = fs::metadata(&log_dir)
        .expect("log dir metadata")
        .permissions()
        .mode()
        & 0o777;
    let file_mode = fs::metadata(&log_file)
        .expect("log file metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
    assert_eq!(file_mode, 0o600);

    let log_text = fs::read_to_string(&log_file).expect("read app.jsonl");
    let events: Vec<String> = log_text
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|v| v.get("event").and_then(|e| e.as_str()).map(str::to_owned))
        .collect();
    assert!(
        events.iter().any(|e| e == "launch"),
        "expected launch event in {events:?}"
    );
    assert!(
        events.iter().any(|e| e == "config_loaded"),
        "expected config_loaded event in {events:?}"
    );
    assert_eq!(app.error(), None);
}

#[test]
fn set_provider_local_is_refused_without_changes() {
    let f = legacy_fixture();
    let before_config = fs::read(&f.config).expect("read config before");
    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while core.controller.state().phase != Phase::NoConfig {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for NoConfig, phase={:?}",
            core.controller.state().phase
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let desktop = Arc::new(FakeDesktop::default());
    let (result, _message) = probe(
        &core,
        f.runtime.handle().clone(),
        desktop,
        "set_provider",
        "\"local\"",
    );

    assert_eq!(result, "false:invalid");
    assert_ne!(core.controller.state().provider, "local");
    assert_eq!(
        fs::read(&f.config).expect("read config after"),
        before_config
    );
}

#[test]
fn rejected_async_action_maps_to_app_error() {
    let dir = tempfile::tempdir().expect("probe tempdir");
    let probe_path = dir.path().join("probe.luau");
    fs::write(&probe_path, PROBE).expect("write probe.luau");

    let mut app = TestApp::new(|rt| {
        let h = ScriptHost::new(rt, &probe_path)
            .package("ui", concat!(env!("CARGO_MANIFEST_DIR"), "/ui"));
        h.function("probe_req", |_| {
            Value::record([
                ("name", Value::Str("fail_action".into())),
                ("arg_json", Value::Str("".into())),
            ])
        });
        h.async_action("fail_action", |_| async { Err("boom".into()) });
        h
    });

    app.click("probe");
    assert!(
        app.wait_until(|app| app.text("done") == "yes"),
        "probe did not settle; error={:?}",
        app.error()
    );
    assert_eq!(app.error(), None);
    assert_eq!(app.text("result"), "false:app");
    assert!(
        app.text("message").contains("boom"),
        "expected message to contain 'boom', got {:?}",
        app.text("message")
    );
}

#[test]
fn copy_api_key_requires_ready_runtime() {
    let f = fresh_fixture();
    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );

    let desktop = Arc::new(FakeDesktop::default());
    let (result, _message) = probe(
        &core,
        f.runtime.handle().clone(),
        Arc::clone(&desktop),
        "copy_api_key",
        "null",
    );

    assert_eq!(result, "false:ownership");
    assert!(
        desktop.calls.lock().unwrap().is_empty(),
        "expected FakeDesktop calls to be empty, got {:?}",
        desktop.calls.lock().unwrap()
    );
}

#[test]
fn settings_save_writes_cloud_config() {
    let f = fresh_fixture();
    let desktop = Arc::new(FakeDesktop::default());
    let (mut app, _core, _ctx) = mount(&f, desktop);
    resize(&app, 520.0, 900.0);

    assert!(
        app.wait_until(|app| app.shown("setup")),
        "expected setup button to be shown; error={:?}",
        app.error()
    );
    app.click("setup");

    let expected_config = f.config.display().to_string();
    assert!(
        app.wait_until(|app| app.shown("config-path") && app.text("config-path") == expected_config),
        "expected config-path to settle to {expected_config:?}; error={:?}",
        app.error()
    );
    assert!(
        app.wait_until(|app| {
            app.shown("tab-cloud")
                && app.text("tab-cloud") == "Cloud"
                && app.shown("tab-defaults")
                && app.text("tab-defaults") == "Defaults"
                && app.shown("tab-clients")
                && app.text("tab-clients") == "Clients"
        }),
        "expected settings tabs Cloud/Defaults/Clients"
    );

    app.click("tab-defaults");
    assert!(
        app.wait_until(|app| app.shown("field-LOBO_CTX")),
        "expected field-LOBO_CTX to show on Defaults tab"
    );
    app.fill("field-LOBO_CTX", "16384");
    app.click("save");

    assert!(
        app.wait_until(|app| app.shown("status") && app.text("status").contains("saved")),
        "expected status to contain 'saved', got {:?}; error={:?}",
        app.find("status").map(|_| app.text("status")),
        app.error()
    );

    let saved = fs::read_to_string(&f.config).expect("read saved config.env");
    let lines: Vec<&str> = saved.lines().collect();
    assert!(
        lines.iter().any(|l| l.starts_with("LOBO_API_KEY=sk-")),
        "expected LOBO_API_KEY=sk- line in:\n{saved}"
    );
    assert!(
        lines.contains(&"LOBO_CTX=16384"),
        "expected LOBO_CTX=16384 line in:\n{saved}"
    );
    assert!(
        lines.contains(&"LOBO_CONNECTION=ssh"),
        "expected LOBO_CONNECTION=ssh line in:\n{saved}"
    );
    let mode = fs::metadata(&f.config)
        .expect("config.env metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(app.error(), None);
}

#[test]
fn clients_picker_checks_the_chosen_file() {
    let env_dir = tempfile::tempdir().expect("env tempdir");
    let xdg = env_dir.path().join("xdg");
    let home = env_dir.path().join("home");
    fs::create_dir_all(&xdg).expect("create xdg");
    fs::create_dir_all(&home).expect("create home");

    let exe = std::env::current_exe().expect("current_exe");
    let output = Command::new(exe)
        .args([
            "--exact",
            "clients_picker_child",
            "--ignored",
            "--nocapture",
        ])
        .env("XDG_CONFIG_HOME", &xdg)
        .env("HOME", &home)
        .output()
        .expect("spawn clients_picker_child");

    assert!(
        output.status.success(),
        "clients_picker_child failed ({}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[ignore]
#[test]
fn clients_picker_child() {
    let f = fresh_fixture();
    let txt = f.root.path().join("opencode.txt");
    let jsonc = f.root.path().join("opencode.jsonc");
    fs::write(&txt, "not json\n").expect("write opencode.txt");
    fs::write(&jsonc, "{}\n").expect("write opencode.jsonc");

    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );
    let desktop = Arc::new(FakeDesktop::default());
    let ctx = host::Ctx::new(&core, desktop, f.runtime.handle().clone(), None, None);
    let mut app = TestApp::with_desktop(|rt| {
        let h = ScriptHost::new(rt, concat!(env!("CARGO_MANIFEST_DIR"), "/ui/app.luau"));
        host::register(&h, ctx);
        h
    });
    resize(&app, 520.0, 900.0);

    assert!(
        app.wait_until(|app| app.shown("setup")),
        "expected setup button"
    );
    app.click("setup");
    assert!(
        app.wait_until(|app| app.shown("tab-clients")),
        "expected tab-clients"
    );
    app.click("tab-clients");
    assert!(
        app.wait_until(|app| {
            if !app.shown("clients-choose") {
                return false;
            }
            let Some(state) = find_state(app, "clients") else {
                return false;
            };
            let settled = matches!(state.field("refreshing"), Some(Value::Bool(false)));
            let ran = matches!(state.field("generation"), Some(Value::Num(n)) if *n >= 1.0);
            settled && ran
        }),
        "expected clients-choose after initial refresh"
    );

    app.desktop.as_ref().unwrap().pick([txt.clone()]);
    app.click("clients-choose");
    assert!(
        app.wait_until(|app| {
            app.shown("clients-error")
                && app.text("clients-error")
                    == "Choose an absolute JSON or JSONC configuration path."
        }),
        "expected invalid extension error, state={:?}",
        find_state(&app, "clients")
    );

    let expected_path = jsonc.display().to_string();
    app.desktop.as_ref().unwrap().pick([jsonc.clone()]);
    app.click("clients-choose");
    assert!(
        app.wait_until(|app| {
            if !app.shown("clients-path") || app.text("clients-path") != expected_path {
                return false;
            }
            let Some(state) = find_state(app, "clients") else {
                return false;
            };
            let busy = matches!(state.field("busy"), Some(Value::Bool(false)));
            let refreshing = matches!(state.field("refreshing"), Some(Value::Bool(false)));
            let info_path =
                state
                    .field("info")
                    .and_then(|i| i.field("path"))
                    .and_then(|p| match p {
                        Value::Str(s) => Some(s.as_ref()),
                        _ => None,
                    });
            busy && refreshing && info_path == Some(expected_path.as_str())
        }),
        "expected clients state to settle for {expected_path:?}, got {:?}",
        find_state(&app, "clients")
    );

    let state = find_state(&app, "clients").expect("clients state");
    assert_eq!(
        state.field("info").and_then(|i| i.field("path")),
        Some(&Value::Str(expected_path.into()))
    );
    assert_eq!(state.field("busy"), Some(&Value::Bool(false)));
    assert_eq!(state.field("refreshing"), Some(&Value::Bool(false)));
    assert_eq!(app.error(), None);
}

#[test]
fn unmounting_settings_during_save_does_not_strand_saving() {
    let f = fresh_fixture();
    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );
    let desktop = Arc::new(FakeDesktop::default());
    let ctx = host::Ctx::new(&core, desktop, f.runtime.handle().clone(), None, None);

    let gate = Arc::new(tokio::sync::Notify::new());
    let save_entered = Arc::new(AtomicBool::new(false));
    let gate_action = Arc::clone(&gate);
    let entered_action = Arc::clone(&save_entered);

    let mut app = TestApp::new(|rt| {
        let h = ScriptHost::new(rt, concat!(env!("CARGO_MANIFEST_DIR"), "/ui/app.luau"));
        host::register(&h, ctx);
        h.replace_async_action("config_save", move |_| {
            let gate = Arc::clone(&gate_action);
            let entered = Arc::clone(&entered_action);
            async move {
                entered.store(true, Ordering::SeqCst);
                gate.notified().await;
                Ok(Value::record([("ok", Value::Bool(true))]))
            }
        });
        h
    });
    resize(&app, 520.0, 900.0);

    assert!(app.wait_until(|app| app.shown("setup")), "expected setup");
    app.click("setup");
    let expected_config = f.config.display().to_string();
    assert!(
        app.wait_until(|app| app.shown("config-path") && app.text("config-path") == expected_config),
        "expected config-path to settle"
    );

    app.fill("field-LOBO_CLOUD_PORT", "8934");
    app.click("save");

    assert!(
        app.wait_until(|app| {
            save_entered.load(Ordering::SeqCst) && state_bool(app, "saving") == Some(true)
        }),
        "expected config_save to be pending with saving == true"
    );

    app.click("back");
    assert!(
        app.wait_until(|app| !app.shown("settings") && app.shown("panel")),
        "expected settings to unmount and panel to show"
    );

    gate.notify_waiters();

    assert!(
        app.wait_until(|app| state_bool(app, "saving") == Some(false)),
        "expected root-scoped save task to finish and clear saving while unmounted"
    );

    app.click("setup");
    assert!(
        app.wait_until(|app| app.shown("status") && app.text("status").contains("saved")),
        "expected saved status after returning to settings, got {:?}",
        app.find("status").map(|_| app.text("status"))
    );
    assert_eq!(state_bool(&app, "saving"), Some(false));
    assert_eq!(app.error(), None);
}
