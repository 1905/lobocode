# lobocode (Sunset — Moved to [Icepick](https://github.com/1905/icepick))

> **This repository is archived and no longer maintained.**
>
> Development has moved to **[Icepick](https://github.com/1905/icepick)** — a ground-up native Rust/GPUI desktop app, CLI, and custom `llama.cpp` CUDA engine for macOS, Linux, and Windows (MIT License).
>
> - **Repository:** [github.com/1905/icepick](https://github.com/1905/icepick)
> - **Downloads:** [github.com/1905/icepick/releases](https://github.com/1905/icepick/releases)
> - **Homebrew:** `brew install --cask 1905/tap/icepick` (or `brew install 1905/tap/icepick` for CLI)

---

<details>
<summary>Original archived README</summary>

# lobocode

Run **Qwen4-35B-A3B abliterated** (huihui-ai, Unsloth `UD-Q4_K_XL`) on a rented RunPod, Vast or Lium GPU from the standalone Mac app. Get an OpenAI-compatible API through a private SSH connection. Local inference is not supported.

**Mac app 0.2.5:** cloud-only, standalone, Apple Silicon. [Download the DMG](https://github.com/1905/lobocode/releases/download/app-v0.2.5/lobocode.dmg). The optional CLI 0.2.0 (Rust) installs through Homebrew: `brew install 1905/tap/lobo`. Screenshots with performance numbers show sample data, not benchmark results.

The only supported model is `qwen4-q4` (huihui-ai Qwen4-35B-A3B abliterated, Unsloth `UD-Q4_K_XL`: 24.7 GB MoE+MTP weights in VRAM + 11.5 GB Engram table offloaded via mmap/lazy-mode). It runs only on a rented RunPod, Vast or Lium GPU. The app, the Rust CLI and its configuration form accept no other model and no local run. Each new start resolves the latest public `latest-qwen4-q4` image. The thin image downloads verified weights at boot. Broader telemetry acceptance remains pending.

<p align="center">
  <img src="assets/panel_boot.png" width="340" alt="booting: rent, image pull, private connection, GPU check and verified model download">
  <img src="assets/panel_ready.png" width="340" alt="ready: endpoint, api key, 45 tok/s, VRAM, idle-kill timer, stop">
</p>

## TL;DR

- **What:** start a 5090 on RunPod, Vast.ai or Lium.io from the standalone Mac app or optional CLI. The app connects through private SSH at `http://127.0.0.1:8933/v1`. No domain or bucket is required.
- **Output speed (qwen38-q6, RTX 5090, image 0.2.5):** 102 tok/s on free prose, 148 on code, 212–242 on answers from a 25k-token document and 504 on code edits. Before speculative decoding it was 50–56 tok/s. See [speculative decoding](docs/speculative-decoding.md).
- **Historical Qwen3.5 cloud check:** 47,000 uncached input tokens at 2,186.7 prompt tok/s; first content after 24.04 seconds.
- **Historical Qwen3.5 startup:** the TUI reached Ready in 230.178 seconds. Mac Ready occurred between about 21m11s and 22m30s after the Start capture. The provider still reported downloading at 15 minutes. No transfer-byte progress or cache-hit evidence was captured.
- **Observed test rates:** $0.69/h and $0.99/h. Available prices vary. Default shutdown limits are 30 minutes idle and 12 hours maximum life.
- **Safe to forget:** the pod kills itself. Your account keys never leave your laptop.

With the optional CLI (`brew install 1905/tap/lobo`):

```sh
lobo config       # configure provider and API keys
lobo up           # start qwen4-q4 on RunPod, Vast or Lium
lobo status       # inspect the running GPU
lobo down         # deletes all lobo instances on configured providers
```

The app's Stop button targets its recorded runtime. The CLI's `down` command retains its broader all-provider behavior.

## Install

The desktop app installs from its DMG and does not require the CLI. Install the optional CLI 0.2.0 separately through Homebrew. It is the Rust CLI and uses the same core as the app. [Download Mac app 0.2.5](https://github.com/1905/lobocode/releases/download/app-v0.2.5/lobocode.dmg), open the DMG, and drag **lobocode** to **Applications**. Requires Apple Silicon and macOS 13 or later. The app is ad-hoc signed and is not notarized.

**Published CLI through Homebrew** (macOS, Linux):

```sh
brew install 1905/tap/lobo
```

**Rust development build** (Rust from `rust-toolchain.toml`):

```sh
git clone https://github.com/1905/lobocode && cd lobocode
make rust-build-lobo # → bin/lobo-rs; does not replace the installed CLI
make install-mac    # optional: the menu bar app → /Applications/lobocode.app
make zgx-tools     # once: zgx and luau-lsp for make app-test / app-lint
```

The source still contains the legacy Go CLI and its `make install` target. Homebrew installs the Rust CLI.

Open **Settings → Cloud**, enter a RunPod, Vast or Lium API key, save, and start `qwen4-q4`. An unavailable image fails before rental. Updating the app does not install or replace the optional CLI.

## What you need

**Mac app:** Apple Silicon and macOS 13 or later. Model weights and inference run on the cloud GPU. The app has no local model mode.

**In the cloud:**
- A **RunPod**, **Vast.ai** or **Lium.io** API key. One is enough.
- **OpenSSH** on the client computer. macOS includes it; Linux needs the `openssh-client` package.

`lobo config` asks for what your choice needs and writes `~/.config/lobo/config.env`.

New Rust configurations use a private SSH connection. Lobocode creates its own keys, checks the server identity, and forwards requests automatically. No domain, Cloudflare tunnel account, or connection subscription is required. GPU and provider bandwidth charges still apply.

The connection survives closing the app or finishing `lobo up`. It reconnects after a network interruption. The endpoint works only on that computer. Stop deletes the instance and closes the connection.

Existing complete domain/token configurations keep their public connection. Select **use private connection** in Cloud Settings, or set `LOBO_CONNECTION=ssh`, before the next start. The SSH mode needs the matching cloud agent, which the public image includes. The Rust CLI remains unreleased.

The GPU pulls a public Docker image with the agent, inference runtime and SSH server. The agent downloads verified model chunks at startup. No private bucket or developer credential is required.

Every new cloud start looks up the current `latest-qwen4-q4` tag and sends its exact digest to the provider. The app version does not select the image version. If the registry lookup fails, startup fails before renting; it does not reuse an older image.

## Use

| Command | What it does |
|---|---|
| `lobo up` | Rent a 5090, show boot progress, print the endpoint when ready. |
| `lobo status` | Live dashboard: cost, GPU, tok/s, idle-kill timer. |
| `lobo test` | Streamed chat + tool call against the live API. |
| `lobo logs` | Last agent, llama-server and tunnel log lines. |
| `lobo down` | Delete every `lobo` pod on every configured provider. Nothing else. |

Useful flags for `lobo up`: `--provider vast`, `--ctx 16384`, `--idle-min 10`, `--max-life 4h`.

Vast retired its v0 instance list (`GET /api/v0/instances/` returns HTTP 410). The Mac app and the CLI list through `/api/v1/instances/`.

A failed start rents another GPU automatically, up to 10 attempts. Each attempt shows its reason, for example `attempt 2/10 failed: download below 100 MB/s; renting another pod`. The failed pod is deleted first. After 10 attempts, the start stops with the last reason. When the provider has no free GPU, the next attempt waits 30 seconds.

The terminal dashboard updates in place. Press `q` to leave status; press `q` or Ctrl-C during startup to cancel and wait for cleanup. Short terminals use a compact layout that retains metrics, shutdown timers and the quit hint. The real RunPod check confirmed Ready and status fit 80 columns. Some startup detail lines still clip at that width.

## Local inference

Local inference code and commands are removed from the Rust app and CLI. Explicit local starts are rejected. Saved local preferences migrate to a configured cloud provider. Existing model files and local processes are left untouched. The released Homebrew CLI is the older Go build; its local mode and `q6`/`q8` models are unsupported.

## Menu bar app (macOS)

<img src="assets/menubar_ready.png" height="28" alt="menu bar: green, 45 t/s">

Start, watch the boot, copy the endpoint and key, see tok/s and spend, stop. The app uses the same Rust core and config file as the CLI. It manages only cloud GPUs; it does not download or load local model weights. Opening the app shows a native window, so it works when a full menu bar hides the item behind the notch.

Windows use native macOS title bars and rounded corners. Each view fits without scrolling. Settings groups controls into Cloud, Defaults and Clients tabs. The actual hosted app passed cloud Start, Ready, a direct reply, Stop and Off without scrolling; rounded corners were visible. Drag, Dock and Command-Tab behavior remain unverified.

The Mac cloud request used 25 uncached input tokens and returned the expected `4` in two output tokens. First content took 1.107 seconds. Ready displayed 22.8 / 31.8 GB of GPU memory. The idle gauges showed `0 / 0` after the reply; live rate updates were not verified. Owned pod/tunnel cleanup, native Quit and preference restoration passed. Loading-memory progression remains unfinished. Live OpenCode integration remains unverified. These measurements used the historical Qwen3.5 model, not the current model.

The [standalone DMG](https://github.com/1905/lobocode/releases/download/app-v0.2.5/lobocode.dmg) contains only the app. For development, `make install-mac` builds the app and `make dmg` creates `bin/lobocode.dmg`.

- The app is not notarized. If macOS blocks the first open, go to System Settings → Privacy & Security → **Open Anyway**. Or run `xattr -dr com.apple.quarantine /Applications/lobocode.app`.

<details><summary>Settings: Cloud, Defaults and Clients</summary>
<p><img src="assets/settings_cloud.png" width="520" alt="Cloud settings: provider keys, private SSH, API key and cloud port"></p>
<p><img src="assets/settings_defaults.png" width="520" alt="Cloud defaults: model, context size and shutdown limits"></p>
<p><img src="assets/settings_clients.png" width="520" alt="Clients: configure OpenCode after the cloud runtime is Ready"></p>
</details>

## Startup diagnostics

<p><img src="assets/panel_setup_logs.png" width="340" alt="Native Mac setup view with the Logs control"></p>

Use **logs** in the app footer to reveal the persistent diagnostic file. The default path is `~/.config/lobo/config.app-logs/app.jsonl`. A custom app config has its own adjacent log directory. Logs include the app version, session, timestamps, selected provider/model, instance identity, startup checks, failures and cleanup outcomes. Credentials and request content are excluded. Each log is limited to 2 MiB; the app retains three older files.

During startup, the app shows the age of the last backend update. A missing update does not establish that the container is running. The app checks the selected provider instance before the agent connects and reports confirmed deletion. Provider errors remain unknown status. Startup timeout requests cancellation; unconfirmed cleanup blocks another Start and exposes Retry Stop. A logging failure is shown in the app.

## OpenCode

In the Mac app, wait for **Ready**, then select **OpenCode…** or open **Settings → Clients**. Confirm the displayed config file. Use **choose existing config…** for a different JSON or JSONC file. The app does not require the CLI or an OpenCode subprocess.

Leave **Use Lobocode by default** checked to set the default model and agent. Clear it to preserve existing defaults. Select **Configure/Repair**, then restart OpenCode. Project settings can override the selected file.

Setup authenticates the active endpoint and uses the running model and context limit. It preserves comments, unrelated providers and custom agent settings. Changed files receive a private backup; the API key stays in a private referenced file. An unchanged repair creates no extra files. Authentication or validation failure prevents replacement.

The app configures the `lobo` provider for its active cloud runtime. Existing provider restrictions remain in place and appear as warnings. A new `lobo` agent enables core coding tools and disables MCP tool and skill access. Existing custom agent controls remain unchanged.

The optional CLI retains its separate export command: `lobo gen-api-key` writes `opencode.lobo.json` for manual merging. It is not required for app setup. The settings screenshots show native test fixtures.

## Pod image

The GPU image contains the agent, inference runtime and SSH server. The only build target is `thin`, which is also the default. Model weights download at startup. Retired Q6/Q8 image packaging and shard loaders are removed.

The model list comes from `crates/lobo-proto/catalog.json`. The catalog contains only `qwen4-q4` (huihui-ai Qwen4-35B-A3B abliterated, Unsloth `UD-Q4_K_XL`). The default image is `ghcr.io/1905/lobocode:latest-qwen4-q4`. To test another build, set `LOBO_IMAGE` (Settings → Defaults → pod image) to `ghcr.io/<owner>/<name>:<tag>` or `ghcr.io/<owner>/<name>@sha256:<digest>`; an empty value restores the default. A tag that the registry does not resolve fails the start with `cannot resolve GPU image <image>` before any rental. An old `LOBO_IMAGE_REPO=<owner>/<name>` still selects `ghcr.io/<owner>/<name>:latest-qwen4-q4`; the next save from Settings replaces it with `LOBO_IMAGE`.

The app resolves the tag again before each new start. The provider receives `ghcr.io/<owner>/<name>@sha256:<digest>`, by default `ghcr.io/1905/lobocode@sha256:<digest>`. It may reuse identical layers, but cannot substitute an older image digest. A digest reference is passed through without a registry request.

`qwen4-q4` runs from a thin image (Dockerfile target `thin`) without weights and downloads its two GGUF shards (24.72 GB MoE+MTP shard in VRAM + 11.52 GB Engram shard offloaded to CPU/SSD via `--load-mode mmap --lazy-mode on -ot per_layer_token_embd=CPU`, 36.24 GB total). When per-chunk hashes are pinned in the catalog, the agent downloads 256 MiB chunks from `{LOBO_MODEL_BASE_URL}/models/{sha256}/{nnn}` with Hugging Face byte-range fallback; otherwise it downloads parallel byte ranges directly from Hugging Face (`https://huggingface.co/<repo>/resolve/main/<file>`) and verifies the complete SHA-256 of each shard against the catalog. It starts 4 parallel streams, adds 4 per 5 s window while aggregate throughput rises by at least 10 %, and stops at the cap from the control plane (default 32). A stream that is far slower than the rest restarts once per chunk. The hidden `--conns` option overrides the cap; values below 2 are rejected. The slow-host check (`LOBO_MIN_MBPS`) uses the rate over the last 5 s before the 20 s check. No user needs a token to download.

Chunk publication uses the hidden command `lobo publish-model <ID> --file <PATH>` on the authorized Linux build host with the owner's R2 credentials. Pin the resulting hashes in `crates/lobo-proto/catalog.json`. Before publishing a thin image, check that all chunks are available and verify the first and last chunk hashes. Build Dockerfile target `thin`, smoke-test its agent and SSH runtime, then promote its verified digest to `latest-<id>`. Never promote a thin image to the legacy `latest-q6` or `latest-q8` tags. The `qwen38-q6` chunks were published by the contributor; this repository holds no R2 secrets for them.

For CLI development only, an explicit image override is available:

```sh
lobo up --image ghcr.io/1905/lobocode@sha256:<digest>
```

The agent starts `llama-server` with speculative decoding: the MTP head of the GGUF plus n-gram lookup in the context (`LOBO_SPEC`, default `mtp-ngram`; see [speculative decoding](docs/speculative-decoding.md)).

Normal starts ignore old `LOBO_POD_IMAGE`, bucket and model-source settings. The obsolete `--release`, `--source` and debug `--ssh` options return an error before rental.

The image pull transfers the runtime, then the agent downloads 36.2 GB of model shards. The default startup limit is 40 minutes. A host that cannot start the container within 30 minutes is removed; this covers the image pull. The model download runs after the container starts and falls under the 40-minute limit. Cancellation also removes the owned instance.

A new GPU host may need to download every image layer and model chunk. Cached layers or chunks are not guaranteed.

## Config reference

The table describes the Rust app and CLI configuration. Starts use only RunPod, Vast or Lium and only `qwen4-q4`. CLI 0.2.0 and later read the same configuration as the app. The legacy Go CLI 0.1.0 accepts only `q6` and `q8` for `LOBO_MODEL`.

`~/.config/lobo/config.env`, plain `KEY=value`, mode 600. Only this file is read. The shell environment is never used. A flag beats the file, and the file beats the built-in default.

| Key | Flag | Default |
|---|---|---|
| `LOBO_PROVIDER` (runpod, vast, lium) | `--provider` | runpod |
| `LOBO_CONNECTION` (ssh only; a saved `cloudflare` is ignored and rewritten on save) | | ssh |
| `LOBO_CLOUD_PORT` (control API on port + 1) | | 8933 |
| `LOBO_MODEL` (qwen4-q4 only; saved q6/q8/qwen38-q6 values migrate on load and save) | | qwen4-q4 |
| `LOBO_MODEL_BASE_URL` (base URL of the model chunks; https only, trailing slash ignored; shown unmasked by `lobo config show`) | | `https://models.stealthcopilot.io` |
| `LOBO_IMAGE` (GHCR image, `ghcr.io/<owner>/<name>:<tag>` or `@sha256:<digest>`; replaces `LOBO_IMAGE_REPO`) | `--image` (CLI, passed as is) | `ghcr.io/1905/lobocode:latest-qwen4-q4` |
| `LOBO_CTX` | `--ctx` | 65536 |
| `LOBO_IDLE_MIN` | `--idle-min` | 30 |
| `LOBO_MAX_HOURS` | `--max-life` | 12 |
| `LOBO_CLOUD` (secure: datacenter first, community fallback; community: community hosts only) | `--cloud` | secure |
| `LOBO_MIN_MBPS` (minimum advertised Vast/Lium host speed, MB/s; also the agent's measured-rate gate during model download: rate over the last ~5 s before the 20 s check, a slower host is replaced) | `--min-mbps` | 100 |
| `LOBO_VAST_MAX_DPH` | | 1.20 |
| `LOBO_LIUM_MAX_DPH` | | 1.20 |

The app and CLI connect only through private SSH. They select RunPod hosts with public TCP mappings, Vast hosts with direct ports, and Lium executors with mapped SSH ports. The Cloudflare tunnel connection is removed: `LOBO_DOMAIN` and `CF_TUNNEL_TOKEN` are ignored, and the token is never sent to a pod. The values stay in an existing file until you delete them.

## Safety

- **Idle kill:** 30 min without requests on RunPod and Vast. **Hard expiry:** fixed at create time, 12 h by default.
- On RunPod and Vast, the pod deletes itself with a pod-scoped key that the provider injects. On Lium, no delete credential enters the pod: server-side `termination_hours` enforces the hard lifetime, and earlier shutdown requires `Stop` in the app or `lobo down`. Your account keys stay on the laptop.
- Failed starts are replaced automatically: container never started, broken CUDA, unavailable VRAM, slow download, a GPU that another workload keeps above 50 % for 35 s while the weights download, an agent error or a pod that disappeared. At most 10 attempts, within the startup limit.
- On Vast, a machine that did not reach Ready (a failed or cancelled start) is not rented again until the app restarts, even through another offer on the same machine. A machine that reached Ready stays available. The start log names each skipped offer and its machine. The CLI keeps this list for one `lobo up`.

## Development

| Area | Source | Checks |
|---|---|---|
| Shared protocol | `crates/lobo-proto` | `make rust-test` |
| Pod agent and shared core | `crates/lobo-agent`, `crates/lobo-core` | `make rust-test rust-lint` on Feesh |
| Rust CLI and TUI | `crates/lobo-cli` | `cargo test -p lobo-cli --test tui_parity` |
| Native app | `app/src`, `app/ui` (Luau) | `make app-test`, `make app-lint` |
| Native UI smoke | `app/tests/host_ui.rs` | `make app-test` (legacy setup, refused local provider, settings save, OpenCode picker) |

The app calls the shared Rust core directly and does not bundle the CLI. Go source and frozen compatibility fixtures remain until cutover.

Use the development Mac for source edits and orchestration. Run Linux builds and backend/lifecycle checks on Feesh. Build and test the macOS app on Air. GitHub Actions is disabled; this repository has no build or release workflows. Live GPU checks require authorization. `make release` publishes an agent; it is not a local build command.

Image builds no longer download or package retired model weights. Build the image on the Linux AMD64 build host and verify its runtime before publication.

App releases use an `app-vX.Y.Z` tag at the exact tested `master` commit. Run workspace tests on Feesh and app tests plus native fresh/legacy setup smoke on Air. Check anonymous access to `latest-qwen4-q4` before publishing the DMG, checksums and source receipt. Build the standalone DMG on Air with `make dmg`; do not bundle or replace the optional CLI.

CLI releases require separate authorization. A CLI release uses a `vX.Y.Z` tag. Build the two macOS archives on Air and the two static Linux musl archives on Feesh (`cargo zigbuild`). Publish them with `checksums.txt`, then update `lobo.rb` in `1905/homebrew-tap`. GitHub Actions and goreleaser publishing are not used. Image publication is separate from normal app startup. End users always resolve the current public image at each new start.

Maintainers must make the `1905/lobocode` container package public before release acceptance. New GHCR packages default to private. The anonymous-access check deliberately fails until visibility is public. End users do not need a GitHub account or registry credentials. See [GitHub's container registry documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).

</details>
