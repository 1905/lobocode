--!strict

export type Envelope = {
	ok: boolean,
	value: any?,
	error: { kind: string, message: string }?,
}

export type ClientsState = {
	make_default: boolean,
	busy: boolean,
	refreshing: boolean,
	chosen_path: string?,
	info: any?,
	result: any?,
	error: string,
	generation: number,
}

export type ClientsView = {
	path: string,
	endpoint: string,
	model: string,
	context: string?,
	disabled: boolean,
	reason: string,
	warnings: { string },
	result: string,
}

export type ClientsAction = "load" | "choose" | "configure"

local FALLBACK_FAILURE: { [string]: string } = {
	load = "Cannot read OpenCode setup. Refresh and retry.",
	choose = "Cannot choose that OpenCode config. Choose an existing JSON or JSONC file.",
	configure = "OpenCode setup failed. Check the config and running model, then retry.",
}

local function has_control_char(text: string): boolean
	for i = 1, #text do
		local b = string.byte(text, i)
		if b < 32 or b == 127 then
			return true
		end
	end
	return false
end

local function bounded_setup_text(text: string): string
	local ok_offset, offset = pcall(utf8.offset, text, 241, 1)
	if ok_offset and type(offset) == "number" then
		return string.sub(text, 1, offset - 1)
	end
	if #text <= 240 then
		return text
	end
	return string.sub(text, 1, 240)
end

local function format_en_us(n: number): string
	local s = tostring(n)
	local sign, int_part, frac_part = string.match(s, "^(-?)(%d+)(.*)$")
	if int_part == nil then
		return s
	end
	local rev = string.reverse(int_part)
	local grouped = string.gsub(rev, "(%d%d%d)", "%1,")
	grouped = string.gsub(grouped, ",$", "")
	return (sign or "") .. string.reverse(grouped) .. (frac_part or "")
end

local function encode_part(v: any): string
	local t = type(v)
	if t == "nil" then
		return "n"
	elseif t == "boolean" then
		return if v then "b1" else "b0"
	elseif t == "number" then
		return "d:" .. tostring(v)
	else
		local s = tostring(v)
		return string.format("s%d:%s", #s, s)
	end
end

local function disable_info(info: any): any
	if info == nil then
		return nil
	end
	local copy = table.clone(info)
	copy.can_configure = false
	return copy
end

local clients = {}

function clients.new(info: any?): ClientsState
	return {
		make_default = true,
		busy = false,
		refreshing = false,
		chosen_path = nil,
		info = info,
		result = nil,
		error = "",
		generation = 0,
	}
end

function clients.failure(action: ClientsAction, err: any?): string
	if type(err) == "table" and err.kind == "opencode" and type(err.message) == "string" then
		local msg = err.message
		if #msg > 0 and #msg <= 240 and not has_control_char(msg) then
			return msg
		end
	end
	return FALLBACK_FAILURE[action] or FALLBACK_FAILURE.configure
end

function clients.view(s: ClientsState): ClientsView
	local i = s.info
	local target_path: string? = if s.chosen_path ~= nil then s.chosen_path elseif i ~= nil then i.path else nil
	local path = if type(target_path) == "string" then target_path else ""

	local endpoint = if i ~= nil and type(i.endpoint) == "string" then i.endpoint else "No active endpoint"
	local model = if i ~= nil
			and type(i.provider) == "string"
			and #i.provider > 0
			and type(i.model_alias) == "string"
			and #i.model_alias > 0
		then i.provider .. "/" .. i.model_alias
		else "No running model"

	local context: string? = nil
	if i ~= nil and type(i.context) == "number" then
		context = format_en_us(i.context) .. " context tokens"
	end

	local can_configure = i ~= nil and i.can_configure == true
	local disabled = s.busy or s.refreshing or not can_configure or path == ""

	local reason = if i ~= nil and type(i.reason) == "string" and #i.reason > 0
		then bounded_setup_text(i.reason)
		else ""

	local warnings: { string } = {}
	local seen: { [string]: boolean } = {}
	local function add_warnings(list: any)
		if type(list) ~= "table" then
			return
		end
		for _, w in list do
			if type(w) == "string" and not seen[w] then
				seen[w] = true
				if #warnings < 4 then
					table.insert(warnings, bounded_setup_text(w))
				end
			end
		end
	end
	if i ~= nil then
		add_warnings(i.warnings)
	end
	if s.result ~= nil then
		add_warnings(s.result.warnings)
	end

	local result = if s.result ~= nil
		then "Saved. Restart OpenCode to reload. Project settings can override this file."
		else ""

	return {
		path = path,
		endpoint = endpoint,
		model = model,
		context = context,
		disabled = disabled,
		reason = reason,
		warnings = warnings,
		result = result,
	}
end

function clients.runtime_key(p: any): string
	local snap = if p ~= nil then p.snap else nil
	local pod = if snap ~= nil then snap.pod else nil
	local st = if snap ~= nil then snap.status else nil
	local cfg = if p ~= nil then p.config else nil
	local parts: { string } = {
		encode_part(if p ~= nil and p.phase ~= nil then p.phase.kind else nil),
		encode_part(if p ~= nil then p.provider else nil),
		encode_part(if p ~= nil then p.model else nil),
		encode_part(if p ~= nil then p.endpoint else nil),
		encode_part(if pod ~= nil then pod.provider else nil),
		encode_part(if pod ~= nil then pod.id else nil),
		encode_part(if st ~= nil then st.boot_id else nil),
		encode_part(if st ~= nil then st.model else nil),
		encode_part(if st ~= nil then st.ctx else nil),
		encode_part(if cfg ~= nil then cfg.path else nil),
		encode_part(if cfg ~= nil and cfg.set ~= nil then cfg.set.LOBO_API_KEY else nil),
	}
	return table.concat(parts, "|")
end

function clients.invalidate(s: ClientsState): ClientsState
	local next_s = table.clone(s)
	next_s.generation = s.generation + 1
	next_s.refreshing = false
	next_s.result = nil
	next_s.info = disable_info(s.info)
	return next_s
end

function clients.can_enter(s: ClientsState): boolean
	return not s.busy and not s.refreshing
end

function clients.begin_refresh(s: ClientsState): (ClientsState, number)
	local generation = s.generation + 1
	local next_s = table.clone(s)
	next_s.generation = generation
	next_s.refreshing = true
	next_s.error = ""
	return next_s, generation
end

function clients.finish_refresh(s: ClientsState, generation: number, r: Envelope): ClientsState
	local next_s = table.clone(s)
	if generation ~= s.generation then
		return next_s
	end
	if r.ok then
		next_s.info = r.value
	else
		next_s.info = disable_info(s.info)
		next_s.error = clients.failure("load", r.error)
	end
	next_s.refreshing = false
	return next_s
end

function clients.begin_choose(s: ClientsState): ClientsState?
	if s.busy then
		return nil
	end
	local next_s = table.clone(s)
	next_s.busy = true
	next_s.error = ""
	return next_s
end

function clients.finish_choose(s: ClientsState, path: string?): ClientsState
	local next_s = table.clone(s)
	if path ~= nil then
		next_s.chosen_path = path
		next_s.result = nil
	end
	return next_s
end

function clients.fail_choose(s: ClientsState, err: any?): ClientsState
	local next_s = table.clone(s)
	next_s.error = clients.failure("choose", err)
	next_s.busy = false
	return next_s
end

function clients.end_choose(s: ClientsState): ClientsState
	local next_s = table.clone(s)
	next_s.busy = false
	return next_s
end

function clients.set_make_default(s: ClientsState, v: boolean): ClientsState
	local next_s = table.clone(s)
	next_s.make_default = v
	return next_s
end

function clients.begin_submit(s: ClientsState): (ClientsState?, string?, boolean?, number?)
	local v = clients.view(s)
	if v.disabled then
		return nil, nil, nil, nil
	end
	local next_s = table.clone(s)
	next_s.busy = true
	next_s.error = ""
	next_s.result = nil
	return next_s, v.path, s.make_default, s.generation
end

function clients.finish_submit(s: ClientsState, generation: number, r: Envelope): ClientsState
	local next_s = table.clone(s)
	if generation == s.generation then
		if r.ok then
			next_s.result = r.value
		else
			next_s.error = clients.failure("configure", r.error)
		end
	end
	next_s.busy = false
	return next_s
end

return clients
