use lobocode_app::{
    backend::{CoreBackend, Result},
    commands, host,
    notify::Notifier,
    types::Note,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use zgx_script::{ScriptHost, testing::TestApp};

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

#[allow(dead_code)]
fn fresh_fixture() -> Fixture {
    build_fixture(false)
}

fn mount(f: &Fixture, desktop: Arc<FakeDesktop>) -> (TestApp, host::Core) {
    let core = host::start_core(
        Arc::new(CoreBackend::new(f.config.clone()).expect("backend")),
        Arc::new(Quiet),
        Some(f.prefs_dir.clone()),
        f.runtime.handle().clone(),
    );
    let app = TestApp::new(|rt| {
        let h = ScriptHost::new(rt, concat!(env!("CARGO_MANIFEST_DIR"), "/ui/app.luau"));
        host::register(
            &h,
            host::Ctx::new(&core, desktop, f.runtime.handle().clone(), None, None),
        );
        h
    });
    (app, core)
}

#[allow(dead_code)]
fn resize(app: &TestApp, w: f32, h: f32) {
    app.ui.scene.borrow_mut().resize(w, h);
    app.frames(1);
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
    let (mut app, _core) = mount(&f, desktop);

    assert!(
        app.wait_until(|app| app.text("phase-word") == "SETUP"),
        "expected phase-word to reach SETUP, got {:?}",
        app.text("phase-word")
    );
    assert!(app.find("\"[ START ]\"").is_none());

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
