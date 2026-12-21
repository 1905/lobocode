use crate::{Error, LogSource, Result};
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::Command,
    sync::oneshot,
};
use tokio_util::sync::CancellationToken;

pub struct CleanEnv;
impl CleanEnv {
    pub fn is_stripped(key: &str) -> bool {
        key.starts_with("LLAMA_ARG_")
            || key.starts_with("LOBO_")
            || key == "LD_LIBRARY_PATH"
            || key.ends_with("_API_KEY")
            || key.ends_with("_TOKEN")
    }
    pub fn filter<I: IntoIterator<Item = (String, String)>>(env: I) -> Vec<(String, String)> {
        env.into_iter()
            .filter(|(key, _)| !Self::is_stripped(key))
            .collect()
    }
}
pub fn clean_env() -> Vec<(String, String)> {
    CleanEnv::filter(std::env::vars())
}

// Speculative decoding: drafts come from the model's MTP head and from n-grams
// already in the context. llama-server keeps a draft token only when the target
// samples the same token, so output quality does not change.
// 2 is the recommended default for Qwen4-35B-A3B MTP (depth 3+ is slower).
pub const MTP_DRAFT_MAX: u32 = 2;
pub const NGRAM_MATCH: u32 = 24;
pub const NGRAM_MIN: u32 = 48;
pub const NGRAM_MAX: u32 = 64;
// The MTP context needs VRAM on top of off: 23,368 -> 24,838 MiB with 5 drafts at
// ctx 65,536 in the same sweep. n-gram lookup used none.
pub const MTP_VRAM_MIB: i64 = 1536;
// Minimum effective host/cgroup RAM required to preload the 11.52 GB Engram
// shard into RAM (`--load-mode none --lazy-mode off`). Pods below this floor
// safely fall back to `--load-mode mmap --lazy-mode on` to avoid cgroup OOMs.
pub const ENGRAM_RAM_MIN_BYTES: u64 = 48 * 1024 * 1024 * 1024;
// Cgroup v1 reports ~i64::MAX when no memory limit is set; ignore >= 1 PiB.
const CGROUP_UNLIMITED_FLOOR: u64 = 1 << 50;

pub fn parse_cgroup_memory_limit(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("max") {
        return None;
    }
    let bytes = trimmed.parse::<u64>().ok()?;
    (bytes > 0 && bytes < CGROUP_UNLIMITED_FLOOR).then_some(bytes)
}

pub fn parse_meminfo_total_bytes(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib = line.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    kib.checked_mul(1024)
}

pub fn effective_ram_bytes_from(
    cgroup_v2: Option<&str>,
    cgroup_v1: Option<&str>,
    meminfo: Option<&str>,
) -> Option<u64> {
    [
        cgroup_v2.and_then(parse_cgroup_memory_limit),
        cgroup_v1.and_then(parse_cgroup_memory_limit),
        meminfo.and_then(parse_meminfo_total_bytes),
    ]
    .into_iter()
    .flatten()
    .min()
}

pub fn effective_ram_bytes() -> Option<u64> {
    let v2 = std::fs::read_to_string("/sys/fs/cgroup/memory.max").ok();
    let v1 = std::fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").ok();
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok();
    effective_ram_bytes_from(v2.as_deref(), v1.as_deref(), meminfo.as_deref())
}

pub fn engram_ram_resident_for(ram_bytes: Option<u64>) -> bool {
    ram_bytes.is_some_and(|b| b >= ENGRAM_RAM_MIN_BYTES)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reasoning {
    /// Leave llama-server at the model's default thinking policy (on for Qwen4).
    #[default]
    Default,
    Off,
    On,
    Auto,
}
impl Reasoning {
    pub const VALID: &'static str = "off, on, auto";
    pub fn parse(s: &str) -> std::result::Result<Self, String> {
        match s {
            "" => Ok(Self::Default),
            "off" => Ok(Self::Off),
            "on" => Ok(Self::On),
            "auto" => Ok(Self::Auto),
            _ => Err(format!("want one of {}, got {s:?}", Self::VALID)),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
    pub fn args(self) -> Vec<String> {
        match self {
            Self::Default => Vec::new(),
            Self::Off | Self::On | Self::Auto => {
                vec!["--reasoning".to_owned(), self.as_str().to_owned()]
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spec {
    Off,
    Mtp,
    Ngram,
    #[default]
    MtpNgram,
}
impl Spec {
    pub const VALID: &'static str = "off, mtp, ngram, mtp-ngram";
    pub fn parse(s: &str) -> std::result::Result<Self, String> {
        match s {
            "" => Ok(Self::default()),
            "off" => Ok(Self::Off),
            "mtp" => Ok(Self::Mtp),
            "ngram" => Ok(Self::Ngram),
            "mtp-ngram" => Ok(Self::MtpNgram),
            _ => Err(format!("want one of {}, got {s:?}", Self::VALID)),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Mtp => "mtp",
            Self::Ngram => "ngram",
            Self::MtpNgram => "mtp-ngram",
        }
    }
    pub fn extra_vram_mib(self) -> i64 {
        match self {
            Self::Mtp | Self::MtpNgram => MTP_VRAM_MIB,
            Self::Off | Self::Ngram => 0,
        }
    }
    pub fn args(self) -> Vec<String> {
        let (kind, mtp, ngram) = match self {
            Self::Off => return Vec::new(),
            Self::Mtp => ("draft-mtp", true, false),
            Self::Ngram => ("ngram-mod", false, true),
            Self::MtpNgram => ("draft-mtp,ngram-mod", true, true),
        };
        let mut args = vec!["--spec-type".to_owned(), kind.to_owned()];
        if mtp {
            args.extend(["--spec-draft-n-max".to_owned(), MTP_DRAFT_MAX.to_string()]);
        }
        if ngram {
            for (flag, n) in [
                ("--spec-ngram-mod-n-match", NGRAM_MATCH),
                ("--spec-ngram-mod-n-min", NGRAM_MIN),
                ("--spec-ngram-mod-n-max", NGRAM_MAX),
            ] {
                args.extend([flag.to_owned(), n.to_string()]);
            }
        }
        args
    }
}

pub struct LlamaArgs {
    pub model_path: String,
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub ctx: i64,
    pub spec: Spec,
    pub engram_offload: bool,
    pub engram_ram_resident: bool,
    pub reasoning: Reasoning,
}
impl LlamaArgs {
    pub fn to_args(&self) -> Vec<String> {
        let port = self.port.to_string();
        let ctx = self.ctx.to_string();
        let mut args: Vec<String> = [
            "-m",
            &self.model_path,
            "--alias",
            &self.alias,
            "--host",
            &self.host,
            "--port",
            &port,
            "-ngl",
            "99",
            "-c",
            &ctx,
            "--parallel",
            "1",
            "-fa",
            "on",
            "-t",
            "4",
            "-tb",
            "16",
            "-b",
            "4096",
            "-ub",
            "1024",
            "--cache-type-k",
            "f16",
            "--cache-type-v",
            "f16",
            "--jinja",
            "--metrics",
            "--no-webui",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        if self.engram_offload {
            let (load_mode, lazy_mode) = if self.engram_ram_resident {
                ("none", "off")
            } else {
                ("mmap", "on")
            };
            args.extend(
                [
                    "--load-mode",
                    load_mode,
                    "--lazy-mode",
                    lazy_mode,
                    "-ot",
                    "per_layer_token_embd=CPU",
                ]
                .into_iter()
                .map(String::from),
            );
        }
        args.extend(self.reasoning.args());
        args.extend(self.spec.args());
        args
    }
}
pub fn last_line(s: &str) -> String {
    let lines = s.trim().lines().collect::<Vec<_>>();
    lines
        .iter()
        .rev()
        .find(|l| l.contains("error") || l.contains("fail"))
        .or_else(|| lines.last())
        .copied()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub struct Proc {
    pub pid: u32,
    pub exited: oneshot::Receiver<Result<()>>,
}

async fn drain(
    r: impl AsyncRead + Unpin,
    logs: LogSource,
    tag: Option<&'static str>,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        let line = if let Some(tag) = tag {
            format!("[{tag}] {line}")
        } else {
            line
        };
        logs.write(format!("{line}\n").as_bytes());
        if tag.is_some() {
            println!("{line}");
        }
    }
    Ok(())
}

pub fn start_process(
    program: &Path,
    args: &[String],
    env: &[(String, String)],
    logs: LogSource,
    tag: Option<&'static str>,
    kill: CancellationToken,
) -> Result<Proc> {
    if kill.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let pid = child.id().expect("new child has a PID");
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, exited) = oneshot::channel();
    tokio::spawn(async move {
        let out = tokio::spawn(drain(stdout, logs.clone(), tag));
        let err = tokio::spawn(drain(stderr, logs, tag));
        let status = tokio::select! {
            status = child.wait() => status,
            () = kill.cancelled() => { let _ = child.start_kill(); child.wait().await }
        };
        // Drain before publishing completion, so the last error line is available to the runner.
        let _ = tokio::join!(out, err);
        let result = status.map_err(Error::from).and_then(|status| {
            if status.success() {
                Ok(())
            } else if let Some(code) = status.code() {
                Err(Error::msg(format!("exit status {code}")))
            } else {
                use std::os::unix::process::ExitStatusExt;
                Err(Error::msg(format!(
                    "signal: {}",
                    status.signal().unwrap_or_default()
                )))
            }
        });
        let _ = tx.send(result);
    });
    Ok(Proc { pid, exited })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LogRing;
    use std::{sync::Arc, time::Duration};
    #[test]
    fn clean_env() {
        let keys = [
            "LLAMA_ARG_HOST",
            "LOBO_MODEL_SSH_KEY",
            "LOBO_API_KEY",
            "LLAMA_API_KEY",
            "RUNPOD_API_KEY",
            "CONTAINER_API_KEY",
            "CF_TUNNEL_TOKEN",
            "LD_LIBRARY_PATH",
            "PATH",
            "HOME",
        ];
        let input = keys.map(|k| {
            (
                k.to_owned(),
                if k == "PATH" { "/bin" } else { "/root" }.to_owned(),
            )
        });
        assert_eq!(
            CleanEnv::filter(input),
            [
                ("PATH".into(), "/bin".into()),
                ("HOME".into(), "/root".into())
            ]
        );
    }
    #[test]
    fn llama_args() {
        let m = lobo_proto::catalog::get("qwen4-q4").unwrap();
        let path = format!("/models/{}", m.file);
        assert_eq!(
            LlamaArgs {
                model_path: path.clone(),
                alias: m.alias.clone(),
                host: "127.0.0.1".into(),
                port: 8080,
                ctx: 65536,
                spec: Spec::Off,
                engram_offload: false,
                engram_ram_resident: false,
                reasoning: Reasoning::Default,
            }
            .to_args(),
            [
                "-m",
                &path,
                "--alias",
                &m.alias,
                "--host",
                "127.0.0.1",
                "--port",
                "8080",
                "-ngl",
                "99",
                "-c",
                "65536",
                "--parallel",
                "1",
                "-fa",
                "on",
                "-t",
                "4",
                "-tb",
                "16",
                "-b",
                "4096",
                "-ub",
                "1024",
                "--cache-type-k",
                "f16",
                "--cache-type-v",
                "f16",
                "--jinja",
                "--metrics",
                "--no-webui"
            ]
        );
        let with_engram_mmap = LlamaArgs {
            model_path: path.clone(),
            alias: m.alias.clone(),
            host: "127.0.0.1".into(),
            port: 8080,
            ctx: 65536,
            spec: Spec::Off,
            engram_offload: true,
            engram_ram_resident: false,
            reasoning: Reasoning::Default,
        }
        .to_args();
        assert!(with_engram_mmap.ends_with(&[
            "--load-mode".into(),
            "mmap".into(),
            "--lazy-mode".into(),
            "on".into(),
            "-ot".into(),
            "per_layer_token_embd=CPU".into(),
        ]));
        let with_engram_ram = LlamaArgs {
            model_path: path,
            alias: m.alias.clone(),
            host: "127.0.0.1".into(),
            port: 8080,
            ctx: 65536,
            spec: Spec::Off,
            engram_offload: true,
            engram_ram_resident: true,
            reasoning: Reasoning::Off,
        }
        .to_args();
        assert!(with_engram_ram.ends_with(&[
            "--load-mode".into(),
            "none".into(),
            "--lazy-mode".into(),
            "off".into(),
            "-ot".into(),
            "per_layer_token_embd=CPU".into(),
            "--reasoning".into(),
            "off".into(),
        ]));
    }
    #[test]
    fn host_ram_guard_selects_engram_residency_safely() {
        let gib = |n: u64| n * 1024 * 1024 * 1024;
        // 62 GB cgroup v2 limit on a 503 GiB host -> uses minimum (62 GB >= 48 GiB -> RAM resident).
        let ram = effective_ram_bytes_from(
            Some("61999996928\n"),
            None,
            Some("MemTotal:       528103796 kB\nMemFree: 100 kB\n"),
        );
        assert_eq!(ram, Some(61_999_996_928));
        assert!(engram_ram_resident_for(ram));
        // Tight 32 GiB cgroup v2 container on 503 GiB host -> falls back to mmap+lazy.
        let tight = effective_ram_bytes_from(
            Some(&format!("{}\n", gib(32))),
            None,
            Some("MemTotal:       528103796 kB\n"),
        );
        assert_eq!(tight, Some(gib(32)));
        assert!(!engram_ram_resident_for(tight));
        // Uncapped cgroup v2 ("max") and v1 sentinel (~8 EiB) -> uses /proc/meminfo.
        let uncapped = effective_ram_bytes_from(
            Some("max\n"),
            Some("9223372036854771712\n"),
            Some("MemTotal:       67108864 kB\n"),
        );
        assert_eq!(uncapped, Some(gib(64)));
        assert!(engram_ram_resident_for(uncapped));
        // Cgroup v1 real 40 GiB cap beats 64 GiB MemTotal -> falls back to mmap+lazy.
        let v1_cap = effective_ram_bytes_from(
            None,
            Some(&format!("{}\n", gib(40))),
            Some("MemTotal:       67108864 kB\n"),
        );
        assert_eq!(v1_cap, Some(gib(40)));
        assert!(!engram_ram_resident_for(v1_cap));
        // Exact boundary (48 GiB) and unknown (None).
        assert!(engram_ram_resident_for(Some(ENGRAM_RAM_MIN_BYTES)));
        assert!(!engram_ram_resident_for(Some(ENGRAM_RAM_MIN_BYTES - 1)));
        assert!(!engram_ram_resident_for(None));
    }
    #[test]
    fn reasoning_parse_and_args() {
        assert_eq!(Reasoning::parse(""), Ok(Reasoning::Default));
        assert!(Reasoning::Default.args().is_empty());
        for (raw, mode) in [
            ("off", Reasoning::Off),
            ("on", Reasoning::On),
            ("auto", Reasoning::Auto),
        ] {
            assert_eq!(Reasoning::parse(raw), Ok(mode));
            assert_eq!(mode.args(), ["--reasoning", raw]);
        }
        assert!(
            Reasoning::parse("bogus")
                .unwrap_err()
                .contains(Reasoning::VALID)
        );
    }
    #[test]
    fn spec_args() {
        let ngram = [
            "--spec-ngram-mod-n-match",
            &NGRAM_MATCH.to_string(),
            "--spec-ngram-mod-n-min",
            &NGRAM_MIN.to_string(),
            "--spec-ngram-mod-n-max",
            &NGRAM_MAX.to_string(),
        ]
        .map(String::from);
        let mtp = ["--spec-draft-n-max", &MTP_DRAFT_MAX.to_string()].map(String::from);
        let with = |kind: &str, parts: &[&[String]]| {
            let mut v = vec!["--spec-type".to_owned(), kind.to_owned()];
            parts.iter().for_each(|p| v.extend_from_slice(p));
            v
        };
        for (spec, want) in [
            (Spec::Off, Vec::new()),
            (Spec::Mtp, with("draft-mtp", &[&mtp])),
            (Spec::Ngram, with("ngram-mod", &[&ngram])),
            (Spec::MtpNgram, with("draft-mtp,ngram-mod", &[&mtp, &ngram])),
        ] {
            assert_eq!(spec.args(), want, "{spec:?}");
        }
    }
    #[test]
    fn spec_parse() {
        assert_eq!(Spec::parse(""), Ok(Spec::default()));
        for spec in [Spec::Off, Spec::Mtp, Spec::Ngram, Spec::MtpNgram] {
            assert_eq!(Spec::parse(spec.as_str()), Ok(spec));
        }
        for bad in ["MTP", "bogus", " off"] {
            assert!(Spec::parse(bad).unwrap_err().contains(Spec::VALID), "{bad}");
        }
    }
    #[test]
    fn llama_args_with_spec() {
        let args = |spec| LlamaArgs {
            model_path: "/models/m.gguf".into(),
            alias: "a".into(),
            host: "127.0.0.1".into(),
            port: 8080,
            ctx: 65536,
            spec,
            engram_offload: false,
            engram_ram_resident: false,
            reasoning: Reasoning::Default,
        };
        let mut want = args(Spec::Off).to_args();
        want.extend(Spec::MtpNgram.args());
        assert_eq!(args(Spec::MtpNgram).to_args(), want);
    }
    #[test]
    fn last_line() {
        for (s, want) in [
            (
                "Available devices:\n  ggml_metal_init: error: failed\n  done\n",
                "ggml_metal_init: error: failed",
            ),
            ("a\n b \n", "b"),
            ("one line", "one line"),
            ("", ""),
        ] {
            assert_eq!(super::last_line(s), want);
        }
    }
    #[tokio::test]
    async fn start_process() {
        let logs = Arc::new(LogRing::new(10));
        let p = super::start_process(
            Path::new("/bin/sh"),
            &["-c".into(), "echo hi; exit 3".into()],
            &[],
            logs.clone(),
            None,
            CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            p.exited.await.unwrap().unwrap_err().to_string(),
            "exit status 3"
        );
        assert_eq!(logs.tail(1), ["hi"]);
    }
    #[tokio::test]
    async fn start_process_tags_lines() {
        let logs = Arc::new(LogRing::new(10));
        let p = super::start_process(
            Path::new("/bin/sh"),
            &["-c".into(), "echo hi".into()],
            &[],
            logs.clone(),
            Some("llama"),
            CancellationToken::new(),
        )
        .unwrap();
        p.exited.await.unwrap().unwrap();
        assert_eq!(logs.tail(1), ["[llama] hi"]);
    }
    #[tokio::test]
    async fn start_process_does_not_inherit_parent_env() {
        let logs = Arc::new(LogRing::new(100));
        let p = super::start_process(
            Path::new("/usr/bin/env"),
            &[],
            &[("A".into(), "1".into())],
            logs.clone(),
            None,
            CancellationToken::new(),
        )
        .unwrap();
        p.exited.await.unwrap().unwrap();
        assert_eq!(logs.tail(100), ["A=1"]);
    }
    #[tokio::test]
    async fn start_process_kill_token_kills() {
        let token = CancellationToken::new();
        let p = super::start_process(
            Path::new("/bin/sleep"),
            &["30".into()],
            &[],
            Arc::new(LogRing::new(10)),
            None,
            token.clone(),
        )
        .unwrap();
        token.cancel();
        let error = tokio::time::timeout(Duration::from_secs(2), p.exited)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.to_string(), "signal: 9");
    }
}
