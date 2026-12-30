--!strict

local fmt = require("./fmt")

export type Clock = {
	snap_at_ms: number?,
	pod_started_ms: number?,
}

export type Nav = {
	mode: string,
	tab: string,
}

export type View = {
	panel: any,
	clock: Clock,
	nav: Nav,
	notice: string?,
}

export type StepRow = {
	step: string,
	label: string,
	mark: "cur" | "ok" | "wait",
	at: string?,
}

export type DownloadLine = {
	kind: "verify" | "sha" | "bytes",
	bar: string?,
	gb: string?,
	mbps: string?,
	mbps_tone: string?,
	eta: string?,
}

export type BootHealth = {
	text: string,
	stale: boolean,
}

export type ReadyMem = {
	label: string,
	bar: string,
	text: string,
	gpu: {
		text: string,
		hot: boolean,
	},
}

export type ReadyKill = {
	label: string,
	text: string,
	warn: boolean,
}

export type ReadyView = {
	endpoint: string,
	api_key: string,
	gen: string,
	prompt: string,
	mem: ReadyMem?,
	kill: ReadyKill?,
	uptime: string,
	cost: string,
}

export type FailPrimary = {
	label: string,
	action: "stop" | "start",
	tone: string,
}

export type FailView = {
	message: string,
	tail: { string },
	primary: FailPrimary,
}

local PHASE_WORDS: { [string]: string } = {
	loading = "SCAN",
	no_config = "SETUP",
	off = "OFF",
	booting = "BOOT",
	ready = "RUN",
	stopping = "STOP",
	failed = "FAIL",
}

local PHASE_TONES: { [string]: string } = {
	loading = "cyan",
	no_config = "amber",
	off = "dim",
	booting = "cyan",
	ready = "green",
	stopping = "cyan",
	failed = "red",
}

local function is_finite(n: number): boolean
	return n == n and n ~= math.huge and n ~= -math.huge
end

local function pos_num(values: { [string]: string }?, key: string, fallback: number): number
	if values == nil then
		return fallback
	end
	local raw = values[key]
	if raw == nil then
		return fallback
	end
	local parsed = tonumber(raw)
	if parsed ~= nil and is_finite(parsed) and parsed > 0 then
		return parsed
	end
	return fallback
end

local view = {}

function view.phase_word(p: any): string
	local kind = if p ~= nil and p.phase ~= nil then p.phase.kind else nil
	if type(kind) == "string" then
		return PHASE_WORDS[kind] or ""
	end
	return ""
end

function view.phase_tone(p: any): string
	local kind = if p ~= nil and p.phase ~= nil then p.phase.kind else nil
	if type(kind) == "string" then
		return PHASE_TONES[kind] or "dim"
	end
	return "dim"
end

function view.active(p: any): boolean
	local kind = if p ~= nil and p.phase ~= nil then p.phase.kind else nil
	return kind == "loading" or kind == "booting" or kind == "stopping"
end

function view.can_start(p: any): boolean
	return p ~= nil and p.start_allowed == true and p.readiness ~= nil and p.readiness.cloud_ready == true
end

function view.header_detail(p: any): string
	local pod = if p ~= nil and p.snap ~= nil then p.snap.pod else nil
	if pod ~= nil then
		local parts: { string } = {}
		if type(pod.provider) == "string" and #pod.provider > 0 then
			table.insert(parts, pod.provider)
		end
		if type(pod.detail) == "string" and #pod.detail > 0 then
			table.insert(parts, pod.detail)
		end
		if type(pod.cost_per_hr) == "number" and pod.cost_per_hr > 0 then
			table.insert(parts, fmt.usd(pod.cost_per_hr) .. "/h")
		end
		return table.concat(parts, " · ")
	end
	local kind = if p ~= nil and p.phase ~= nil then p.phase.kind else nil
	if kind == "booting" then
		return "renting " .. tostring(p.provider or "")
	end
	if kind == "off" then
		return "no pod · $0.00/h"
	end
	return ""
end

function view.limits(values: { [string]: string }): string
	return string.format(
		"idle %sm max %sh",
		tostring(pos_num(values, "LOBO_IDLE_MIN", 30)),
		tostring(pos_num(values, "LOBO_MAX_HOURS", 12))
	)
end

function view.elapsed(now_ms: number, at_ms: number?): number
	if at_ms == nil or not is_finite(at_ms) or at_ms <= 0 then
		return 0
	end
	if not is_finite(now_ms) or now_ms < at_ms then
		return 0
	end
	return (now_ms - at_ms) / 1000
end

function view.step_rows(p: any): { StepRow }
	local rows: { StepRow } = {}
	local boot_steps = if p ~= nil and type(p.boot_steps) == "table" then p.boot_steps else {}
	local steps = if p ~= nil and type(p.steps) == "table" then p.steps else {}
	local current = if p ~= nil then p.current_step else nil

	for _, step in boot_steps do
		local found: any = nil
		for _, m in steps do
			if m.step == step then
				found = m
				break
			end
		end
		local label = if step == "download" then "verify model" else step
		local mark: "cur" | "ok" | "wait" = if step == current
			then "cur"
			elseif found ~= nil then "ok"
			else "wait"
		local at = if found ~= nil then fmt.duration(found.at_s) else nil
		table.insert(rows, {
			step = step,
			label = label,
			mark = mark,
			at = at,
		})
	end
	return rows
end

function view.download_line(p: any): DownloadLine?
	local d = if p ~= nil then p.download else nil
	if d == nil or type(d.total) ~= "number" or d.total <= 0 then
		local snap_stage = if p ~= nil and p.snap ~= nil and p.snap.status ~= nil then p.snap.status.stage else nil
		if (p ~= nil and p.up_phase == "verify") or snap_stage == "verify" then
			return { kind = "verify" }
		end
		return nil
	end

	local raster = fmt.bar(d.bytes / d.total, 14)
	if d.verifying then
		return { kind = "sha", bar = raster }
	end

	local eta = if type(d.mbps) == "number" and d.mbps > 0 then (d.total - d.bytes) / (d.mbps * 1e6) else 0
	local mbps_int = math.modf(d.mbps)
	return {
		kind = "bytes",
		bar = raster,
		gb = string.format("%s/%sG", fmt.gb(d.bytes), fmt.gb(d.total)),
		mbps = string.format("%dMB/s", mbps_int),
		mbps_tone = if d.mbps >= 100 then "green" else "amber",
		eta = if eta > 0 then fmt.duration(eta) else nil,
	}
end

function view.boot_elapsed(p: any, now_ms: number): string
	local secs = if p == nil or p.boot_start_ms == nil then 0 else (now_ms - p.boot_start_ms) / 1000
	return "T+" .. fmt.duration(secs)
end

function view.boot_health(p: any, now_ms: number): BootHealth
	if p == nil or type(p.last_update_ms) ~= "number" or not is_finite(p.last_update_ms) then
		return { text = "Waiting for a startup update", stale = true }
	end
	local age = math.max(0, (now_ms - p.last_update_ms) / 1000)
	if age > 45 then
		return { text = "No update for " .. fmt.duration(age) .. " · status unknown", stale = true }
	end
	return { text = "Last update " .. fmt.duration(age) .. " ago", stale = false }
end

function view.ready(p: any, clock: Clock, now_ms: number): ReadyView
	local snap = if p ~= nil then p.snap else nil
	local st = if snap ~= nil then snap.status else nil
	local gpu = if st ~= nil then st.gpu else nil
	local llama = if st ~= nil then st.llama else nil
	local processing = (
		if llama ~= nil and type(llama.requests_processing) == "number" then llama.requests_processing else 0
	) > 0

	local left = 0
	if st ~= nil then
		local snap_elapsed = if processing then 0 else view.elapsed(now_ms, clock.snap_at_ms)
		left = math.max(0, st.kill_in_s - snap_elapsed)
	end

	local uptime = view.elapsed(now_ms, clock.pod_started_ms)

	local api_key = "?"
	if p ~= nil and p.config ~= nil and p.config.values ~= nil and p.config.values.LOBO_API_KEY ~= nil then
		api_key = p.config.values.LOBO_API_KEY
	end

	local mem: ReadyMem? = nil
	if gpu ~= nil then
		mem = {
			label = "vram",
			bar = fmt.bar(gpu.vram_used_mb / math.max(1, gpu.vram_total_mb), 12),
			text = string.format("%.1f/%.1f GB", gpu.vram_used_mb / 1024, gpu.vram_total_mb / 1024),
			gpu = {
				text = "gpu " .. tostring(gpu.util_pct) .. "%",
				hot = gpu.util_pct > 0,
			},
		}
	end

	local kill: ReadyKill? = nil
	if st ~= nil then
		kill = {
			label = "idle-kill ",
			text = fmt.duration(left),
			warn = left < 300,
		}
	end

	local cost = ""
	if snap ~= nil and snap.pod ~= nil then
		cost = fmt.usd((snap.pod.cost_per_hr * uptime) / 3600)
	end

	return {
		endpoint = if p ~= nil and p.endpoint ~= nil then p.endpoint else "?",
		api_key = api_key,
		gen = fmt.tps(if llama ~= nil then llama.gen_tps else nil),
		prompt = fmt.tps(if llama ~= nil then llama.prompt_tps else nil),
		mem = mem,
		kill = kill,
		uptime = fmt.duration(uptime),
		cost = cost,
	}
end

function view.fail(p: any): FailView
	local message = ""
	if p ~= nil and p.phase ~= nil and p.phase.kind == "failed" and type(p.phase.message) == "string" then
		message = p.phase.message
	end

	local tail: { string } = {}
	if p ~= nil and type(p.log_tail) == "table" then
		local len = #p.log_tail
		local start_idx = math.max(1, len - 4)
		for i = start_idx, len do
			table.insert(tail, p.log_tail[i])
		end
	end

	local pod = if p ~= nil and p.snap ~= nil then p.snap.pod else nil
	local primary: FailPrimary = if pod ~= nil
		then {
			label = "STOP " .. tostring(pod.provider),
			action = "stop",
			tone = "red",
		}
		else {
			label = "RETRY",
			action = "start",
			tone = "green",
		}

	return {
		message = message,
		tail = tail,
		primary = primary,
	}
end

function view.stopping(p: any): string
	local pod = if p ~= nil and p.snap ~= nil then p.snap.pod else nil
	local provider = if pod ~= nil and pod.provider ~= nil then pod.provider elseif p ~= nil then p.provider else ""
	return "deleting pod on " .. tostring(provider or "")
end

function view.model_label(m: any): string
	return string.format("%s · %s", m.name, string.lower(m.quant))
end

function view.model_option(m: any): string
	return string.format("%s · %s GB", view.model_label(m), fmt.gb(m.size))
end

function view.model_caption(m: any): string
	local owner = string.split(m.repo, "/")[1] or ""
	return string.format("%s · %s · fits RTX 5090 with 65k context", owner, m.quant)
end

return view
