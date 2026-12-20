use crate::{backend::Result, controller::Controller, types::*};
use std::{collections::BTreeMap, path::Path, sync::Arc};

pub trait Desktop: Send + Sync {
    fn copy_text(&self, text: &str) -> Result<()>;
    fn reveal(&self, path: &Path) -> Result<()>;
    fn open(&self, path: &Path) -> Result<()>;
}

fn error(e: impl std::fmt::Display) -> AppError {
    AppError {
        kind: "app".into(),
        message: e.to_string(),
    }
}

pub fn submit_start(c: &Arc<Controller>) -> Result<tokio::sync::oneshot::Receiver<Result<()>>> {
    // Reserve and capture before the first await or blocking-worker queue.
    c.submit_start()
}

pub async fn start(reply: tokio::sync::oneshot::Receiver<Result<()>>) -> Result<()> {
    reply.await.map_err(error)?
}

pub fn stop(c: &Arc<Controller>) {
    c.stop();
}

pub fn dismiss(c: &Arc<Controller>) {
    c.dismiss();
}

pub fn set_provider(c: &Controller, v: String) -> Result<()> {
    c.set_provider(v)
}

pub async fn copy_api_key(c: &Controller, d: &dyn Desktop) -> Result<()> {
    let key = c.copy_api_key().await?;
    d.copy_text(&key)
}

pub fn copy_endpoint(c: &Controller, d: &dyn Desktop) -> Result<()> {
    let endpoint = c
        .state()
        .endpoint
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error("No endpoint to copy yet."))?;
    d.copy_text(&endpoint)
}

pub async fn config_show(c: &Controller) -> Result<lobo_proto::ConfigShow> {
    Ok(c.backend.config().await?.0)
}

pub async fn config_save(c: &Controller, set: BTreeMap<String, String>) -> Result<()> {
    // A settings write invalidates queued Start and OpenCode setup.
    c.begin_config_write();
    let result = c.backend.save(set).await;
    if result.is_ok() {
        c.load_config().await;
    }
    c.end_config_write();
    result?;
    c.refresh().await;
    Ok(())
}

pub fn gen_api_key() -> String {
    lobo_core::genkey::new_api_key()
}

pub fn opencode_info(c: &Controller, path: Option<String>) -> Result<OpenCodeInfo> {
    c.opencode_info(path)
}

pub fn check_opencode_config(path: String) -> Result<String> {
    crate::opencode::config_path(Path::new(&path), true)?;
    Ok(path)
}

pub async fn configure_opencode(
    c: &Arc<Controller>,
    path: String,
    make_default: bool,
) -> Result<OpenCodeResult> {
    c.configure_opencode(path, make_default).await
}

pub fn reveal_config(c: &Controller, d: &dyn Desktop) -> Result<()> {
    let p = c.backend.config_path();
    if !p.exists() {
        return Err(error(format!("{} does not exist yet.", p.display())));
    }
    d.reveal(&p)
}

pub fn open_config(c: &Controller, d: &dyn Desktop) -> Result<()> {
    let p = c.backend.config_path();
    if p.exists() {
        d.open(&p)?;
    }
    Ok(())
}

pub fn open_logs(c: &Controller, d: &dyn Desktop) -> Result<()> {
    let path = c.log_path()?;
    d.reveal(&path)
}

pub async fn quit(c: &Arc<Controller>) -> Result<()> {
    c.quit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::{Backend, CoreBackend, PreparedUp},
        notify::Notifier,
        prefs::Prefs,
    };
    use async_trait::async_trait;
    use lobo_core::{
        clock::SystemClock,
        control::{OwnerSink, RuntimeTarget, UpOperation},
    };
    use lobo_proto::{ConfigShow, Readiness, Snap, Status, UpRequest};
    use std::{
        path::PathBuf,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio_util::sync::CancellationToken;

    #[derive(Default)]
    struct FakeDesktop {
        calls: Mutex<Vec<String>>,
    }

    impl Desktop for FakeDesktop {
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

    struct NoopNotifier;
    impl Notifier for NoopNotifier {
        fn send(&self, _n: &Note) {}
    }

    struct FakeBackend {
        root: tempfile::TempDir,
        prepare_calls: AtomicUsize,
    }

    #[async_trait]
    impl Backend for FakeBackend {
        fn config_path(&self) -> PathBuf {
            self.root.path().join("config.env")
        }
        async fn config(&self) -> Result<(ConfigShow, Readiness)> {
            Ok((
                ConfigShow {
                    exists: true,
                    ..Default::default()
                },
                Readiness {
                    exists: true,
                    ready: true,
                    cloud_ready: true,
                    providers: vec!["runpod".into()],
                    default_provider: "runpod".into(),
                    default_model: lobo_proto::DEFAULT_CLOUD_MODEL.into(),
                    ..Default::default()
                },
            ))
        }
        fn load_owner(&self) -> Result<Option<RuntimeTarget>> {
            Ok(None)
        }
        fn adopt_owner(
            &self,
            _expected: Option<RuntimeTarget>,
            _target: RuntimeTarget,
        ) -> Result<()> {
            Ok(())
        }
        async fn snapshot_owned(
            &self,
            _provider: &str,
            _captured: Option<RuntimeTarget>,
        ) -> Result<(Option<RuntimeTarget>, Snap)> {
            Ok((
                None,
                Snap {
                    down: true,
                    ..Default::default()
                },
            ))
        }
        fn prepare_up(&self, _req: UpRequest) -> Result<PreparedUp> {
            self.prepare_calls.fetch_add(1, Ordering::SeqCst);
            Err(AppError {
                kind: "sentinel".into(),
                message: "sentinel prepare_up".into(),
            })
        }
        fn up(
            &self,
            _prepared: PreparedUp,
            _previous: Option<RuntimeTarget>,
            _cancel: CancellationToken,
            _owner: OwnerSink,
        ) -> Result<UpOperation> {
            Err(error("unused"))
        }
        async fn down(&self, _target: RuntimeTarget) -> Result<f64> {
            Ok(0.0)
        }
        async fn telemetry(&self, _target: RuntimeTarget) -> Result<Status> {
            Ok(Status::default())
        }
        async fn api_key(&self) -> Result<String> {
            Ok(String::new())
        }
        async fn save(&self, _set: BTreeMap<String, String>) -> Result<()> {
            Err(AppError {
                kind: "invalid".into(),
                message: "Local model settings are unavailable in the Mac app.".into(),
            })
        }
    }

    fn make_controller(backend: Arc<dyn Backend>) -> Arc<Controller> {
        Controller::new(
            backend,
            Arc::new(NoopNotifier),
            Arc::new(SystemClock),
            Prefs::default(),
            None,
            tokio::runtime::Handle::current(),
            Arc::new(|_| {}),
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn config_save_writes_file_and_reloads_panel_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        std::fs::write(&path, "LOBO_CTX=32768\n").unwrap();
        let backend = Arc::new(CoreBackend::new(path.clone()).unwrap());
        let controller = make_controller(backend);

        config_save(
            &controller,
            BTreeMap::from([("LOBO_CTX".into(), "65536".into())]),
        )
        .await
        .unwrap();

        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(disk.contains("LOBO_CTX=65536"));
        let state = controller.state();
        assert_eq!(
            state
                .config
                .as_ref()
                .and_then(|c| c.values.get("LOBO_CTX"))
                .map(String::as_str),
            Some("65536")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn invalid_config_save_unlocks_and_keeps_file() {
        // Part A: real CoreBackend rejects local key and leaves file bytes untouched.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        let original = b"LOBO_CTX=32768\n";
        std::fs::write(&path, original).unwrap();
        let core_backend = Arc::new(CoreBackend::new(path.clone()).unwrap());
        let core_controller = make_controller(core_backend);

        let err = config_save(
            &core_controller,
            BTreeMap::from([("LOBO_WEIGHTS_DIR".into(), "/x".into())]),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, "invalid");
        assert_eq!(std::fs::read(&path).unwrap(), original);

        // Part B: FakeBackend proves end_config_write() ran so Start can proceed to prepare_up.
        let fake_backend = Arc::new(FakeBackend {
            root: tempfile::tempdir().unwrap(),
            prepare_calls: AtomicUsize::new(0),
        });
        let controller = make_controller(fake_backend.clone());
        controller.load_config().await;
        controller.refresh().await;
        assert_eq!(controller.state().phase, Phase::Off);

        let err = config_save(
            &controller,
            BTreeMap::from([("LOBO_WEIGHTS_DIR".into(), "/x".into())]),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, "invalid");

        let reply = submit_start(&controller).unwrap();
        let _ = start(reply).await;
        assert_eq!(fake_backend.prepare_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn copy_endpoint_without_endpoint_fails_without_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        let backend = Arc::new(CoreBackend::new(path).unwrap());
        let controller = make_controller(backend);
        let desktop = FakeDesktop::default();

        let err = copy_endpoint(&controller, &desktop).unwrap_err();
        assert_eq!(
            err,
            AppError {
                kind: "app".into(),
                message: "No endpoint to copy yet.".into(),
            }
        );
        assert!(desktop.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn check_opencode_config_rejects_missing_and_non_json() {
        let dir = tempfile::tempdir().unwrap();
        let missing_json = dir.path().join("missing.json");
        let txt = dir.path().join("notes.txt");
        let jsonc = dir.path().join("opencode.jsonc");
        std::fs::write(&txt, "hello").unwrap();
        std::fs::write(&jsonc, "{}").unwrap();

        let err = check_opencode_config(missing_json.to_string_lossy().into_owned()).unwrap_err();
        assert_eq!(err.kind, "opencode");

        let err = check_opencode_config(txt.to_string_lossy().into_owned()).unwrap_err();
        assert_eq!(err.kind, "opencode");

        let valid = jsonc.to_string_lossy().into_owned();
        assert_eq!(check_opencode_config(valid.clone()), Ok(valid));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reveal_config_on_missing_file_fails_without_call() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        let backend = Arc::new(CoreBackend::new(path.clone()).unwrap());
        let controller = make_controller(backend);
        let desktop = FakeDesktop::default();

        let err = reveal_config(&controller, &desktop).unwrap_err();
        assert_eq!(
            err,
            AppError {
                kind: "app".into(),
                message: format!("{} does not exist yet.", path.display()),
            }
        );
        assert!(desktop.calls.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn open_config_on_missing_file_is_ok_without_call() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.env");
        let backend = Arc::new(CoreBackend::new(path).unwrap());
        let controller = make_controller(backend);
        let desktop = FakeDesktop::default();

        open_config(&controller, &desktop).unwrap();
        assert!(desktop.calls.lock().unwrap().is_empty());
    }
}
