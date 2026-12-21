--!strict

local view = require("../lib/view")
local cases = require("./fixtures/time_cases")

local fixture_boot = require("./fixtures/panel_boot")
local fixture_boot_verify_sha = require("./fixtures/panel_boot_verify_sha")
local fixture_off = require("./fixtures/panel_off")
local fixture_ready = require("./fixtures/panel_ready")
local fixture_ready_kill_soon = require("./fixtures/panel_ready_kill_soon")
local fixture_fail = require("./fixtures/panel_fail")
local fixture_fail_pod = require("./fixtures/panel_fail_pod")
local fixture_setup = require("./fixtures/panel_setup")

local function deep_clone(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local copy: { [any]: any } = {}
	for k, val in v do
		copy[k] = deep_clone(val)
	end
	return copy
end

test("cloud header and limits", function()
	expect(view.header_detail(deep_clone(fixture_boot.view.panel))).to_be(
		"vast · offer 51401937, 18877 Mbps down, California, US · $0.73/h"
	)
	expect(view.header_detail(deep_clone(fixture_off.view.panel))).to_be("no pod · $0.00/h")
	expect(view.limits({})).to_be("idle 30m max 12h")
	expect(view.limits({ LOBO_IDLE_MIN = "0" })).to_contain("idle 30m")
end)

test("Start requires cloud readiness, including for legacy local-capable readiness", function()
	local s = deep_clone(fixture_off.view.panel)
	s.readiness = nil
	expect(view.can_start(s)).to_be(false)
	s.readiness = deep_clone(fixture_off.view.panel.readiness)
	s.readiness.local_supported = true
	s.readiness.cloud_ready = false
	expect(view.can_start(s)).to_be(false)
	s.readiness.cloud_ready = true
	s.start_allowed = true
	expect(view.can_start(s)).to_be(true)
	s.start_allowed = false
	expect(view.can_start(s)).to_be(false)
end)

test("boot steps and each download state", function()
	local boot_panel = deep_clone(fixture_boot.view.panel)
	local rows = view.step_rows(boot_panel)
	local marks: { string } = {}
	local download_label: string? = nil
	for _, row in rows do
		table.insert(marks, row.mark)
		if row.step == "download" then
			download_label = row.label
		end
	end
	expect(marks).to_equal({ "ok", "ok", "ok", "ok", "cur", "wait", "wait" })
	expect(download_label).to_be("verify model")

	local dl_boot = view.download_line(boot_panel)
	expect(dl_boot ~= nil and dl_boot.kind).to_be("sha")

	local download = deep_clone(fixture_boot.view.panel)
	download.download = {
		bytes = 1000000,
		total = 2000000,
		mbps = 88,
		verifying = false,
	}
	local dl_bytes = view.download_line(download)
	expect(dl_bytes ~= nil and dl_bytes.kind).to_be("bytes")
	expect(dl_bytes ~= nil and dl_bytes.mbps).to_be("88MB/s")
	expect(dl_bytes ~= nil and dl_bytes.mbps_tone).to_be("amber")

	download.download = nil
	download.up_phase = "verify"
	expect(view.download_line(download)).to_equal({ kind = "verify" })

	local dl_sha = view.download_line(deep_clone(fixture_boot_verify_sha.view.panel))
	expect(dl_sha ~= nil and dl_sha.kind).to_be("sha")

	expect(view.boot_elapsed(deep_clone(fixture_boot.view.panel), fixture_boot.now_ms)).to_be("T+1:12")
end)

test("boot freshness never invents a backend update or container readiness", function()
	local s = deep_clone(fixture_boot.view.panel)
	s.last_update_ms = nil
	expect(view.boot_health(s, 120000)).to_equal({
		text = "Waiting for a startup update",
		stale = true,
	})
	s.last_update_ms = 100000
	expect(view.boot_health(s, 120000)).to_equal({
		text = "Last update 0:20 ago",
		stale = false,
	})
	expect(view.boot_health(s, 160000)).to_equal({
		text = "No update for 1:00 · status unknown",
		stale = true,
	})
	expect(view.boot_health(s, 90000)).to_equal({
		text = "Last update 0:00 ago",
		stale = false,
	})
end)

test("cloud ready metrics, GPU memory and cost", function()
	local v = view.ready(deep_clone(fixture_ready.view.panel), deep_clone(fixture_ready.view.clock), fixture_ready.now_ms)
	expect(v.gen).to_be("45.1")
	expect(v.prompt).to_be("504")
	expect(v.cost).to_be("$1.60")
	expect(v.uptime).to_be("2:19:02")
	expect(v.mem ~= nil and v.mem.label).to_be("vram")
	expect(v.mem ~= nil and v.mem.text).to_be("22.8/31.8 GB")
	expect(v.mem ~= nil and v.mem.gpu).to_equal({ text = "gpu 87%", hot = true })
	expect(v.kill ~= nil and v.kill.label).to_be("idle-kill ")

	local v_soon = view.ready(
		deep_clone(fixture_ready_kill_soon.view.panel),
		deep_clone(fixture_ready_kill_soon.view.clock),
		fixture_ready_kill_soon.now_ms
	)
	expect(v_soon.kill ~= nil and v_soon.kill.warn).to_be(true)

	-- Future-timestamp check: uptime == 0 and kill_left does not exceed kill_in_s when snap_at_ms > now_ms
	local future_panel = deep_clone(fixture_ready.view.panel)
	future_panel.snap.status.llama.requests_processing = 0
	local now_ms = fixture_ready.now_ms
	local future_clock = {
		snap_at_ms = now_ms + 15000,
		pod_started_ms = now_ms + 15000,
	}
	expect(view.elapsed(now_ms, future_clock.pod_started_ms)).to_be(0)
	local v_future = view.ready(future_panel, future_clock, now_ms)
	expect(v_future.uptime).to_be("0:00")
	expect(v_future.cost).to_be("$0.00")
	expect(v_future.kill ~= nil and v_future.kill.text).to_be("27:14")

	-- Fractional-second check: 59.6 s formats as 1:00 without premature floor
	local frac_clock = {
		snap_at_ms = now_ms,
		pod_started_ms = now_ms - 59600,
	}
	expect(view.elapsed(now_ms, frac_clock.pod_started_ms)).to_be(59.6)
	local v_frac = view.ready(deep_clone(fixture_ready.view.panel), frac_clock, now_ms)
	expect(v_frac.uptime).to_be("1:00")
end)

test("shared countdown cases and failure action", function()
	for _, c in cases.kill_left do
		local s = deep_clone(fixture_ready.view.panel)
		s.snap.status.kill_in_s = c.kill_in_s
		s.snap.status.llama.requests_processing = c.processing
		local clock = deep_clone(fixture_ready.view.clock)
		local r = view.ready(s, clock, fixture_ready.now_ms + c.since_snap_s * 1000)
		local expected = if c.left_s == 1600 then "26:40" elseif c.left_s == 1634 then "27:14" else "0:00"
		expect(r.kill ~= nil and r.kill.text).to_be(expected)
	end
	expect(view.fail(deep_clone(fixture_fail_pod.view.panel)).primary).to_equal({
		label = "STOP runpod",
		action = "stop",
		tone = "red",
	})
	expect(view.fail(deep_clone(fixture_fail.view.panel)).primary.label).to_be("RETRY")
end)

test("model labels, options and caption come from the catalog", function()
	local off_panel = deep_clone(fixture_off.view.panel)
	local catalog = off_panel.catalog
	local ids: { string } = {}
	for _, m in catalog do
		table.insert(ids, m.id)
	end
	expect(ids).to_equal({ "qwen4-q4" })
	local qwen4 = catalog[1]
	expect(view.model_label(qwen4)).to_be("qwen4-35b-a3b abliterated · ud-q4_k_xl")
	expect(view.model_option(qwen4)).to_be("qwen4-35b-a3b abliterated · ud-q4_k_xl · 36.2 GB")
	expect(view.model_caption(qwen4)).to_be("huihui-ai · UD-Q4_K_XL · fits RTX 5090 with 65k context")
	expect(off_panel.model).to_be("qwen4-q4")
	expect(deep_clone(fixture_setup.view.panel).model).to_be("qwen4-q4")
end)
