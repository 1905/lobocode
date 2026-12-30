--!strict

local settings = require("../lib/settings")

test("SSH is the only connection; a saved public tunnel migrates on save", function()
	local fresh = settings.load_fields()
	expect(fresh.plain.LOBO_CONNECTION).to_be("ssh")
	expect(fresh.plain.LOBO_DOMAIN).to_be_nil()
	expect(fresh.secrets.CF_TUNNEL_TOKEN).to_be_nil()

	local legacy = {
		values = { LOBO_CONNECTION = "cloudflare" },
		set = { LOBO_DOMAIN = true, CF_TUNNEL_TOKEN = true },
	}
	local fields = settings.load_fields(legacy)
	expect(fields.plain.LOBO_CONNECTION).to_be("ssh")
	expect(settings.changes(fields, legacy.values).LOBO_CONNECTION).to_be("ssh")
end)

test("only changed values, keep or remove secrets", function()
	local f = settings.load_fields()
	f.plain = { LOBO_DOMAIN = "lobo.x.cc", LOBO_MIN_MBPS = "150", LOBO_CTX = "" }
	f.secrets = {
		RUNPOD_API_KEY = "",
		VASTAI_API_KEY = "-",
		CF_TUNNEL_TOKEN = " new-token ",
	}
	expect(settings.changes(f, {
		LOBO_DOMAIN = "lobo.x.cc",
		LOBO_MIN_MBPS = "100",
		LOBO_CTX = "",
		VASTAI_API_KEY = "3f9c…c0de",
	})).to_equal({
		LOBO_MIN_MBPS = "150",
		VASTAI_API_KEY = "",
		CF_TUNNEL_TOKEN = "new-token",
	})
end)

test("cloud saves preserve local CLI config and unchanged effective defaults", function()
	local config = {
		values = {
			LOBO_PROVIDER = "runpod",
			LOBO_MODEL = "q6",
			LOBO_CONNECTION = "ssh",
			LOBO_WEIGHTS_DIR = "/example/weights",
			LOBO_LOCAL_PORT = "8931",
		},
		set = {},
	}
	local fields = settings.load_fields(config)
	expect(fields.plain.LOBO_WEIGHTS_DIR).to_be_nil()
	expect(fields.plain.LOBO_LOCAL_PORT).to_be_nil()
	expect(settings.changes(fields, config.values)).to_equal({})

	fields.secrets.RUNPOD_API_KEY = " new-key "
	expect(settings.changes(fields, config.values)).to_equal({ RUNPOD_API_KEY = "new-key" })
end)

test("pod image starts from the effective image and clears to the default", function()
	local image = "ghcr.io/1905/lobocode:latest-qwen4-q4"
	local config = {
		values = { LOBO_CONNECTION = "ssh", LOBO_IMAGE = image },
		set = { LOBO_IMAGE = false },
	}
	local fields = settings.load_fields(config)
	expect(fields.plain.LOBO_IMAGE).to_be(image)
	expect(settings.changes(fields, config.values)).to_equal({})

	fields.plain.LOBO_IMAGE = " ghcr.io/sandquattro/lobocode:test-q5 "
	expect(settings.changes(fields, config.values)).to_equal({
		LOBO_IMAGE = "ghcr.io/sandquattro/lobocode:test-q5",
	})

	fields.plain.LOBO_IMAGE = ""
	expect(settings.changes(fields, config.values)).to_equal({ LOBO_IMAGE = "" })
end)

test("provider targets and saved text", function()
	local r = {
		local_supported = true,
		providers = { "local", "runpod", "unknown", "vast", "lium" },
	}
	expect(settings.provider_targets(r)).to_equal({
		options = { "runpod", "vast", "lium" },
		def = "runpod",
	})
	expect(settings.provider_targets({ local_supported = true, providers = {} })).to_be_nil()
	expect(settings.provider_targets({ local_supported = true, providers = { "local" } })).to_be_nil()
	expect(settings.provider_targets({ local_supported = false, providers = { "vast", "lium" } })).to_equal({
		options = { "vast", "lium" },
		def = "vast",
	})
	expect(settings.cloud_providers(r.providers)).to_equal({ "runpod", "vast", "lium" })

	local fields = settings.load_fields()
	fields.plain.LOBO_PROVIDER = "local"
	expect(settings.picker_value(fields, "LOBO_PROVIDER", "runpod")).to_be("runpod")
	expect(settings.picker_value(fields, "LOBO_MODEL", "q6")).to_be("q6")
	fields.plain.LOBO_MODEL = "q8"
	expect(settings.picker_value(fields, "LOBO_MODEL", "q6")).to_be("q8")

	expect(settings.secret_hint(nil, "RUNPOD_API_KEY")).to_be("not set")
	expect(settings.secret_hint({ values = { RUNPOD_API_KEY = "rpa_…9999" } }, "RUNPOD_API_KEY")).to_be(
		"rpa_…9999  (empty = keep, - = remove)"
	)
	expect(settings.saved_message(1)).to_be("saved 1 key")
	expect(settings.saved_message(3)).to_be("saved 3 keys")
	expect(settings.mask_new("sk-0123456789abcdef")).to_be("sk-0…cdef  (new, unsaved)")
	expect(settings.mask_new("short")).to_be("••••  (new, unsaved)")
end)
