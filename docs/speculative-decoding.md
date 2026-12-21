# Speculative decoding and runtime tuning (`qwen4-q4`)

The pod agent starts `llama-server` (`ghcr.io/ggml-org/llama.cpp:server-cuda-b13537`) on `qwen4-q4` (`huihui-ai/Huihui-Qwen4-35B-A3B-abliterated-GGUF`, Unsloth `UD-Q4_K_XL`: 24.72 GB MoE+MTP shard in VRAM + 11.52 GB Engram shard offloaded to CPU) with speculative decoding and RTX 5090 runtime tuning verified empirically on 2026-12-21.

The model's built-in MTP head proposes up to 2 tokens (`MTP_DRAFT_MAX = 2`), paired with context n-gram lookup (`24/48/64`). `llama-server` keeps a draft token only when the target samples the same token itself. Weights and quantization do not change.

The flags come from `LlamaArgs::to_args()` and `Spec::args()` in `crates/lobo-agent/src/process.rs`:

```
-t 4 -tb 16 -b 4096 -ub 1024
--cache-type-k f16 --cache-type-v f16
-ot per_layer_token_embd=CPU
# RAM-resident Engram when effective host/cgroup RAM >= 48 GiB:
--load-mode none --lazy-mode off
# Safe fallback when effective host/cgroup RAM < 48 GiB:
--load-mode mmap --lazy-mode on
--spec-type draft-mtp,ngram-mod --spec-draft-n-max 2
--spec-ngram-mod-n-match 24 --spec-ngram-mod-n-min 48 --spec-ngram-mod-n-max 64
```

Why each lever was kept (and what was dropped):
- **`--load-mode none --lazy-mode off` (guarded by `effective_ram >= 48 GiB`)**: preloads the 11.52 GB Engram shard into host RAM, eliminating cold Engram page faults during prefill and decode while safely falling back to `mmap + lazy on` on `< 48 GiB` containers to prevent cgroup OOM kills.
- **`-t 4 -tb 16`**: stops `llama-server` from auto-spawning 128+ CPU threads on dual-socket cloud hosts during CPU Engram `GET_ROWS` gather (cutting 24.7k-token W4 prefill time dramatically).
- **`-b 4096 -ub 1024`**: doubles prefill micro-batch size over the default 512 without the decode regression seen at `-ub 2048`.
- **`--cache-type-k f16 --cache-type-v f16`**: replaces `q8_0` KV cache (`+818 MiB` VRAM, still leaving `6.21 GiB` free on a 32 GiB RTX 5090 at ctx 65,536). Removing `q8_0` KV quantization noise lifts both decode throughput and MTP/n-gram acceptance.
- **`draft-mtp,ngram-mod` with `MTP_DRAFT_MAX = 2` and default `24/48/64`**: kept after testing `mtp1`, `mtp3`, `--spec-draft-p-min 0.5`, tighter n-gram `16/24/48`, and DFlash2 (`hc_mean` and `attn_input`-patched `attn_mix`), all of which regressed prose or cold single-turn speed relative to `mtp2-ng`.

Peak VRAM on an RTX 5090 (`32,607 MiB`) at ctx 65,536 is `26,248 MiB` (`6,359 MiB` free), safely inside the agent's `27,669 MiB` free-VRAM boot check (`min_free_mib(vram_bytes) + MTP_VRAM_MIB`).

## Switches

- `LOBO_SPEC`: `mtp-ngram` (default), `mtp`, `ngram`, `off`. Any other value stops the agent with a config error.
- `LOBO_REASONING`: empty (default — preserves Qwen4 thinking ON per `77cc10e`), `off`, `on`, `auto`.

## Results, 2026-12-21 (`qwen4-q4` on RTX 5090, same SECURE pod)

Measured apples-to-apples on the same RTX 5090 SECURE pod (`s98jjfd8x0m5u1`, driver `595.112.13`, 62 GB cgroup RAM, `llama.cpp b13537`, `--evict-cache` before each config, 2 reps after warmup, `--reasoning off` for clean decode comparison). Before: `c87dd40` shipped flags (`mmap+lazy`, `q8_0` KV, default `-t/-b/-ub`, `mtp2-ng`). After: combined winning stack (`>= 48 GiB` RAM-resident and `< 48 GiB` `mmap` fallback).

| Workload | Before (`c87dd40`) | After (`>=48 GiB` RAM) | Gain (RAM) | After (`<48 GiB` mmap) | Gain (mmap) |
|---|---:|---:|---:|---:|---:|
| W1 free prose, greedy (med / rep1) | 206.1 / 198.0 | **242.3 / 229.1** | **+17.6% / +15.7%** | 227.0 / 215.9 | +10.1% / +9.0% |
| W1 free prose, sampled | 216.2 | **234.3** | **+8.4%** | 223.6 | +3.4% |
| W2 Go code, greedy (med / rep1) | 296.8 / 294.4 | **386.2 / 309.4** | **+30.1% / +5.1%** | 355.4 / 293.1 | +19.7% / -0.4% |
| W2 Go code, sampled | 262.3 | **299.0** | **+14.0%** | 287.3 | +9.5% |
| W3 Rust edit (2.5k-token file) | 805.8 / 805.2 | **895.9 / 853.4** | **+11.2% / +6.0%** | 844.6 / 804.3 | +4.8% / -0.1% |
| W4 24.7k-token doc quote | 242.7 / 233.6 | **383.6 / 332.6** | **+58.0% / +42.4%** | 369.1 / 319.9 | +52.1% / +36.9% |
| W5 24k cached-prefix quote | 274.0 | **305.2** | **+11.4%** | 297.4 | +8.5% |
| W6 tool call (`tool_ok`) | 271.6 (`ok`) | **290.1 (`ok`)** | **+6.8%** | 281.8 (`ok`) | +3.8% |
| W4 cold server prefill (`prompt_ms`) | 3,634 tok/s (`6,805 ms`) | **10,825 tok/s (`2,285 ms`)** | **2.98× (-4.52 s)** | 5,287 tok/s (`4,678 ms`) | 1.45× (-2.13 s) |
| W4 cold client TTFT | 11.07 s | **5.26 s** | **-52.5%** | 9.96 s | -10.0% |
| W5 cached server prefill | 228 ms (`24,228` cached) | 239 ms (`23,716` cached) | +11 ms | 301 ms (`23,716` cached) | +73 ms |
| W5 cached client TTFT (med) | 4.40 s | 4.99 s | +0.59 s | 7.02 s | +2.62 s |
| Peak VRAM / RSS / Cold `load_s` | 25,430 / 5,644 MiB / 13.2 s | 26,248 / 15,939 MiB / 21.5 s | +818 MiB VRAM | 26,248 / 6,097 MiB / 13.4 s | +818 MiB VRAM |

Note on W5 cached prefix: `-ub 1024` aligns KV checkpoints on 1,024-token micro-batch boundaries rather than 512-token boundaries, so W5 kept `23,716` cached tokens (`1,017` uncached suffix tokens processed at `4,284 tok/s`) versus `24,228` cached tokens before (`505` uncached suffix tokens at `2,246 tok/s`), keeping server prefill nearly identical (`228 ms` vs `239 ms`).

### Thinking ON (`W1, W2, W6`, rep 1, default `LOBO_REASONING=""`)

| Workload | Before (`c87dd40`) | After (`>=48 GiB` RAM) | Gain |
|---|---:|---:|---:|
| W1 free prose | 194.6 tok/s (`ttft 0.92 s`) | **208.7 tok/s (`ttft 0.86 s`)** | **+7.3%** |
| W2 Go code | 270.7 tok/s (`ttft 1.29 s`) | **300.9 tok/s (`ttft 0.64 s`)** | **+11.2%** (`-50.4%` TTFT) |
| W6 tool call (`tool_ok`) | 284.0 tok/s (`first_answer 1.10 s`, `ok`) | **284.3 tok/s (`first_answer 1.02 s`, `ok`)** | +0.1% (`-7.3%` first answer) |

### Leave-one-out ablations (same pod, `--reasoning off`)

| Config | W1 | W2 | W3 | W4 | W5 | W6 | W4 cold prefill | VRAM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `after-combined-ram` (all kept) | **242.3** | 386.2 | 895.9 | **383.6** | 305.2 | 290.1 | **10,825 tok/s (`2,285 ms`)** | 26,248 MiB |
| `ablate-no-f16kv` (`q8_0` KV) | 214.4 | 307.6 | 840.2 | 349.7 | 267.8 | 282.3 | 10,846 tok/s (`2,280 ms`) | 25,640 MiB |
| `ablate-no-ub1024` (default `-b/-ub`) | 244.8 | 390.3 | 895.9 | 295.9 | 328.9 | 290.8 | 8,428 tok/s (`2,934 ms`) | 26,042 MiB |
| `ablate-no-threads` (default `-t/-tb`) | 243.6 | 386.3 | 896.1 | 377.8 | 308.0 | 290.0 | 7,907 tok/s (`3,128 ms`) | 26,248 MiB |

Dropping `f16` KV lost 6–20% across W1–W5, dropping `-b 4096 -ub 1024` cut W4 cold prefill by 22% (`10,825 → 8,428 tok/s`) and W4 decode by 23%, and dropping `-t 4 -tb 16` cut W4 cold prefill by 27% (`10,825 → 7,907 tok/s`) and W3 cold prefill by 43% (`6,950 → 3,976 tok/s`).

### Cold-start staging & slim image (2026-12-21, RTX 5090 pod `8zvzs7rthls2rn` + `feesh9`)

Measured on a second SECURE RTX 5090 pod (`8zvzs7rthls2rn`, 62 GB cgroup RAM) comparing the compiled `c87dd40` `lobo-agent` binary against the new `lobo-agent` binary downloading both `qwen4-q4` shards (`36.24 GB`) from scratch into a clean `/models` directory:

| Metric | Before (`c87dd40`) | After (Track 1) | Improvement |
|---|---:|---:|---:|
| Dead-CDN fallback (`models.stealthcopilot.io`) | n/a (no `chunk_sha`) | `0.065 s` per shard → HF | Instant switch |
| Download stage (`download_s` / aggregate) | `123.57 s` (`293.3 MB/s`, sequential) | **`67.90 s` (`533.7 MB/s`, 2 shards parallel)** | **-45.1% (+82.0% MB/s)** |
| Post-download verify (`verify_s`) | `77.24 s` (full re-read SHA-256) | **`0.00 s` (inline 136× 256 MiB `chunk_sha`)** | **-77.24 s (-100%)** |
| Wall-clock start → `load` stage | `205.47 s` | **`74.60 s`** | **-130.87 s (-63.7%, 2.75×)** |
| Full start → `/health` `200` `ready` | — | **`85.29 s`** (`load_s = 12.01 s`, `engram_ram_resident=true`) | End-to-end verified |
| Thin container size (raw / gzipped) | `4.50 GB` / `2.68 GB` | **`1.66 GB` / `1.18 GB`** | **-63.1% raw / -56.1% gz** |

Total cost of the 2026-12-21 RTX 5090 measurements: `$0.75` (Pod #1 `s98jjfd8x0m5u1` `$0.35`, Pod #2 `8zvzs7rthls2rn` `$0.41`, both terminated and verified HTTP 404).

---

## Historical: Speculative decoding for `qwen38-q6` (2026-10-31)

Since image release 0.2.5 (prior `qwen38-q6` model), the pod agent started `llama-server` with speculative decoding (`--spec-draft-n-max 5`). The 27B model checked every proposed token in one pass and kept a token only when it sampled the same token itself.

```
--spec-type draft-mtp,ngram-mod --spec-draft-n-max 5
--spec-ngram-mod-n-match 24 --spec-ngram-mod-n-min 48 --spec-ngram-mod-n-max 64
```

The MTP head was part of the Q6_K GGUF, so no extra file downloaded. VRAM use rose by about 1.5 GB (23.4 GB to 24.9 GB on the RTX 5090 at ctx 65,536).

### Results, 2026-10-31

Measured through the real `lobo up` path on RTX 5090 SECURE pods at ctx 65,536. Before: image 0.2.4 (`2409895`, no speculation). After: image 0.2.5 (`548ac7a`). Output tok/s, median of 2 reps after one warm-up.

| Workload | Before | After | Speed-up | Draft acceptance |
|---|---:|---:|---:|---:|
| W1 free prose, greedy | 55.6 | 102.2 | 1.84× | 36% |
| W1 free prose, sampled | 53.8 | 89.7 | 1.67× | 29% |
| W2 Go code, greedy | 54.5 | 147.9 | 2.71× | 60% |
| W2 Go code, sampled | 54.0 | 147.5 | 2.73× | 52% |
| W3 code edit (2.5k-token file) | 54.4 | 504.4 | 9.28× | 88% |
| W4 quote from a 24,733-token document | 50.4 | 212.4 | 4.22× | 63% |
| W5 second question, same document | 50.2 | 242.3 | 4.83× | 75% |
| W6 tool call | 52.6 | 137.3 | 2.61× | 86% |

The before and after runs used different hosts of the same GPU type. Cold time to first token on the 24,733-token W4 prompt rose from 8.95 s to 9.73 s (+0.78 s, +8.7%). The W4 repeat hit the prefix cache and processed 516 prompt tokens: 0.57 s before, 0.61 s after. The other workloads stayed within 0.15 s.

## How the mode was chosen

`tools/spec_bench.py sweep` ran every mode on one bench pod, so the hosts were the same. Output tok/s, greedy, one rep:

| Mode | W1 | W2 | W3 | W4 | W5 | W6 |
|---|---:|---:|---:|---:|---:|---:|
| off | 58.9 | 59.2 | 59.2 | 54.9 | 54.3 | 58.3 |
| mtp, 3 drafts | 104.7 | 148.2 | 158.8 | 148.2 | 143.8 | 124.0 |
| mtp, 5 drafts | 95.2 | 160.7 | 198.7 | 177.4 | 165.8 | 142.6 |
| ngram | 58.5 | 58.5 | 463.3 | 88.7 | 85.1 | 60.3 |
| mtp-ngram, 3 drafts | 100.6 | 151.5 | 544.5 | 164.2 | 162.1 | 109.4 |
| mtp-ngram, 4 drafts | 96.3 | 154.1 | 546.7 | 168.2 | 172.5 | 116.7 |
| **mtp-ngram, 5 drafts** | 88.7 | 155.9 | 536.5 | 182.7 | 189.2 | 141.5 |
| DFlash2 drafter, 7 | 87.3 | 164.3 | 183.9 | 124.8 | 134.3 | 207.6 |

mtp-ngram with 5 drafts is the best overall choice for coding-agent work: code, edits, long documents and tool calls. Three drafts are about 15% faster on free prose only. The DFlash2 drafter needs a separate 2.06 GB file and is slower on long documents. A DFlash2 run with 15 drafts accepted exactly the same tokens as the run with 7 drafts and was stopped early.

## Output agreement

In the sweep, W2–W5 outputs were byte-identical to `off` for every MTP mode. W1 differed, and so did `ngram` W1 between two reps of the same prompt. This points to floating-point differences when tokens are checked as a batch, not to a quality change; the texts were not compared token by token. The earlier W6 mismatches came from llama-server's random tool-call ids in the hash; the bench now ignores those ids, and both W6 reps in the after run are identical.

The after run on the shipped image shows that `mtp-ngram` output is not reproducible at temperature 0 or with a fixed seed. Greedy W3–W5 matched `before` on both reps. Greedy W2 matched on rep 1 and differed on rep 2. Greedy W1 gave a different text in each of its three runs, warm-up included, and none matched `before`, which gave the same W1 text every time. Sampled W1 and W2 with seed 42 matched `before` in 1 of 4 runs. A likely cause is the `ngram-mod` hash pool, which llama-server shares across requests, so drafts depend on earlier requests. In the sweep, `mtp` with 5 drafts gave one W1 text in both runs; `mtp-ngram` gave that text in its first run and a different one in its second. This is not established; the texts were not compared token by token.

## Rollback

- One pod: start the agent with `LOBO_SPEC=off`.
- All new starts: tag an earlier image again as `latest-qwen38-q6`. Image 0.2.6 (current, `sha256:9e844775378310a06675adff793d83e6a17965d2a575cb41be15b3b8302dcaa0`) and 0.2.5 (`sha256:7b53f3158c91042cf8ce6375c9a4f24918f894db7b353d32025e574aa8a51604`) use speculative decoding; 0.2.4 (`sha256:3d64617400c59420f0aea21a0bb6c0ac83376a8ee377dd2710ef63d5fc41fc0a`) does not.

## Reproduce

```sh
# Bench pod (rents an RTX 5090 SECURE pod, terminates it at the end)
RUNPOD_API_KEY=... python3 tools/spec_bench.py sweep --configs off,mtp-ngram --out sweep.jsonl
# Any running endpoint, for example after `lobo up`
LOBO_API_KEY=... python3 tools/spec_bench.py endpoint --url http://127.0.0.1:8933 \
  --key-env LOBO_API_KEY --label after --out after.jsonl --reps 2 --sampled
python3 tools/spec_bench.py report sweep.jsonl after.jsonl
# While a bench pod is up: alert on idle GPU, stalled log or orphaned pod, once a minute
python3 tools/pod_watch.py HOST PORT sweep.jsonl SWEEP_PID
```

Total cost of the 2026-10-31 measurements: $1.60 (sweep pod $1.41, before pod $0.12, after pod $0.07).
