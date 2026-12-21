#!/usr/bin/env python3
import json
import re
import unittest

import spec_bench as sb


def row(config, workload, tok_s, rep=1, mode="greedy", label="sweep", sha="a", **kw):
    r = {"kind": "row", "label": label, "config": config, "workload": workload, "mode": mode, "rep": rep,
         "predicted_per_second": tok_s, "prompt_per_second": 1000.0, "prompt_ms": 500.0,
         "predicted_n": 100, "text_sha256": sha}
    r.update(kw)
    return r


def sweep(configs):
    """configs: {name: {workload: tok_s}}; every config writes two greedy reps."""
    return [row(c, w, v, rep=rep) for c, ws in configs.items() for w, v in ws.items() for rep in (1, 2)]


class Pure(unittest.TestCase):
    def test_median(self):
        self.assertEqual(sb.median([3, 1, 2]), 2)
        self.assertEqual(sb.median([1, 2, 3, 4]), 2.5)
        self.assertEqual(sb.median([7]), 7)
        self.assertEqual(sb.median([None, 5]), 5)
        self.assertIsNone(sb.median([]))

    def test_output_sha_ignores_tool_call_ids(self):
        call = {"type": "function", "function": {"name": "read_file", "arguments": "{\"path\": \"a\"}"}}
        a = sb.output_sha({"content": "", "tool_calls": [{**call, "id": "x1"}]})
        self.assertEqual(a, sb.output_sha({"content": None, "tool_calls": [{**call, "id": "y2"}]}))
        self.assertNotEqual(a, sb.output_sha({"content": "", "tool_calls": [{**call, "function": {
            "name": "read_file", "arguments": "{\"path\": \"b\"}"}}]}))

    def test_merge_args_replaces_overridden_single_value_flags(self):
        merged = sb.merge_args(
            sb.BASE_ARGS,
            ["--load-mode", "mmap", "--lazy-mode", "on", "-ctk", "q8_0", "-ctv", "q8_0", "-ub", "512"],
        )
        self.assertNotIn("none", merged)
        self.assertNotIn("--cache-type-k", merged)
        self.assertNotIn("--cache-type-v", merged)
        self.assertEqual(merged.count("--load-mode"), 1)
        self.assertEqual(merged.count("--lazy-mode"), 1)
        self.assertEqual(merged.count("-ub"), 1)
        self.assertIn("-ot", merged)
        self.assertIn("per_layer_token_embd=CPU", merged)
        self.assertEqual(merged[-6:], ["-ctk", "q8_0", "-ctv", "q8_0", "-ub", "512"])

    def test_parse_sse_lines_tracks_ttft_reasoning_and_tool_calls(self):
        times = iter([10.5, 11.2, 11.8, 12.1])
        chunks = [
            {"choices": [{"delta": {"reasoning_content": "plan "}}]},
            {"choices": [{"delta": {"content": "hello "}}]},
            {"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "type": "function",
                                                    "function": {"name": "read_file", "arguments": "{\"path\":"}}]}}]},
            {"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "\"src/main.rs\"}"}}]},
                          "finish_reason": "tool_calls"}],
             "timings": {"predicted_per_second": 123.4, "prompt_ms": 400.0}},
        ]
        lines = [f"data: {json.dumps(c)}\n".encode() for c in chunks] + [b"data: [DONE]\n"]
        msg, timings, _usage, finish_reason, ttft_s, first_answer_s = sb.parse_sse_lines(
            lines, t0=10.0, clock=lambda: next(times)
        )
        self.assertEqual(msg["reasoning_content"], "plan ")
        self.assertEqual(msg["content"], "hello ")
        self.assertEqual(msg["tool_calls"][0]["function"]["name"], "read_file")
        self.assertEqual(json.loads(msg["tool_calls"][0]["function"]["arguments"]), {"path": "src/main.rs"})
        self.assertEqual(finish_reason, "tool_calls")
        self.assertAlmostEqual(ttft_s, 0.5)
        self.assertAlmostEqual(first_answer_s, 1.2)
        self.assertEqual(timings["predicted_per_second"], 123.4)

    def test_extract_ssh_addr_v2_and_legacy(self):
        self.assertEqual(
            sb.extract_ssh_addr({"ssh": {"direct": {"host": "1.2.3.4", "port": 22022}}}),
            ("1.2.3.4", 22022),
        )
        self.assertEqual(
            sb.extract_ssh_addr({"runtime": {"ports": [{"ip": "5.6.7.8", "private": 22, "public": 31000}]}}),
            ("5.6.7.8", 31000),
        )
        self.assertEqual(
            sb.extract_ssh_addr({"publicIp": "9.9.9.9", "portMappings": {"22": 40000}}),
            ("9.9.9.9", 40000),
        )

    def test_parse_stage_spec(self):
        self.assertEqual(
            sb.parse_stage_spec("dymoo/Qwen4-35B-A3B-DFlash2:gguf/file.gguf"),
            ("dymoo/Qwen4-35B-A3B-DFlash2", "gguf/file.gguf", "file.gguf"),
        )
        self.assertEqual(
            sb.parse_stage_spec("org/repo:sub/a.gguf:custom.gguf"),
            ("org/repo", "sub/a.gguf", "custom.gguf"),
        )

    def test_summarize_without_prompt_rates(self):
        r = row("off", "W1", 50)
        r["prompt_per_second"] = None
        self.assertIsNone(sb.summarize([r])[("sweep", "off", "W1", "greedy")]["prompt_tok_s"])

    def test_summarize_prefers_streamed_ttft(self):
        r = row("off", "W1", 50, ttft_s=0.123, first_answer_s=0.456)
        s = sb.summarize([r])[("sweep", "off", "W1", "greedy")]
        self.assertAlmostEqual(s["ttft_s"], 0.123)
        self.assertAlmostEqual(s["cold_ttft_s"], 0.123)
        self.assertAlmostEqual(s["first_answer_s"], 0.456)

    def test_summarize_drops_warmup_and_errors(self):
        rows = [row("off", "W1", 999, rep=0, warmup=True), row("off", "W1", 50),
                row("off", "W1", 60, rep=2), row("off", "W1", None, rep=3, error="timeout")]
        s = sb.summarize(rows)[("sweep", "off", "W1", "greedy")]
        self.assertEqual((s["tok_s"], s["n"], s["cold_ttft_s"]), (55, 2, 0.5))

    def test_summarize_accept_rate(self):
        rows = [row("mtp2", "W1", 70, draft_n=10, draft_n_accepted=7),
                row("mtp2", "W1", 70, rep=2, draft_n=10, draft_n_accepted=9)]
        self.assertAlmostEqual(sb.summarize(rows)[("sweep", "mtp2", "W1", "greedy")]["accept_rate"], 0.8)

    def test_gate_picks_best_chat_gain(self):
        rows = sweep({"off": {"W1": 50, "W2": 50, "W3": 50},
                      "mtp2": {"W1": 65, "W2": 60, "W3": 70},
                      "ngram": {"W1": 56, "W2": 56, "W3": 150}})
        s = sb.summarize(rows)
        winner, reasons = sb.gate(s, sb.greedy_matches(rows, "sweep"), "sweep")
        self.assertEqual(winner, "mtp2")
        self.assertEqual(reasons, [])

    def test_gate_rejects_small_chat_gain(self):
        rows = sweep({"off": {"W1": 50, "W2": 50}, "ngram": {"W1": 52, "W2": 53}})
        s = sb.summarize(rows)
        winner, reasons = sb.gate(s, sb.greedy_matches(rows, "sweep"), "sweep")
        self.assertIsNone(winner)
        self.assertIn("chat gain", reasons[0])

    def test_gate_rejects_slower_workload(self):
        rows = sweep({"off": {"W1": 50, "W2": 50, "W4": 50}, "mtp3": {"W1": 70, "W2": 70, "W4": 45}})
        s = sb.summarize(rows)
        winner, reasons = sb.gate(s, sb.greedy_matches(rows, "sweep"), "sweep")
        self.assertIsNone(winner)
        self.assertIn("slower", reasons[0])

    def test_gate_rejects_greedy_mismatch(self):
        rows = sweep({"off": {"W1": 50, "W2": 50}})
        rows += [row("mtp2", w, 70, rep=rep, sha="b") for w in ("W1", "W2") for rep in (1, 2)]
        s = sb.summarize(rows)
        matches = sb.greedy_matches(rows, "sweep")
        self.assertEqual(matches["mtp2"], (0, 4))
        winner, reasons = sb.gate(s, matches, "sweep")
        self.assertIsNone(winner)
        self.assertIn("greedy match 0/4", reasons[0])

    def test_gate_allowed_filter(self):
        rows = sweep({"off": {"W1": 50, "W2": 50}, "dflash7": {"W1": 90, "W2": 90},
                      "mtp2": {"W1": 60, "W2": 60}})
        s = sb.summarize(rows)
        winner, _ = sb.gate(s, sb.greedy_matches(rows, "sweep"), "sweep", allowed={"mtp2"})
        self.assertEqual(winner, "mtp2")

    def test_compare_before_after(self):
        rows = [row("before", "W1", 40, label="before"), row("after", "W1", 60, label="after"),
                row("before", "W3", 40, label="before")]
        pairs = sb.compare(sb.summarize(rows))
        self.assertEqual(pairs, {("W1", "greedy"): (40, 60, 1.5)})

    def test_report_mentions_winner_and_spend(self):
        rows = sweep({"off": {"W1": 50, "W2": 50}, "mtp2": {"W1": 65, "W2": 60}})
        rows.append({"kind": "spend", "label": "sweep", "usd": 1.25})
        text = sb.report_md(rows)
        self.assertIn("Gate winner: `mtp2`", text)
        self.assertIn("$1.25", text)

    def test_base_args_mirror_agent(self):
        src = (sb.ROOT / "crates/lobo-agent/src/process.rs").read_text()
        start = src.index("pub fn to_args")
        end = src.index("args.extend(self.reasoning.args());", start)
        body = src[start:end]
        rust = re.findall(r'^\s*"([^"]+)",$', body, re.M)
        # The Rust list binds model, alias, host, port, ctx, and engram load/lazy modes from fields;
        # the bench fills them in with the >= 48 GiB RAM-resident defaults.
        bound = ("-m", "--alias", "--host", "--port", "-c", "--load-mode", "--lazy-mode")
        fixed = [a for i, a in enumerate(sb.BASE_ARGS)
                 if i == 0 or sb.BASE_ARGS[i - 1] not in bound]
        self.assertEqual(rust, fixed)
        self.assertIn(sb.MODEL["file"], sb.BASE_ARGS[1])
        self.assertIn('("none", "off")', body)
        self.assertIn('("mmap", "on")', body)
        self.assertIn("--load-mode", sb.BASE_ARGS)
        self.assertEqual(sb.BASE_ARGS[sb.BASE_ARGS.index("--load-mode") + 1], "none")
        self.assertEqual(sb.BASE_ARGS[sb.BASE_ARGS.index("--lazy-mode") + 1], "off")

    def test_shipped_mode_mirrors_agent(self):
        src = (sb.ROOT / "crates/lobo-agent/src/process.rs").read_text()
        consts = dict(re.findall(r"pub const (\w+): u32 = (\d+);", src))
        self.assertEqual(sb.CONFIGS["mtp-ngram"],
                         ["--spec-type", "draft-mtp,ngram-mod", "--spec-draft-n-max", consts["MTP_DRAFT_MAX"]])
        # The bench leaves ngram-mod at llama.cpp's defaults; the agent passes the same values.
        self.assertEqual((consts["NGRAM_MATCH"], consts["NGRAM_MIN"], consts["NGRAM_MAX"]), ("24", "48", "64"))

    def test_workloads_are_pinned(self):
        ws = sb.workloads()
        self.assertEqual([w["id"] for w in ws], ["W1", "W2", "W3", "W4", "W5", "W6"])
        self.assertIn("fn last_line", ws[2]["messages"][0]["content"])


if __name__ == "__main__":
    unittest.main()
