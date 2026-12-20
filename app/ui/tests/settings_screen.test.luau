--!strict

local settings = require("../lib/settings")
local clients = require("../lib/clients")
local fixture_off = require("./fixtures/panel_off")
local fixture_ready = require("./fixtures/panel_ready")
local fixture_settings = require("./fixtures/settings")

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

local function make_view(base_fix: any, mode: string, tab: string): any
	local v = deep_clone(base_fix.view)
	v.nav = { mode = mode, tab = tab }
	return v
end

local function mount_settings(tab: string, seed_config: boolean?): TestApp
	local app = mount()
	app:resize(520, 900)
	if seed_config then
		app:set_state("config", deep_clone(fixture_settings.config))
		app:set_state("fields", settings.load_fields(fixture_settings.config))
	end
	app:set_state("view", make_view(fixture_off, "settings", tab))
	app:frames(2)
	return app
end

test("tabs switch only via view.nav", function()
	local app = mount_settings("cloud", true)
	expect(app:has("#settings")).to_be(true)
	expect(app:has("#section-cloud")).to_be(true)
	expect(app:has("#section-defaults")).to_be(false)
	expect(app:text("#tab-cloud")).to_be("Cloud")
	expect(app:text("#tab-defaults")).to_be("Defaults")
	expect(app:text("#tab-clients")).to_be("Clients")
	expect(app:error()).to_be_nil()

	app:click("#tab-defaults")
	expect(app:error()).to_contain("navigate")
	expect(app:has("#section-cloud")).to_be(true)
	expect(app:has("#section-defaults")).to_be(false)

	app:set_state("view", make_view(fixture_off, "settings", "defaults"))
	app:frames(2)
	expect(app:has("#section-defaults")).to_be(true)
	expect(app:has("#section-cloud")).to_be(false)
end)

test("secret inputs are secure", function()
	local app = mount_settings("cloud", true)
	app:copy("keep")

	local secret_ids = {
		"#field-RUNPOD_API_KEY",
		"#field-VASTAI_API_KEY",
		"#field-LIUM_API_KEY",
	}
	for _, selector in secret_ids do
		app:fill(selector, "synthetic-secret-marker-0123")
		app:command("select-all")
		app:command("copy")
		expect(app:clipboard()).to_be("keep")
	end

	app:fill("#field-LOBO_CLOUD_PORT", "9876")
	app:command("select-all")
	app:command("copy")
	expect(app:clipboard()).to_be("9876")
	expect(app:error()).to_be_nil()
end)

test("REVERT restores fields", function()
	local app = mount_settings("cloud", true)
	expect(app:text("#field-LOBO_CLOUD_PORT")).to_be("8933")

	app:fill("#field-LOBO_CLOUD_PORT", "9999")
	expect(app:text("#field-LOBO_CLOUD_PORT")).to_be("9999")

	app:click("#revert")
	app:frames(2)
	expect(app:text("#field-LOBO_CLOUD_PORT")).to_be("8933")

	app:set_state("view", make_view(fixture_off, "settings", "defaults"))
	app:frames(2)
	expect(app:has("#field-LOBO_CLOUD")).to_be(true)
	expect(app:text("#field-LOBO_CLOUD-secure")).to_be("[secure]")
	expect(app:text("#field-LOBO_CLOUD-community")).to_be(" community ")
	expect(app:error()).to_be_nil()
end)

test("unsaved draft survives switching panel and settings", function()
	local app = mount_settings("cloud", true)
	app:fill("#field-LOBO_CLOUD_PORT", "9999")
	expect(app:text("#field-LOBO_CLOUD_PORT")).to_be("9999")

	app:set_state("view", make_view(fixture_off, "panel", "cloud"))
	app:frames(2)
	expect(app:has("#panel")).to_be(true)
	expect(app:has("#settings")).to_be(false)

	app:set_state("view", make_view(fixture_off, "settings", "cloud"))
	app:frames(2)
	expect(app:has("#settings")).to_be(true)
	expect(app:text("#field-LOBO_CLOUD_PORT")).to_be("9999")
	expect(app:error()).to_be_nil()
end)

test("Cmd+S while saving or before config loads is safe", function()
	local app1 = mount_settings("cloud", true)
	app1:set_state("status", "in-flight")
	app1:set_state("saving", true)
	app1:command("save")
	app1:frames(2)
	expect(app1:state("saving")).to_be(true)
	expect(app1:state("status")).to_be("in-flight")
	expect(app1:error()).to_be_nil()

	local app2 = mount_settings("cloud", false)
	app2:frames(4)
	expect(app2:state("config")).to_be_nil()
	expect(app2:state("saving")).to_be(false)
	app2:command("save")
	app2:frames(4)
	expect(app2:state("saving")).to_be(false)
	local f2_cmd: any = app2:state("fields")
	expect(f2_cmd.new_api_key).to_be_nil()
	expect(app2:error()).to_be_nil()
	app2:click("#save")
	app2:frames(4)
	expect(app2:state("saving")).to_be(false)
	local f2_click: any = app2:state("fields")
	expect(f2_click.new_api_key).to_be_nil()
	expect(app2:error()).to_be_nil()
end)

test("the clients tab hides SAVE", function()
	local app = mount_settings("cloud", true)
	expect(app:has("#save")).to_be(true)
	expect(app:has("#revert")).to_be(true)
	expect(app:has("#config-path")).to_be(true)

	app:set_state("view", make_view(fixture_off, "settings", "clients"))
	app:frames(2)
	expect(app:has("#section-clients")).to_be(true)
	expect(app:has("#save")).to_be(false)
	expect(app:has("#revert")).to_be(false)
	expect(app:has("#config-path")).to_be(false)
	expect(app:has("#clients-choose")).to_be(true)
	expect(app:has("#clients-configure")).to_be(true)
	expect(app:error()).to_be_nil()
end)

test("runtime key transition while Clients is open invalidates and triggers refresh", function()
	local app = mount_settings("clients", true)
	app:frames(3)

	app:set_state(
		"clients",
		clients.new({
			path = "/tmp/opencode.jsonc",
			endpoint = "http://127.0.0.1:8933/v1",
			provider = "lobo-cloud",
			model_alias = "qwen4-q4",
			context = 65536,
			can_configure = true,
			reason = nil,
			warnings = {},
		})
	)
	app:frames(1)

	local before: any = app:state("clients")
	expect(before.generation).to_be(0)
	expect(before.info.can_configure).to_be(true)

	app:set_state("view", make_view(fixture_ready, "settings", "clients"))
	app:frames(4)

	local after: any = app:state("clients")
	expect(after.generation >= 2).to_be(true)
	expect(after.info.can_configure).to_be(false)
	expect(after.refreshing).to_be(false)
	expect(after.error).to_be(clients.failure("load"))
	expect(app:text("#clients-error")).to_be(clients.failure("load"))
	expect(app:error()).to_be_nil()
end)

test("clients choose cancel clears busy", function()
	local app = mount_settings("clients", true)
	app:frames(3)

	app:click("#clients-choose")
	app:frames(4)

	local state: any = app:state("clients")
	expect(state.busy).to_be(false)
	expect(app:error()).to_be_nil()
end)
