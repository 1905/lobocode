--!strict

local clients = require("../lib/clients")
local fixture_ready = require("./fixtures/panel_ready")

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

local function with_overrides(base: { [string]: any }, overrides: { [string]: any }): { [string]: any }
	local copy = deep_clone(base)
	for k, val in overrides do
		copy[k] = val
	end
	return copy
end

local open_code_info: { [string]: any } = {
	path = "/example/config/opencode.jsonc",
	endpoint = "http://127.0.0.1:8933/v1",
	provider = "lobo-cloud",
	model_alias = "running-q6",
	context = 8192,
	can_configure = true,
	reason = nil,
	warnings = {},
}

local open_code_result: { [string]: any } = {
	path = open_code_info.path,
	provider = "lobo-cloud",
	model_alias = "running-q6",
	changed = true,
	message = "Saved.",
	warnings = {},
}

test("Clients disables setup without Ready metadata and ignores stale refresh results", function()
	local state = clients.new(with_overrides(open_code_info, {
		can_configure = false,
		reason = "Start a runtime first.",
	}))
	local started = clients.begin_submit(state)
	expect(started).to_be_nil()
	expect(clients.view(state).path).to_be(open_code_info.path)
	expect(clients.view(state).reason).to_be("Start a runtime first.")

	local s1, gen1 = clients.begin_refresh(state)
	expect(clients.view(s1).disabled).to_be(true)

	local s2, gen2 = clients.begin_refresh(s1)
	local s3 = clients.finish_refresh(s2, gen2, {
		ok = true,
		value = with_overrides(open_code_info, { model_alias = "new-runtime" }),
	})
	local s4 = clients.finish_refresh(s3, gen1, {
		ok = true,
		value = deep_clone(open_code_info),
	})
	expect(clients.view(s4).model).to_be("lobo-cloud/new-runtime")
	expect(s4.refreshing).to_be(false)
end)

test("runtime changes invalidate in-flight success; telemetry ticks do not change Clients runtime key", function()
	local state = clients.new(deep_clone(open_code_info))
	local s1, _, _, gen = clients.begin_submit(state)
	expect(s1).never.to_be_nil()
	local s2 = clients.invalidate(s1 :: clients.ClientsState)
	local s3 = clients.finish_submit(s2, gen :: number, {
		ok = true,
		value = deep_clone(open_code_result),
	})
	expect(s3.result).to_be_nil()
	expect(s3.busy).to_be(false)
	expect(clients.view(s3).disabled).to_be(true)

	local runtime = deep_clone(fixture_ready.view.panel)
	local key = clients.runtime_key(runtime)
	runtime.snap.at = "2030-01-01T00:00:00Z"
	runtime.snap.status.idle_s += 1
	runtime.snap.status.llama.gen_tps += 1
	expect(clients.runtime_key(runtime)).to_be(key)
	runtime.snap.status.boot_id = "replacement-boot"
	expect(clients.runtime_key(runtime)).never.to_be(key)
end)

test("Clients bounds reason and warnings without truncating the submitted file path", function()
	local path = "/example/" .. string.rep("long-folder/", 60) .. "opencode.jsonc"
	local warnings: { string } = {}
	for i = 0, 7 do
		table.insert(warnings, tostring(i) .. string.rep("x", 1000))
	end
	local state = clients.new(with_overrides(open_code_info, {
		path = path,
		reason = string.rep("x", 1000),
		warnings = warnings,
	}))
	local v = clients.view(state)
	expect(v.path).to_be(path)
	expect(#v.reason).to_be(240)
	expect(#v.warnings).to_be(4)
	for _, w in v.warnings do
		expect(#w <= 240).to_be(true)
	end
end)

test("Clients starts checked and preserves explicit uncheck and chosen path across refresh", function()
	local state = clients.new(deep_clone(open_code_info))
	expect(state.make_default).to_be(true)
	local s1 = clients.set_make_default(state, false)
	expect(state.make_default).to_be(true)
	expect(s1.make_default).to_be(false)

	local path = "/example/custom chosen config.jsonc"
	local s2 = clients.begin_choose(s1)
	expect(s2).never.to_be_nil()
	local s3 = clients.finish_choose(s2 :: clients.ClientsState, path)
	expect(s3.busy).to_be(true)
	expect(s3.chosen_path).to_be(path)

	local s4, gen1 = clients.begin_refresh(s3)
	expect(s4.chosen_path).to_be(path)
	local s5 = clients.finish_refresh(s4, gen1, {
		ok = true,
		value = with_overrides(open_code_info, { path = s4.chosen_path }),
	})
	local s6 = clients.end_choose(s5)

	local s7, gen2 = clients.begin_refresh(s6)
	expect(s7.chosen_path).to_be(path)
	local s8 = clients.finish_refresh(s7, gen2, {
		ok = true,
		value = with_overrides(open_code_info, {
			path = s7.chosen_path,
			model_alias = "actual-running-q8",
		}),
	})

	expect(s8.make_default).to_be(false)
	local v = clients.view(s8)
	expect(v.path).to_be(path)
	expect(v.model).to_be("lobo-cloud/actual-running-q8")
	expect(v.endpoint).to_be("http://127.0.0.1:8933/v1")
	expect(v.context).to_be("8,192 context tokens")
	expect(v.disabled).to_be(false)

	local s9 = clients.begin_choose(s8)
	expect(s9).never.to_be_nil()
	local s10 = clients.finish_choose(s9 :: clients.ClientsState, nil)
	local s11 = clients.end_choose(s10)
	expect(clients.view(s11).path).to_be(path)
	expect(s11.make_default).to_be(false)
end)

test("Clients captures submission values and blocks immediate duplicate submissions", function()
	local state = clients.set_make_default(clients.new(deep_clone(open_code_info)), false)
	local s1, path, make_default, gen = clients.begin_submit(state)
	expect(s1).never.to_be_nil()
	expect(path).to_be(open_code_info.path)
	expect(make_default).to_be(false)

	local s2 = clients.set_make_default(s1 :: clients.ClientsState, true)
	local dup = clients.begin_submit(s2)
	expect(dup).to_be_nil()
	expect(s2.busy).to_be(true)
	expect(clients.view(s2).disabled).to_be(true)

	local s3 = clients.finish_submit(s2, gen :: number, {
		ok = true,
		value = deep_clone(open_code_result),
	})
	expect(s3.busy).to_be(false)
	expect(clients.view(s3).result).to_be(
		"Saved. Restart OpenCode to reload. Project settings can override this file."
	)
end)

test("Clients rejects unsafe error text, clears busy and retains restrictions after success", function()
	local state = clients.new(with_overrides(open_code_info, {
		warnings = { "This provider is disabled." },
	}))
	local s1, _, _, gen1 = clients.begin_submit(state)
	expect(s1).never.to_be_nil()
	local s2 = clients.finish_submit(s1 :: clients.ClientsState, gen1 :: number, {
		ok = false,
		error = { kind = "app", message = "secret-key " .. string.rep("x", 5000) },
	})
	expect(s2.busy).to_be(false)
	expect(s2.error).to_be(clients.failure("configure"))
	expect(#s2.error < 160).to_be(true)
	expect(s2.error).never.to_contain("secret-key")
	expect(clients.failure("configure", {
		kind = "opencode",
		message = string.rep("x", 5000),
	})).to_be(clients.failure("configure"))
	expect(clients.failure("configure", {
		kind = "opencode",
		message = "unsafe\nnewline",
	})).to_be(clients.failure("configure"))

	local s3, _, _, gen2 = clients.begin_submit(s2)
	expect(s3).never.to_be_nil()
	local s4 = clients.finish_submit(s3 :: clients.ClientsState, gen2 :: number, {
		ok = false,
		error = {
			kind = "opencode",
			message = "Runtime authentication failed. Check the API key.",
		},
	})
	expect(s4.error).to_be("Runtime authentication failed. Check the API key.")

	local s5, _, _, gen3 = clients.begin_submit(s4)
	expect(s5).never.to_be_nil()
	local s6 = clients.finish_submit(s5 :: clients.ClientsState, gen3 :: number, {
		ok = true,
		value = with_overrides(open_code_result, {
			changed = false,
			warnings = { "This provider is disabled." },
		}),
	})
	expect(clients.view(s6).warnings).to_equal({ "This provider is disabled." })
	expect(clients.view(s6).result).to_contain("Project settings can override this file.")
end)

test("re-entering Clients during Configure keeps the operation and success visible", function()
	local state = clients.set_make_default(clients.new(deep_clone(open_code_info)), false)
	local s1, _, _, gen = clients.begin_submit(state)
	expect(s1).never.to_be_nil()
	local submitting = s1 :: clients.ClientsState
	expect(clients.can_enter(submitting)).to_be(false)
	expect(submitting.busy).to_be(true)
	expect(submitting.make_default).to_be(false)

	local s2 = clients.finish_submit(submitting, gen :: number, {
		ok = true,
		value = deep_clone(open_code_result),
	})
	expect(s2.result).to_equal(open_code_result)
	expect(clients.view(s2).result).to_contain("Saved. Restart OpenCode")
end)

test("a valid chosen file works after invalid default discovery", function()
	local state = clients.new()
	local s1, gen1 = clients.begin_refresh(state)
	local s2 = clients.finish_refresh(s1, gen1, {
		ok = false,
		error = { kind = "app", message = "invalid default" },
	})
	expect(clients.view(s2).disabled).to_be(true)

	local path = "/example/valid/opencode.json"
	local s3 = clients.begin_choose(s2)
	expect(s3).never.to_be_nil()
	local s4 = clients.finish_choose(s3 :: clients.ClientsState, path)
	local s5, gen2 = clients.begin_refresh(s4)
	expect(s5.chosen_path).to_be(path)
	local s6 = clients.finish_refresh(s5, gen2, {
		ok = true,
		value = with_overrides(open_code_info, { path = path }),
	})
	local s7 = clients.end_choose(s6)
	expect(clients.view(s7).path).to_be(path)
	expect(clients.view(s7).disabled).to_be(false)
	expect(s7.error).to_be("")
end)
