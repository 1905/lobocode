#!/usr/bin/env python3
"""Measure qwen4-q4 output speed with llama.cpp runtime & speculative decoding modes.

sweep     Rent one RTX 5090 bench pod (or attach with --pod), stage verified
          weights, run each llama-server flag set over every workload, and
          terminate the pod unless --keep is set.
endpoint  Run the workloads against a running OpenAI endpoint, for example
          the private `lobo up` connection at http://127.0.0.1:8933.
report    Summarize JSONL rows into a Markdown report.
pods      List bench pods matching --pod-name.
terminate Delete one bench pod and verify HTTP 404.

RUNPOD_API_KEY comes from the environment (or ~/.claude/skills/runpod/SKILL.md).
Rows go to --out as JSONL.
"""
import argparse
import functools
import hashlib
import json
import os
import re
import shlex
import socket
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PIN = "7f1ccf4"  # prompts come from this commit, so reruns send identical text
IMAGE = "ghcr.io/sandquattro/lobocode@sha256:18cfe0b67f880a4519a9fdbc73caf3824677e4f146e3fe68015cffbdd54316ad"
GPU = "NVIDIA GeForce RTX 5090"
POD_NAME = "lobo-spec-bench"  # not the lobo pod name, so `lobo down` never touches it
RUNPOD = "https://api.runpod.io/v2"
DRAFT_REPO = "dymoo/Qwen4-35B-A3B-DFlash2"
DRAFT_RFILE = "gguf/Qwen4-35B-A3B-DFlash2-hc_mean-Q8_0.gguf"
DRAFT_FILE = "Qwen4-35B-A3B-DFlash2-hc_mean-Q8_0.gguf"
CTX = 65536


def default_ssh_key():
    env = os.environ.get("LOBO_BENCH_SSH_KEY")
    if env:
        return Path(env).expanduser()
    candidates = [
        Path.home() / "ssh/runpod2",
        Path.home() / ".ssh/runpod_musicbench",
        Path.home() / ".ssh/id_ed25519",
    ]
    for p in candidates:
        if p.exists() and p.with_suffix(".pub").exists():
            return p
    return candidates[0]


SSH_KEY = default_ssh_key()

CATALOG = {m["id"]: m for m in json.loads((ROOT / "crates/lobo-proto/catalog.json").read_text())}
MODEL = CATALOG["qwen4-q4"]

# Mirrors LlamaArgs::to_args() for Spec::Off with >= 48 GiB RAM (crates/lobo-agent/src/process.rs).
BASE_ARGS = ["-m", f"/models/{MODEL['file']}", "--alias", MODEL["alias"], "--host", "127.0.0.1",
             "--port", "8080", "-ngl", "99", "-c", str(CTX), "--parallel", "1", "-fa", "on",
             "-t", "4", "-tb", "16", "-b", "4096", "-ub", "1024",
             "--cache-type-k", "f16", "--cache-type-v", "f16", "--jinja",
             "--metrics", "--no-webui"] + (
             ["--load-mode", "none", "--lazy-mode", "off", "-ot", "per_layer_token_embd=CPU"]
             if MODEL.get("engram_offload") else [])

# Single-value flags (and aliases) replaced in-place when extra args override BASE_ARGS.
SINGLE_VALUE_CANON = {
    "-m": "-m", "--model": "-m",
    "--alias": "--alias",
    "--host": "--host",
    "--port": "--port",
    "-ngl": "-ngl", "--n-gpu-layers": "-ngl",
    "-c": "-c", "--ctx-size": "-c",
    "--parallel": "--parallel", "-np": "--parallel",
    "-fa": "-fa", "--flash-attn": "-fa",
    "--cache-type-k": "--cache-type-k", "-ctk": "--cache-type-k",
    "--cache-type-v": "--cache-type-v", "-ctv": "--cache-type-v",
    "--load-mode": "--load-mode",
    "--lazy-mode": "--lazy-mode",
    "-b": "-b", "--batch-size": "-b",
    "-ub": "-ub", "--ubatch-size": "-ub",
    "-t": "-t", "--threads": "-t",
    "-tb": "-tb", "--threads-batch": "-tb",
    "--checkpoint-min-step": "--checkpoint-min-step", "-cms": "--checkpoint-min-step",
    "--reasoning": "--reasoning",
    "--reasoning-budget": "--reasoning-budget",
    "--spec-type": "--spec-type",
    "--spec-draft-n-max": "--spec-draft-n-max",
    "--spec-draft-p-min": "--spec-draft-p-min",
    "-md": "-md", "--model-draft": "-md",
    "-ngld": "-ngld", "--n-gpu-layers-draft": "-ngld",
    "-ctkd": "-ctkd", "--cache-type-k-draft": "-ctkd",
    "-ctvd": "-ctvd", "--cache-type-v-draft": "-ctvd",
}


def merge_args(base, extra):
    """Append extra flags to base, dropping base single-value flags overridden by extra."""
    overridden = set()
    i = 0
    while i < len(extra):
        tok = extra[i]
        flag = tok.split("=", 1)[0]
        canon = SINGLE_VALUE_CANON.get(flag)
        if canon:
            overridden.add(canon)
            i += 1 if "=" in tok else 2
        else:
            i += 1
    out = []
    i = 0
    while i < len(base):
        tok = base[i]
        flag = tok.split("=", 1)[0]
        canon = SINGLE_VALUE_CANON.get(flag)
        if canon and canon in overridden:
            i += 1 if "=" in tok else 2
        else:
            out.append(tok)
            i += 1
    out.extend(extra)
    return out


def mtp(n):
    return ["--spec-type", "draft-mtp", "--spec-draft-n-max", str(n)]


def ngram(match=None, lo=None, hi=None):
    args = ["--spec-type", "ngram-mod"]
    if match:
        args += ["--spec-ngram-mod-n-match", str(match), "--spec-ngram-mod-n-min", str(lo),
                 "--spec-ngram-mod-n-max", str(hi)]
    return args


def dflash(n, draft_file=DRAFT_FILE, ngram_combo=False):
    spec = "draft-dflash,ngram-mod" if ngram_combo else "draft-dflash"
    return ["-md", f"/models/{draft_file}", "-ngld", "99", "--spec-type", spec,
            "--spec-draft-n-max", str(n), "--spec-draft-p-min", "0",
            "-ctkd", "q8_0", "-ctvd", "q8_0"]


CONFIGS = {
    "off": [],
    "off-nothink": ["--reasoning", "off"],
    "ram-engram": ["--reasoning", "off", "--load-mode", "none", "--lazy-mode", "off"],
    "f16-kv": ["--reasoning", "off", "--cache-type-k", "f16", "--cache-type-v", "f16"],
    "ub1024": ["--reasoning", "off", "-b", "4096", "-ub", "1024"],
    "mtp1": mtp(1), "mtp2": mtp(2), "mtp3": mtp(3),
    "ngram": ngram(), "ngram-small": ngram(24, 16, 32),
    "dflash4": dflash(4), "dflash7": dflash(7), "dflash15": dflash(15),
    "dflash7-ng": dflash(7, ngram_combo=True),
    # LOBO_SPEC=mtp-ngram as shipped: MTP_DRAFT_MAX and llama.cpp's ngram-mod defaults (24/48/64).
    "mtp-ngram": ["--spec-type", "draft-mtp,ngram-mod", "--spec-draft-n-max", "2"],
    "mtp2-p05-ng": ["--spec-type", "draft-mtp,ngram-mod", "--spec-draft-n-max", "2", "--spec-draft-p-min", "0.5"],
    "cms1024": ["--checkpoint-min-step", "1024"], "cms0": ["--checkpoint-min-step", "0"],
}

GREEDY = {"temperature": 0.0}
# Qwen non-thinking recommendation; the GGUF carries no generation config.
SAMPLED = {"temperature": 0.7, "top_p": 0.8, "top_k": 20, "seed": 42}
CHAT = ("W1", "W2")


def pinned(path):
    return subprocess.run(["git", "show", f"{PIN}:{path}"], cwd=ROOT, check=True,
                          capture_output=True, text=True).stdout


@functools.cache
def workloads(w4_max_tokens=512):
    doc = "\n\n".join(f"=== {p} ===\n{pinned(p)}" for p in (
        "README.md", "AGENTS.md", "CHANGELOG.md", "crates/lobo-core/src/control/up.rs"))
    code = pinned("crates/lobo-agent/src/process.rs")
    tool = {"type": "function", "function": {
        "name": "read_file", "description": "Read a file from the workspace",
        "parameters": {"type": "object", "properties": {"path": {"type": "string"}},
                       "required": ["path"]}}}
    return [
        {"id": "W1", "max_tokens": 512, "messages": [{"role": "user", "content":
            "Explain in plain prose, without lists or code, how a bicycle derailleur shifts "
            "gears and why chains wear out. Write about 400 words."}]},
        {"id": "W2", "max_tokens": 512, "messages": [{"role": "user", "content":
            "Write a Go function `func ParseDuration(s string) (time.Duration, error)` that "
            "parses strings like \"1h30m\", \"45s\" and \"2d\" (days allowed). Add doc comments "
            "and a table-driven test. Output only Go code."}]},
        {"id": "W3", "max_tokens": 3072, "messages": [{"role": "user", "content":
            f"Here is a Rust source file.\n\n```rust\n{code}\n```\n\nRename the function "
            "`last_line` to `last_error_line` everywhere in this file, including tests. Change "
            "nothing else. Output the complete updated file in one ```rust block and no other text."}]},
        {"id": "W4", "max_tokens": w4_max_tokens, "messages": [{"role": "user", "content":
            f"{doc}\n\nQuote verbatim, in document order, every paragraph above that mentions "
            "RunPod. Output only the quotes, separated by blank lines."}]},
        {"id": "W5", "max_tokens": 256, "messages": [{"role": "user", "content":
            f"{doc}\n\nQuote verbatim every line of up.rs above that contains the word `image`. "
            "Output only those lines."}]},
        {"id": "W6", "max_tokens": 256, "tools": [tool], "messages": [{"role": "user", "content":
            "Open the file src/main.rs with the read_file tool and tell me what it does."}]},
    ]


# ---------- pure functions ----------

def output_sha(msg):
    # llama-server gives each tool call a random id; only the call itself is output.
    calls = [{k: v for k, v in c.items() if k != "id"} for c in msg.get("tool_calls") or []]
    return hashlib.sha256(((msg.get("content") or "") + json.dumps(calls, sort_keys=True)).encode()).hexdigest()


def median(xs):
    xs = [x for x in xs if x is not None]
    return float(statistics.median(xs)) if xs else None


def row_ttft(r):
    if r.get("ttft_s") is not None:
        return r["ttft_s"]
    if r.get("prompt_ms") is not None:
        return r["prompt_ms"] / 1000
    return None


def summarize(rows):
    groups = {}
    for r in rows:
        if r.get("kind") == "row" and not r.get("warmup") and not r.get("error"):
            groups.setdefault((r["label"], r["config"], r["workload"], r["mode"]), []).append(r)
    out = {}
    for key, rs in groups.items():
        drafted = sum(r.get("draft_n") or 0 for r in rs)
        accepted = sum(r.get("draft_n_accepted") or 0 for r in rs)
        cold = [row_ttft(r) for r in rs if r["rep"] == 1 and row_ttft(r) is not None]
        out[key] = {
            "tok_s": median(r["predicted_per_second"] for r in rs),
            "prompt_tok_s": median(r.get("prompt_per_second") for r in rs),
            "ttft_s": median(row_ttft(r) for r in rs),
            "cold_ttft_s": cold[0] if cold else None,
            "first_answer_s": median(r.get("first_answer_s") for r in rs),
            "predicted_n": median(r.get("predicted_n") for r in rs),
            "reasoning_chars": median(r.get("reasoning_chars") for r in rs),
            "wall_s": median(r.get("wall_s") for r in rs),
            "accept_rate": accepted / drafted if drafted else None,
            "tool_ok": all(r.get("tool_ok", True) for r in rs),
            "n": len(rs),
        }
    return out


def gains(summary, label, base="off", mode="greedy"):
    """{config: {workload: tok_s ratio - 1}} against the base config of one label."""
    ref = {k[2]: v["tok_s"] for k, v in summary.items() if k[0] == label and k[1] == base and k[3] == mode}
    out = {}
    for (lab, config, workload, m), v in summary.items():
        if lab == label and m == mode and config != base and workload in ref and ref[workload] and v["tok_s"]:
            out.setdefault(config, {})[workload] = v["tok_s"] / ref[workload] - 1
    return out


def greedy_matches(rows, label, base="off"):
    """{config: (matched, total)}: greedy texts equal to the base config, per workload and rep."""
    texts = {}
    for r in rows:
        if r.get("kind") == "row" and r["label"] == label and r["mode"] == "greedy" \
                and not r.get("warmup") and not r.get("error"):
            texts[(r["config"], r["workload"], r["rep"])] = r["text_sha256"]
    out = {}
    for (config, workload, rep), sha in texts.items():
        if config == base or (base, workload, rep) not in texts:
            continue
        m, t = out.get(config, (0, 0))
        out[config] = (m + (sha == texts[(base, workload, rep)]), t + 1)
    return out


def gate(summary, matches, label, chat=CHAT, min_gain=0.10, max_loss=0.05, min_match=0.9,
         allowed=None, base="off"):
    """Pick the config with the best mean chat gain that passes every rule."""
    reasons, best = [], (None, None)
    for config, g in sorted(gains(summary, label, base=base).items()):
        if allowed is not None and config not in allowed:
            continue
        if not all(w in g for w in chat):
            reasons.append(f"{config}: missing chat workloads")
            continue
        chat_gain = sum(g[w] for w in chat) / len(chat)
        worst = min(g.values())
        matched, total = matches.get(config, (0, 0))
        if chat_gain < min_gain:
            reasons.append(f"{config}: chat gain {chat_gain:+.1%} < {min_gain:+.0%}")
        elif worst < -max_loss:
            reasons.append(f"{config}: a workload is {worst:+.1%} slower")
        elif not total or matched / total < min_match:
            reasons.append(f"{config}: greedy match {matched}/{total} < {min_match:.0%}")
        elif best[1] is None or chat_gain > best[1]:
            best = (config, chat_gain)
    return best[0], reasons


def compare(summary, before="before", after="after"):
    """{(workload, mode): (before tok/s, after tok/s, ratio)} for two endpoint labels."""
    out = {}
    for (label, _, workload, mode), v in summary.items():
        if label == before and (after, after, workload, mode) in summary:
            a = summary[(after, after, workload, mode)]["tok_s"]
            out[(workload, mode)] = (v["tok_s"], a, a / v["tok_s"] if v["tok_s"] else None)
    return out


def fmt(x, pattern="{:.1f}"):
    return "–" if x is None else pattern.format(x)


def report_md(rows, base="off"):
    summary = summarize(rows)
    lines = ["# Speculative decoding & runtime measurements", ""]
    spend = [r for r in rows if r.get("kind") == "spend"]
    if spend:
        lines += [f"RunPod spend: ${sum(r['usd'] for r in spend):.2f} over {len(spend)} pod(s).", ""]
    pairs = compare(summary)
    if pairs:
        lines += ["## Before and after through `lobo up`", "",
                  "| Workload | Mode | Before tok/s | After tok/s | Speed-up |", "|---|---|---:|---:|---:|"]
        for (w, m), (b, a, ratio) in sorted(pairs.items()):
            lines.append(f"| {w} | {m} | {b:.1f} | {a:.1f} | {fmt(ratio, '{:.2f}×')} |")
        lines.append("")
    for label in sorted({k[0] for k in summary} - {"before", "after"}):
        configs = sorted({k[1] for k in summary if k[0] == label}, key=lambda c: (c != base, c))
        work = sorted({k[2] for k in summary if k[0] == label})
        lines += [f"## Sweep `{label}`: greedy output tok/s (gain against `{base}`)", "",
                  "| Config | " + " | ".join(work) + " | Accept | Greedy match | W6 tool |",
                  "|---|" + "---:|" * len(work) + "---:|---:|---:|"]
        g = gains(summary, label, base=base)
        matches = greedy_matches(rows, label, base=base)
        for c in configs:
            cells, acc = [], []
            for w in work:
                v = summary.get((label, c, w, "greedy"))
                if v is None:
                    cells.append("–")
                    continue
                gain = g.get(c, {}).get(w)
                cells.append(f"{v['tok_s']:.1f}" + (f" ({gain:+.0%})" if gain is not None else ""))
                acc.append(v["accept_rate"])
            m, t = matches.get(c, (0, 0))
            w6 = summary.get((label, c, "W6", "greedy"))
            tool_str = "–" if w6 is None else ("ok" if w6["tool_ok"] else "FAIL")
            lines.append(f"| {c} | " + " | ".join(cells) + f" | {fmt(median(acc), '{:.0%}')} | "
                         + (f"{m}/{t}" if t else "–") + f" | {tool_str} |")
        winner, reasons = gate(summary, matches, label, base=base)
        lines += ["", f"Gate winner: `{winner}`" if winner else "Gate winner: none", ""]
        lines += [f"- {r}" for r in reasons] + [""]
        ttft = [(c, summary.get((label, c, "W4", "greedy")), summary.get((label, c, "W5", "greedy"))) for c in configs]
        lines += ["| Config | W4 cold TTFT s | W4 prompt tok/s | W5 TTFT s (cached prefix) |", "|---|---:|---:|---:|"]
        for c, w4, w5 in ttft:
            if w4:
                lines.append(f"| {c} | {fmt(w4['cold_ttft_s'], '{:.2f}')} | {fmt(w4['prompt_tok_s'], '{:.0f}')} | "
                             f"{fmt(w5['ttft_s'] if w5 else None, '{:.2f}')} |")
        vram = [r for r in rows if r.get("kind") == "vram" and r["label"] == label]
        if vram:
            lines += ["", "| Config | VRAM MiB | RSS MiB | Load s | majflt |", "|---|---:|---:|---:|---:|"]
            for r in vram:
                lines.append(
                    f"| {r['config']} | {fmt(r.get('used_mb'), '{:.0f}')} | {fmt(r.get('rss_mb'), '{:.0f}')} | "
                    f"{fmt(r.get('load_s'), '{:.1f}')} | {fmt(r.get('majflt_delta', r.get('majflt')), '{:.0f}')} |"
                )
        errors = [r for r in rows if r.get("kind") == "error" and r["label"] == label]
        lines += [""] + [f"- ⚠ `{r['config']}`: {r['msg']}" for r in errors]
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def parse_sse_lines(lines, t0, clock=time.monotonic):
    """Assemble streamed OpenAI SSE chat completion chunks into message, timings, and latency."""
    content_parts, reasoning_parts = [], []
    tool_map = {}
    timings, usage, finish_reason = {}, {}, None
    ttft_s, first_answer_s = None, None
    for raw in lines:
        line = raw.decode("utf-8", errors="replace").strip() if isinstance(raw, (bytes, bytearray)) else raw.strip()
        if not line or line.startswith(":") or not line.startswith("data:"):
            continue
        payload = line[5:].strip()
        if payload == "[DONE]":
            break
        chunk = json.loads(payload)
        if chunk.get("timings"):
            timings = chunk["timings"]
        if chunk.get("usage"):
            usage = chunk["usage"]
        choices = chunk.get("choices") or []
        if not choices:
            continue
        c0 = choices[0]
        if c0.get("finish_reason"):
            finish_reason = c0["finish_reason"]
        delta = c0.get("delta") or {}
        r_part = delta.get("reasoning_content") or delta.get("reasoning") or ""
        c_part = delta.get("content") or ""
        tc_parts = delta.get("tool_calls") or []
        now = None
        if r_part or c_part or tc_parts:
            now = clock() - t0
            if ttft_s is None:
                ttft_s = now
        if c_part or tc_parts:
            if first_answer_s is None:
                first_answer_s = (clock() - t0) if now is None else now
        if r_part:
            reasoning_parts.append(r_part)
        if c_part:
            content_parts.append(c_part)
        for tc in tc_parts:
            idx = tc.get("index", 0)
            entry = tool_map.setdefault(idx, {"type": "function", "function": {"name": "", "arguments": ""}})
            if tc.get("id"):
                entry["id"] = tc["id"]
            if tc.get("type"):
                entry["type"] = tc["type"]
            fn = tc.get("function") or {}
            if fn.get("name"):
                entry["function"]["name"] += fn["name"]
            if fn.get("arguments"):
                entry["function"]["arguments"] += fn["arguments"]
    msg = {
        "content": "".join(content_parts),
        "reasoning_content": "".join(reasoning_parts),
        "tool_calls": [tool_map[i] for i in sorted(tool_map)] if tool_map else None,
    }
    return msg, timings, usage, finish_reason, ttft_s, first_answer_s


def parse_stage_spec(spec):
    """Parse repo:rfilename[:localname] into (repo, rfilename, localname)."""
    parts = spec.split(":")
    if len(parts) == 2:
        repo, rfile = parts
        local = os.path.basename(rfile)
    elif len(parts) == 3:
        repo, rfile, local = parts
    else:
        raise ValueError(f"want repo:rfilename[:localname], got {spec!r}")
    if not repo or not rfile or not local:
        raise ValueError(f"empty field in --stage-file {spec!r}")
    return repo, rfile, local


# ---------- I/O ----------

def http(method, url, body=None, headers=None, timeout=900):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method,
                                 headers={"Content-Type": "application/json", "User-Agent": "lobo-spec-bench/2",
                                          **(headers or {})})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        raw = resp.read()
        return resp.status, (json.loads(raw) if raw else None)


def complete(base, w, sampling, key=None, stream=True, no_thinking=False, llama_extras=True, timeout=900):
    body = {"model": MODEL["alias"], "messages": w["messages"], "max_tokens": w["max_tokens"],
            "stream": stream, **sampling}
    if stream:
        body["stream_options"] = {"include_usage": True}
        if llama_extras:
            body["timings_per_token"] = True
    if no_thinking:
        body["chat_template_kwargs"] = {"enable_thinking": False}
    if w.get("tools"):
        body["tools"] = w["tools"]
    headers = {"Content-Type": "application/json", "User-Agent": "lobo-spec-bench/2"}
    if key:
        headers["Authorization"] = f"Bearer {key}"
    req = urllib.request.Request(f"{base}/v1/chat/completions", data=json.dumps(body).encode(),
                                 method="POST", headers=headers)
    t0 = time.monotonic()
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        ctype = (resp.headers.get("Content-Type") or "").lower()
        if stream and "text/event-stream" in ctype:
            msg, t, usage, finish_reason, ttft_s, first_answer_s = parse_sse_lines(resp, t0)
        else:
            raw = resp.read()
            data = json.loads(raw)
            t = data.get("timings") or {}
            usage = data.get("usage") or {}
            c0 = data["choices"][0]
            msg = c0["message"]
            finish_reason = c0.get("finish_reason")
            ttft_s = (t.get("prompt_ms") / 1000.0) if t.get("prompt_ms") is not None else None
            first_answer_s = None
    wall = time.monotonic() - t0
    reasoning_text = msg.get("reasoning_content") or msg.get("reasoning") or ""
    content_text = msg.get("content") or ""
    row = {
        "prompt_n": t.get("prompt_n"),
        "cache_n": t.get("cache_n"),
        "prompt_ms": t.get("prompt_ms"),
        "prompt_per_second": t.get("prompt_per_second"),
        "predicted_n": t.get("predicted_n"),
        "predicted_ms": t.get("predicted_ms"),
        "predicted_per_second": t.get("predicted_per_second"),
        "draft_n": t.get("draft_n"),
        "draft_n_accepted": t.get("draft_n_accepted"),
        "finish_reason": finish_reason,
        "ttft_s": round(ttft_s, 4) if ttft_s is not None else None,
        "first_answer_s": round(first_answer_s, 4) if first_answer_s is not None else None,
        "reasoning_chars": len(reasoning_text),
        "content_chars": len(content_text),
        "wall_s": round(wall, 3),
        "text_sha256": output_sha(msg),
    }
    if row["predicted_per_second"] is None:
        comp_n = usage.get("completion_tokens")
        row["predicted_n"] = comp_n
        decode_s = max(wall - (ttft_s or 0.0), 1e-6) if ttft_s is not None and comp_n and comp_n > 1 else wall
        row["predicted_per_second"] = (comp_n or 0) / decode_s if decode_s else None
        if row["prompt_n"] is None:
            row["prompt_n"] = usage.get("prompt_tokens")
        if row["prompt_ms"] is None:
            row["prompt_ms"] = round((ttft_s or 0.0) * 1000, 1)
    if w.get("tools"):
        try:
            call = msg["tool_calls"][0]["function"]
            row["tool_ok"] = call["name"] == "read_file" and "path" in json.loads(call["arguments"])
        except (KeyError, IndexError, TypeError, ValueError):
            row["tool_ok"] = False
    return row


class Out:
    def __init__(self, path):
        self.f = open(path, "a", buffering=1)

    def write(self, **row):
        row["ts"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        self.f.write(json.dumps(row) + "\n")
        print(json.dumps({k: row.get(k) for k in ("kind", "label", "config", "workload", "mode", "rep",
                                                   "predicted_per_second", "ttft_s", "draft_n_accepted",
                                                   "load_s", "used_mb", "rss_mb", "majflt_delta", "msg")
                          if row.get(k) is not None}), flush=True)


def run_workloads(out, base, label, config, reps, sampled, key=None, w4_max_tokens=512,
                  workload_filter=None, stream=True, no_thinking=False, llama_extras=True):
    ws = workloads(w4_max_tokens)
    if workload_filter:
        allowed = {x.strip() for x in workload_filter.split(",") if x.strip()}
        ws = [w for w in ws if w["id"] in allowed]
    plan = [("greedy", w) for w in ws] + ([("sampled", w) for w in ws if w["id"] in CHAT] if sampled else [])
    try:
        out.write(kind="row", label=label, config=config, workload=ws[0]["id"], mode="greedy", rep=0, warmup=True,
                  **complete(base, ws[0], GREEDY, key, stream=stream, no_thinking=no_thinking,
                             llama_extras=llama_extras))
    except (urllib.error.URLError, OSError, KeyError, ValueError) as e:
        out.write(kind="error", label=label, config=config, msg=f"warm-up failed: {e}")
        return False
    for rep in range(1, reps + 1):
        for mode, w in plan:
            try:
                out.write(kind="row", label=label, config=config, workload=w["id"], mode=mode, rep=rep,
                          **complete(base, w, GREEDY if mode == "greedy" else SAMPLED, key, stream=stream,
                                     no_thinking=no_thinking, llama_extras=llama_extras))
            except (urllib.error.URLError, OSError, KeyError, ValueError) as e:
                out.write(kind="row", label=label, config=config, workload=w["id"], mode=mode, rep=rep,
                          error=str(e))
    return True


def load_runpod_key():
    key = os.environ.get("RUNPOD_API_KEY")
    if key:
        return key
    skill = Path.home() / ".claude/skills/runpod/SKILL.md"
    if skill.exists():
        m = re.search(r"rpa_[A-Za-z0-9]+", skill.read_text())
        if m:
            return m.group(0)
    raise RuntimeError("RUNPOD_API_KEY not set and not found in ~/.claude/skills/runpod/SKILL.md")


def extract_ssh_addr(pod):
    direct = (pod.get("ssh") or {}).get("direct")
    if isinstance(direct, dict) and direct.get("host") and direct.get("port"):
        return direct["host"], int(direct["port"])
    for m in (pod.get("runtime") or {}).get("ports") or []:
        if (m.get("private") == 22 or m.get("privatePort") == 22) and m.get("ip") and (
                m.get("public") or m.get("publicPort")):
            return m["ip"], int(m.get("public") or m.get("publicPort"))
    ports = pod.get("portMappings") or {}
    port = ports.get("22") if isinstance(ports, dict) else next(
        (m.get("publicPort") for m in ports if m.get("privatePort") == 22), None)
    if pod.get("publicIp") and port:
        return pod["publicIp"], int(port)
    return None


class RunPod:
    def __init__(self, pod_name=POD_NAME, ssh_key=None):
        self.key = load_runpod_key()
        self.pod_name = pod_name
        self.ssh_key = Path(ssh_key).expanduser() if ssh_key else default_ssh_key()

    def call(self, method, path, body=None):
        try:
            return http(method, RUNPOD + path, body, {"Authorization": f"Bearer {self.key}"}, timeout=60)[1]
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"RunPod {method} {path}: HTTP {e.code}: {e.read()[:500]!r}") from e

    def rent(self, cloud="AUTO", image=IMAGE, disk_gb=100, min_ram_gb=32):
        script = (
            "command -v /usr/sbin/sshd >/dev/null || "
            "(apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq openssh-server >/dev/null); "
            "mkdir -p /root/.ssh /run/sshd && echo \"$PUBLIC_KEY\" > /root/.ssh/authorized_keys && "
            "chmod 700 /root/.ssh && chmod 600 /root/.ssh/authorized_keys && ssh-keygen -A >/dev/null && "
            "/usr/sbin/sshd -o PasswordAuthentication=no && sleep infinity"
        )
        pubkey = self.ssh_key.with_suffix(".pub").read_text().strip()
        clouds = ("COMMUNITY", "SECURE") if cloud.upper() == "AUTO" else (cloud.upper(),)
        last_err = None
        for c in clouds:
            body = {
                "name": self.pod_name,
                "image": image,
                "gpu": {"id": GPU, "count": 1, "minRamPerGpu": min_ram_gb},
                "cloud": c,
                "disk": disk_gb,
                "ports": ["22/tcp"],
                "entrypoint": ["bash", "-c"],
                "cmd": [script],
                "env": {"PUBLIC_KEY": pubkey},
            }
            try:
                return self.call("POST", "/pods", body)
            except RuntimeError as e:
                last_err = e
                msg = str(e).lower()
                if any(tok in msg for tok in ("no instances", "not enough", "no gpu", "capacity", "stock", "available")):
                    continue
                raise
        raise last_err

    def ssh_addr(self, pod_id, timeout=900):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            p = self.call("GET", f"/pods/{pod_id}")
            addr = extract_ssh_addr(p)
            if addr:
                return addr
            time.sleep(10)
        raise TimeoutError(f"pod {pod_id} has no SSH address after {timeout}s")

    def terminate(self, pod_id, verify_tries=20, wait_s=3.0):
        try:
            self.call("DELETE", f"/pods/{pod_id}")
        except RuntimeError as e:
            if "HTTP 404" in str(e):
                return True
            raise
        for i in range(verify_tries):
            try:
                self.call("GET", f"/pods/{pod_id}")
            except RuntimeError as e:
                if "HTTP 404" in str(e):
                    return True
                raise
            if i % 4 == 3:
                try:
                    self.call("DELETE", f"/pods/{pod_id}")
                except RuntimeError as e:
                    if "HTTP 404" in str(e):
                        return True
            time.sleep(wait_s)
        raise RuntimeError(f"pod {pod_id} still exists after DELETE and {verify_tries * wait_s:.0f}s")

    def all_pods(self):
        out, cursor = [], None
        for _ in range(20):
            q = urllib.parse.urlencode({"limit": 1000, **({"cursor": cursor} if cursor else {})})
            d = self.call("GET", f"/pods?{q}")
            if isinstance(d, list):
                return d
            out.extend((d or {}).get("pods") or [])
            page = (d or {}).get("pagination") or {}
            if not page.get("hasNextPage") or not page.get("nextCursor"):
                return out
            cursor = page["nextCursor"]
        return out

    def bench_pods(self, name=None):
        want = name or self.pod_name
        return [p for p in self.all_pods() if p.get("name") == want]


class Pod:
    def __init__(self, ip, port, ssh_key=None):
        key_path = Path(ssh_key).expanduser() if ssh_key else default_ssh_key()
        self.target = ["-i", str(key_path), "-p", str(port), "-o", "StrictHostKeyChecking=no",
                       "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR",
                       "-o", "ServerAliveInterval=15", "-o", "ConnectTimeout=15", f"root@{ip}"]
        self.tunnel = None
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.local_port = s.getsockname()[1]

    def sh(self, script, timeout=3600, check=True):
        r = subprocess.run(["ssh", *self.target, "bash", "-s"], input=script, text=True,
                           capture_output=True, timeout=timeout)
        if check and r.returncode:
            raise RuntimeError(f"remote script failed ({r.returncode}): {r.stderr[-2000:]}")
        return r.stdout

    def wait_ssh(self, timeout=600):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if subprocess.run(["ssh", *self.target, "true"], capture_output=True, timeout=60).returncode == 0:
                return
            time.sleep(10)
        raise TimeoutError("SSH never answered")

    def forward(self):
        self.tunnel = subprocess.Popen(["ssh", "-N", "-o", "ExitOnForwardFailure=yes",
                                        "-L", f"{self.local_port}:127.0.0.1:8080", *self.target])
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if self.tunnel.poll() is not None:
                raise RuntimeError(f"SSH forward to 127.0.0.1:{self.local_port} exited ({self.tunnel.returncode})")
            try:
                socket.create_connection(("127.0.0.1", self.local_port), timeout=2).close()
                return
            except OSError:
                time.sleep(1)
        raise TimeoutError(f"SSH forward on 127.0.0.1:{self.local_port} never opened")

    def close(self):
        if self.tunnel:
            self.tunnel.terminate()


def hf_sha(repo, name):
    _, info = http("GET", f"https://huggingface.co/api/models/{repo}?blobs=true", timeout=60)
    return next(s["lfs"]["sha256"] for s in info["siblings"] if s["rfilename"] == name)


def stage(pod, need_draft, extra_stage=None):
    files = [(MODEL["file"], f"https://huggingface.co/{MODEL['repo']}/resolve/main/{MODEL['file']}", MODEL["sha256"])]
    for extra in MODEL.get("extra_files") or []:
        files.append((extra["file"], f"https://huggingface.co/{MODEL['repo']}/resolve/main/{extra['file']}", extra["sha256"]))
    seen = {f[0] for f in files}
    if need_draft and DRAFT_FILE not in seen:
        files.append((DRAFT_FILE, f"https://huggingface.co/{DRAFT_REPO}/resolve/main/{DRAFT_RFILE}",
                      hf_sha(DRAFT_REPO, DRAFT_RFILE)))
        seen.add(DRAFT_FILE)
    for spec in extra_stage or []:
        repo, rfile, local = parse_stage_spec(spec)
        if local not in seen:
            files.append((local, f"https://huggingface.co/{repo}/resolve/main/{rfile}", hf_sha(repo, rfile)))
            seen.add(local)
    script = ["set -e", "command -v aria2c >/dev/null || (apt-get update -qq && "
              "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq aria2 >/dev/null)", "mkdir -p /models"]
    for name, url, _ in files:
        parent = os.path.dirname(f"/models/{name}")
        q_dst = shlex.quote(f"/models/{name}")
        q_ok = shlex.quote(f"/models/{name}.ok")
        script.append(f"mkdir -p {shlex.quote(parent)}")
        script.append(
            f"[ -f {q_ok} ] || (aria2c -q -x16 -s16 -k64M --auto-file-renaming=false --allow-overwrite=true "
            f"-d /models -o {shlex.quote(name)} {shlex.quote(url)} && "
            f"sha256sum {q_dst} | cut -d' ' -f1 > {q_ok})"
        )
        script.append(f"echo {shlex.quote(name)} $(cat {q_ok})")
    got = dict(line.split(None, 1) for line in pod.sh("\n".join(script), timeout=5400).split("\n") if line.strip())
    for name, _, sha in files:
        if got.get(name) != sha:
            pod.sh(f"rm -f {shlex.quote(f'/models/{name}.ok')}")
            raise RuntimeError(f"{name}: sha256 {got.get(name)} != {sha}")


def evict_model_cache(pod):
    """Drop OS page cache for all staged /models/*.gguf via posix_fadvise(DONTNEED)."""
    pod.sh(
        "python3 -c 'import os, pathlib\n"
        "for p in pathlib.Path(\"/models\").rglob(\"*.gguf\"):\n"
        "  fd = os.open(str(p), os.O_RDONLY)\n"
        "  try:\n"
        "    os.posix_fadvise(fd, 0, os.fstat(fd).st_size, os.POSIX_FADV_DONTNEED)\n"
        "  finally:\n"
        "    os.close(fd)\n'",
        check=False,
    )


def proc_stats(pod):
    out = pod.sh(
        "vram=$(nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits | head -n1 | tr -d ' '); "
        "pid=$(pgrep -xo llama-server || true); rss=0; majflt=0; "
        "if [ -n \"$pid\" ] && [ -r \"/proc/$pid/status\" ]; then "
        "  rss_kb=$(awk '/^VmRSS:/ {print $2}' \"/proc/$pid/status\" 2>/dev/null || echo 0); "
        "  rss=$((rss_kb / 1024)); "
        "  majflt=$(sed 's/.*) //' \"/proc/$pid/stat\" 2>/dev/null | awk '{print $10}' || echo 0); "
        "fi; echo \"$vram $rss $majflt\""
    ).strip().split()
    return {
        "used_mb": int(out[0]) if len(out) > 0 and out[0].isdigit() else None,
        "rss_mb": int(out[1]) if len(out) > 1 and out[1].isdigit() else None,
        "majflt": int(out[2]) if len(out) > 2 and out[2].isdigit() else None,
    }


def vram_mb(pod):
    return proc_stats(pod)["used_mb"]


def start_server(pod, extra, timeout=600, evict_cache=False):
    merged = merge_args(BASE_ARGS, extra)
    argv = " ".join(shlex.quote(a) for a in ["/app/llama-server", *merged])
    pod.sh("pkill -x llama-server; while pgrep -x llama-server >/dev/null; do sleep 0.2; done")
    if evict_cache:
        evict_model_cache(pod)
    t0 = time.monotonic()
    pod.sh(f"LD_LIBRARY_PATH=/app:$LD_LIBRARY_PATH setsid nohup {argv} > /root/llama.log 2>&1 < /dev/null &")
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        time.sleep(1)
        try:
            if http("GET", f"http://127.0.0.1:{pod.local_port}/health", timeout=10)[0] == 200:
                return None, round(time.monotonic() - t0, 2), merged
        except (urllib.error.URLError, OSError):
            pass
        if not pod.sh("pgrep -x llama-server || true").strip():
            break
    return pod.sh("tail -n 40 /root/llama.log", check=False), round(time.monotonic() - t0, 2), merged


def cmd_sweep(a):
    out = Out(a.out)
    rp = RunPod(pod_name=a.pod_name, ssh_key=a.ssh_key)
    configs = dict(CONFIGS)
    for d in a.define or []:
        name, flags = d.split("=", 1)
        configs[name] = shlex.split(flags)
    names = [n.strip() for n in a.configs.split(",") if n.strip()]
    pod_id, started, cost = a.pod, time.time(), None
    pod = None
    try:
        if not pod_id:
            p = rp.rent(cloud=a.cloud, image=a.image, disk_gb=a.disk_gb, min_ram_gb=a.min_ram_gb)
            pod_id = p["id"]
            cost = p.get("cost") or p.get("costPerHr")
            out.write(kind="meta", label=a.label, msg=f"rented {pod_id} {cost}$/h cloud={p.get('cloud')}",
                      pod=pod_id, pod_name=a.pod_name, cost_per_hr=cost, cloud=p.get("cloud"),
                      image=a.image, started=started)
            Path(a.out).with_suffix(".pod").write_text(json.dumps({"id": pod_id, "pod_name": a.pod_name,
                                                                   "started": started, "cost_per_hr": cost}))
        ip, port = rp.ssh_addr(pod_id)
        pod = Pod(ip, port, ssh_key=a.ssh_key)
        pod.wait_ssh()
        need_default_draft = any(f"/models/{DRAFT_FILE}" in configs[n] for n in names)
        stage(pod, need_default_draft, extra_stage=a.stage_file)
        host_info = pod.sh("nproc; free -g | awk '/^Mem:/ {print $2}'; nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader").strip()
        out.write(kind="meta", label=a.label, msg="weights staged and verified", pod=pod_id, host_info=host_info)
        pod.forward()
        for name in names:
            err, load_s, merged = start_server(pod, configs[name], evict_cache=a.evict_cache)
            if err is not None:
                out.write(kind="error", label=a.label, config=name, msg="llama-server did not become healthy",
                          load_s=load_s, argv=merged, log_tail=err)
                continue
            st0 = proc_stats(pod)
            out.write(kind="vram", label=a.label, config=name, load_s=load_s, argv=merged, **st0)
            run_workloads(
                out, f"http://127.0.0.1:{pod.local_port}", a.label, name, a.reps,
                sampled=name in (a.sampled or "").split(","),
                w4_max_tokens=a.w4_max_tokens, workload_filter=a.workloads,
                stream=not a.no_stream, no_thinking=a.no_thinking,
            )
            st1 = proc_stats(pod)
            delta = (st1["majflt"] - st0["majflt"]) if (st1["majflt"] is not None and st0["majflt"] is not None) else None
            out.write(kind="vram", label=a.label, config=name + "@end", majflt_delta=delta, **st1)
    finally:
        if pod:
            pod.close()
        if pod_id and not a.keep:
            rp.terminate(pod_id)
            meta = json.loads(Path(a.out).with_suffix(".pod").read_text()) if Path(a.out).with_suffix(".pod").exists() else {}
            hours = (time.time() - meta.get("started", started)) / 3600
            out.write(kind="spend", label=a.label, pod=pod_id, hours=round(hours, 3),
                      usd=round(hours * (meta.get("cost_per_hr") or cost or 0), 2), msg="terminated")


def cmd_endpoint(a):
    out = Out(a.out)
    key = os.environ.get(a.key_env) if a.key_env else None
    ok = run_workloads(
        out, a.url.rstrip("/").removesuffix("/v1"), a.label, a.label, a.reps, a.sampled, key,
        w4_max_tokens=a.w4_max_tokens, workload_filter=a.workloads,
        stream=not a.no_stream, no_thinking=a.no_thinking, llama_extras=not a.compat_openai,
    )
    sys.exit(0 if ok else 1)


def cmd_report(a):
    rows = [json.loads(line) for f in a.files for line in Path(f).read_text().splitlines() if line.strip()]
    text = report_md(rows, base=a.base)
    if a.out:
        Path(a.out).write_text(text)
    print(text)


def cmd_pods(a):
    for p in RunPod(pod_name=a.pod_name).bench_pods():
        print(p["id"], p.get("name"), p.get("status") or p.get("desiredStatus"), p.get("cost") or p.get("costPerHr"))


def cmd_terminate(a):
    RunPod().terminate(a.pod)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sweep")
    s.add_argument("--configs", required=True)
    s.add_argument("--define", action="append", help="name='extra llama-server flags'")
    s.add_argument("--stage-file", action="append", help="repo:rfilename[:localname] to stage into /models/")
    s.add_argument("--out", required=True)
    s.add_argument("--label", default="sweep")
    s.add_argument("--reps", type=int, default=2)
    s.add_argument("--sampled", default="", help="comma list of configs that also run sampled W1/W2")
    s.add_argument("--workloads", help="comma list of workload IDs to run (default: W1..W6)")
    s.add_argument("--w4-max-tokens", type=int, default=512)
    s.add_argument("--no-stream", action="store_true")
    s.add_argument("--no-thinking", action="store_true", help="send chat_template_kwargs.enable_thinking=false")
    s.add_argument("--evict-cache", action="store_true", help="posix_fadvise(DONTNEED) /models/*.gguf before each config")
    s.add_argument("--pod", help="attach to this pod instead of renting")
    s.add_argument("--pod-name", default=POD_NAME)
    s.add_argument("--image", default=IMAGE)
    s.add_argument("--ssh-key", help="path to SSH private key (with matching .pub)")
    s.add_argument("--disk-gb", type=int, default=100)
    s.add_argument("--min-ram-gb", type=int, default=32)
    s.add_argument("--keep", action="store_true", help="do not terminate the pod at the end")
    s.add_argument("--cloud", default="AUTO", help="AUTO (COMMUNITY->SECURE), COMMUNITY, or SECURE")
    s.set_defaults(func=cmd_sweep)
    e = sub.add_parser("endpoint")
    e.add_argument("--url", required=True)
    e.add_argument("--key-env")
    e.add_argument("--label", required=True)
    e.add_argument("--out", required=True)
    e.add_argument("--reps", type=int, default=2)
    e.add_argument("--sampled", action="store_true")
    e.add_argument("--workloads")
    e.add_argument("--w4-max-tokens", type=int, default=512)
    e.add_argument("--no-stream", action="store_true")
    e.add_argument("--no-thinking", action="store_true")
    e.add_argument("--compat-openai", action="store_true", help="omit llama.cpp-specific timings_per_token field")
    e.set_defaults(func=cmd_endpoint)
    r = sub.add_parser("report")
    r.add_argument("files", nargs="+")
    r.add_argument("--base", default="off")
    r.add_argument("--out")
    r.set_defaults(func=cmd_report)
    p = sub.add_parser("pods")
    p.add_argument("--pod-name", default=POD_NAME)
    p.set_defaults(func=cmd_pods)
    t = sub.add_parser("terminate")
    t.add_argument("--pod", required=True)
    t.set_defaults(func=cmd_terminate)
    a = ap.parse_args(argv)
    a.func(a)


if __name__ == "__main__":
    main()
