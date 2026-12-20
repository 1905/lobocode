--!strict

export type Envelope = {
	ok: boolean,
	value: any?,
	error: { kind: string, message: string }?,
}

local FALLBACK_MESSAGE = "Something went wrong."

local host = {}

function host.call(name: string, arg: any?): Envelope
	local val, err = ui.try(function()
		return ui.call(name, arg):await()
	end)
	if err ~= nil then
		local msg = if type(err.message) == "string" and #err.message > 0 then err.message else FALLBACK_MESSAGE
		return {
			ok = false,
			error = {
				kind = "app",
				message = msg,
			},
		}
	end
	if type(val) == "table" and type((val :: any).ok) == "boolean" then
		return val :: Envelope
	end
	return {
		ok = false,
		error = {
			kind = "app",
			message = FALLBACK_MESSAGE,
		},
	}
end

function host.message(r: Envelope): string
	if r ~= nil and r.error ~= nil and type(r.error.message) == "string" and #r.error.message > 0 then
		return r.error.message
	end
	return FALLBACK_MESSAGE
end

return host
