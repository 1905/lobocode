--!strict

local fixture_loading = require("./fixtures/panel_loading")
local fixture_setup = require("./fixtures/panel_setup")
local fixture_off = require("./fixtures/panel_off")
local fixture_off_nokeys = require("./fixtures/panel_off_nokeys")
local fixture_off_one_provider = require("./fixtures/panel_off_one_provider")
local fixture_boot = require("./fixtures/panel_boot")
local fixture_boot_verify_sha = require("./fixtures/panel_boot_verify_sha")
local fixture_ready = require("./fixtures/panel_ready")
local fixture_ready_warning = require("./fixtures/panel_ready_warning")
local fixture_ready_kill_soon = require("./fixtures/panel_ready_kill_soon")
local fixture_stopping = require("./fixtures/panel_stopping")
local fixture_fail = require("./fixtures/panel_fail")
local fixture_fail_pod = require("./fixtures/panel_fail_pod")

local function load_fixture(fix: any): TestApp
	local app = mount()
	app:set_state("now_s", math.floor(fix.now_ms / 1000))
	app:set_state("view", fix.view)
	app:frames(2)
	return app
end

test("every fixture shows its phase word", function()
	local cases: { { fix: any, word: string } } = {
		{ fix = fixture_loading, word = "SCAN" },
		{ fix = fixture_setup, word = "SETUP" },
		{ fix = fixture_off, word = "OFF" },
		{ fix = fixture_off_nokeys, word = "OFF" },
		{ fix = fixture_off_one_provider, word = "OFF" },
		{ fix = fixture_boot, word = "BOOT" },
		{ fix = fixture_boot_verify_sha, word = "BOOT" },
		{ fix = fixture_ready, word = "RUN" },
		{ fix = fixture_ready_warning, word = "RUN" },
		{ fix = fixture_ready_kill_soon, word = "RUN" },
		{ fix = fixture_stopping, word = "STOP" },
		{ fix = fixture_fail, word = "FAIL" },
		{ fix = fixture_fail_pod, word = "FAIL" },
	}

	for _, c in cases do
		local app = load_fixture(c.fix)
		expect(app:text("#phase-word")).to_be(c.word)
		expect(app:error()).to_be_nil()
	end
end)

test("footer links are present", function()
	local app = load_fixture(fixture_off)
	expect(app:text("#nav-settings")).to_be("settings ⌘,")
	expect(app:text("#nav-config")).to_be("config")
	expect(app:text("#nav-logs")).to_be("logs")
	expect(app:text("#nav-quit")).to_be("quit ⌘q")
	expect(app:error()).to_be_nil()
end)

test("setup and no-key states offer SETUP, not START", function()
	local setup_app = load_fixture(fixture_setup)
	expect(setup_app:has("#setup")).to_be(true)
	expect(setup_app:text("#setup")).to_be("[ SETUP ]")
	expect(setup_app:has("#start")).to_be(false)
	expect(setup_app:text("#config-path")).to_contain("config.env")
	expect(setup_app:tree("#panel")).to_contain("no usable config yet")
	expect(setup_app:error()).to_be_nil()

	local nokeys_app = load_fixture(fixture_off_nokeys)
	expect(nokeys_app:has("#setup")).to_be(true)
	expect(nokeys_app:text("#setup")).to_be("[ SETUP ]")
	expect(nokeys_app:has("#start")).to_be(false)
	expect(nokeys_app:tree("#panel")).to_contain("no keys")
	expect(nokeys_app:error()).to_be_nil()
end)

test("off offers START and a provider picker with two cloud providers", function()
	local app = load_fixture(fixture_off)
	expect(app:has("#start")).to_be(true)
	expect(app:text("#start")).to_be("[ START ]")
	expect(app:has("#provider")).to_be(true)
	expect(app:text("#provider-runpod")).to_be(" runpod ")
	expect(app:text("#provider-vast")).to_be("[vast]")
	expect(app:text("#limits")).to_be("idle 30m max 12h")
	expect(app:text("#header-detail")).to_be("no pod · $0.00/h")
	expect(app:tree("#panel")).to_contain("36.2 GB")
	expect(app:error()).to_be_nil()
end)

test("one provider shows text, not a picker", function()
	local app = load_fixture(fixture_off_one_provider)
	expect(app:has("#start")).to_be(true)
	expect(app:has("#provider")).to_be(false)
	expect(app:has("#provider-runpod")).to_be(false)
	expect(app:has("#provider-text")).to_be(true)
	expect(app:tree("#provider-text")).to_contain("runpod")
	expect(app:error()).to_be_nil()
end)

test("boot shows seven steps, the download line and T+ elapsed", function()
	local app = load_fixture(fixture_boot)
	local steps = { "rent", "container", "tunnel", "gpu", "download", "load", "ready" }
	for _, step in steps do
		expect(app:has("#step-" .. step)).to_be(true)
	end
	expect(app:text("#step-rent")).to_be("[ OK ]")
	expect(app:text("#step-download")).to_be("[ >> ]")
	expect(app:text("#step-load")).to_be("[ .. ]")
	expect(app:has("#download-line")).to_be(true)
	expect(app:text("#download-line")).to_contain("verify sha256")
	expect(app:text("#boot-elapsed")).to_be("T+1:12")
	expect(app:has("#boot-health")).to_be(true)
	expect(app:text("#abort")).to_be("[ ABORT ]")
	expect(app:error()).to_be_nil()

	local sha_app = load_fixture(fixture_boot_verify_sha)
	expect(sha_app:has("#download-line")).to_be(true)
	expect(sha_app:text("#download-line")).to_contain("verify sha256")
	expect(sha_app:error()).to_be_nil()
end)

test("ready shows copy rows, OpenCode, countdown, uptime, cost and STOP", function()
	local app = load_fixture(fixture_ready)
	expect(app:text("#endpoint")).to_be("http://127.0.0.1:8933/v1")
	expect(app:text("#copy-endpoint")).to_be("copy")
	expect(app:text("#api-key")).to_be("sk-9…7e4d")
	expect(app:text("#copy-api-key")).to_be("copy")
	expect(app:text("#opencode")).to_be("OpenCode…")
	expect(app:text("#gen-tps")).to_be("45.1")
	expect(app:text("#prompt-tps")).to_be("504")
	expect(app:text("#vram-text")).to_be("22.8/31.8 GB")
	expect(app:text("#gpu-util")).to_be("gpu 87%")
	expect(app:text("#kill-left")).to_be("27:14")
	expect(app:text("#uptime")).to_contain("T+2:19:02")
	expect(app:text("#cost")).to_be("$1.60")
	expect(app:text("#version")).to_be("2026.09.25-10")
	expect(app:text("#stop")).to_be("[ STOP ]")
	expect(app:error()).to_be_nil()
end)

test("ready warning and kill-soon countdown", function()
	local warn_app = load_fixture(fixture_ready_warning)
	expect(warn_app:has("#warning")).to_be(true)
	expect(warn_app:text("#warning")).to_be("! status: connection timed out")
	expect(warn_app:error()).to_be_nil()

	local soon_app = load_fixture(fixture_ready_kill_soon)
	expect(soon_app:text("#kill-left")).to_be("4:00")
	expect(soon_app:error()).to_be_nil()
end)

test("failure shows the message, the log tail and DISMISS", function()
	local app = load_fixture(fixture_fail)
	expect(app:text("#fail-message")).to_contain("[FAIL]")
	expect(app:text("#fail-message")).to_contain("Startup failed on four GPU hosts")
	expect(app:has("#fail-tail")).to_be(true)
	expect(app:tree("#fail-tail")).to_contain("Model chunk failed SHA-256 verification")
	expect(app:text("#fail-stop")).to_be("[ RETRY STOP ]")
	expect(app:text("#dismiss")).to_be("[ DISMISS ]")
	expect(app:error()).to_be_nil()

	local pod_app = load_fixture(fixture_fail_pod)
	expect(pod_app:text("#fail-message")).to_contain("down: delete denied")
	expect(pod_app:text("#fail-stop")).to_be("[ RETRY STOP ]")
	expect(pod_app:text("#dismiss")).to_be("[ DISMISS ]")
	expect(pod_app:error()).to_be_nil()
end)

test("loading and stopping show their inline lines", function()
	local loading_app = load_fixture(fixture_loading)
	expect(loading_app:has("#phase-loading")).to_be(true)
	expect(loading_app:tree("#phase-loading")).to_contain("scanning providers")
	expect(loading_app:error()).to_be_nil()

	local stopping_app = load_fixture(fixture_stopping)
	expect(stopping_app:has("#phase-stopping")).to_be(true)
	expect(stopping_app:text("#stopping-detail")).to_be("deleting pod on vast")
	expect(stopping_app:error()).to_be_nil()
end)

test("a panel action without a host reports the error", function()
	local app = load_fixture(fixture_off)
	app:click("#start")
	expect(app:wait("#action-error")).to_be(true)
	expect(#app:text("#action-error") > 0).to_be(true)
	expect(app:error()).to_be_nil()
end)
