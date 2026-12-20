--!strict

export type Fields = {
	secrets: { [string]: string },
	plain: { [string]: string },
	new_api_key: string?,
}

export type ProviderTargets = {
	options: { string },
	def: string,
}

local CLOUD_PROVIDERS: { [string]: boolean } = {
	runpod = true,
	vast = true,
	lium = true,
}

local PLAIN_KEYS: { string } = {
	"LOBO_CONNECTION",
	"LOBO_CLOUD_PORT",
	"LOBO_CTX",
	"LOBO_IDLE_MIN",
	"LOBO_MAX_HOURS",
	"LOBO_VAST_MAX_DPH",
	"LOBO_LIUM_MAX_DPH",
	"LOBO_PROVIDER",
	"LOBO_MODEL",
	"LOBO_IMAGE",
	"LOBO_CLOUD",
}

local SECRET_KEYS: { string } = {
	"RUNPOD_API_KEY",
	"VASTAI_API_KEY",
	"LIUM_API_KEY",
}

local function trim(s: string): string
	return string.match(s, "^%s*(.-)%s*$") or ""
end

local settings = {
	PLAIN_KEYS = PLAIN_KEYS,
	SECRET_KEYS = SECRET_KEYS,
}

function settings.load_fields(config: any?): Fields
	local secrets: { [string]: string } = {}
	for _, k in SECRET_KEYS do
		secrets[k] = ""
	end

	local values = if type(config) == "table" and type(config.values) == "table" then config.values else nil
	local plain: { [string]: string } = {}
	for _, k in PLAIN_KEYS do
		if k == "LOBO_CONNECTION" then
			-- SSH is the only connection. Saving rewrites a legacy `cloudflare` value.
			plain[k] = "ssh"
		else
			local raw = if values ~= nil then values[k] else nil
			plain[k] = if type(raw) == "string" and raw ~= "" then raw else ""
		end
	end

	return {
		secrets = secrets,
		plain = plain,
		new_api_key = nil,
	}
end

function settings.changes(fields: Fields, current: { [string]: string }): { [string]: string }
	local set: { [string]: string } = {}
	for k, v in fields.plain do
		local trimmed = trim(v)
		local cur = if type(current) == "table" and type(current[k]) == "string" then current[k] else ""
		if trimmed ~= cur then
			set[k] = trimmed
		end
	end
	for k, v in fields.secrets do
		local trimmed = trim(v)
		if trimmed == "-" then
			set[k] = ""
		elseif trimmed ~= "" then
			set[k] = trimmed
		end
	end
	if fields.new_api_key ~= nil and fields.new_api_key ~= "" then
		set.LOBO_API_KEY = fields.new_api_key
	end
	return set
end

function settings.secret_hint(config: any?, key: string): string
	local val = if type(config) == "table" and type(config.values) == "table" then config.values[key] else nil
	if type(val) == "string" and val ~= "" then
		return val .. "  (empty = keep, - = remove)"
	end
	return "not set"
end

function settings.cloud_providers(providers: { string }?): { string }
	local out: { string } = {}
	if type(providers) ~= "table" then
		return out
	end
	for _, provider in providers do
		if CLOUD_PROVIDERS[provider] then
			table.insert(out, provider)
		end
	end
	return out
end

function settings.provider_targets(readiness: any): ProviderTargets?
	local raw = if type(readiness) == "table" then readiness.providers else nil
	local options = settings.cloud_providers(raw)
	if #options > 1 then
		local def = if table.find(options, "runpod") ~= nil then "runpod" else options[1]
		return {
			options = options,
			def = def,
		}
	end
	return nil
end

function settings.picker_value(fields: Fields, key: string, default: string): string
	local val = if type(fields) == "table" and type(fields.plain) == "table" then fields.plain[key] else nil
	if key == "LOBO_PROVIDER" then
		if type(val) ~= "string" or #settings.cloud_providers({ val }) == 0 then
			return default
		end
		return val
	end
	return if type(val) == "string" and val ~= "" then val else default
end

function settings.saved_message(n: number): string
	return "saved " .. tostring(n) .. " key" .. (if n == 1 then "" else "s")
end

function settings.mask_new(key: string): string
	local masked = if #key < 12 then "••••" else string.sub(key, 1, 4) .. "…" .. string.sub(key, -4)
	return masked .. "  (new, unsaved)"
end

return settings
