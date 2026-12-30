--!strict

local theme = require("../lib/theme")

local NOISE = "!<>-_\\/[]{}=+*^?#%&01"

local TONES: { [string]: string } = {
	green = theme.green,
	cyan = theme.cyan,
	magenta = theme.magenta,
	amber = theme.amber,
	red = theme.red,
	dim = theme.dim,
	faint = theme.faint,
	text = theme.text,
}

local shown_by_id: State<{ [string]: string }> = ui.state("glitch_shown", {} :: { [string]: string })

local function resolve_tone(name: string): string
	if string.sub(name, 1, 1) == "#" then
		return name
	end
	return TONES[name] or theme.dim
end

export type Props = {
	id: string,
	text: () -> string,
	tone: () -> string,
}

return function(props: Props): Node
	local last_non_empty = ""
	local stop_timer: (() -> ())? = nil

	local function cancel()
		if stop_timer ~= nil then
			stop_timer()
			stop_timer = nil
		end
	end

	ui.on_cleanup(cancel)

	ui.effect(function()
		local value = props.text()
		local reduced = ui.prefers.reduced_motion:get()
		cancel()

		local prev = last_non_empty
		if #value > 0 then
			last_non_empty = value
		end

		if prev == "" or value == "" or value == prev or reduced then
			shown_by_id:set_key(props.id, value)
			return
		end

		local frame = 0
		local len = #value
		stop_timer = ui.every(30, function()
			frame += 1
			if frame >= 9 then
				shown_by_id:set_key(props.id, value)
				cancel()
				return false
			end
			local chars: { string } = {}
			for i = 1, len do
				local c = string.sub(value, i, i)
				if c == " " or (i - 1) < (len * frame) / 9 then
					table.insert(chars, c)
				else
					local idx = math.random(1, #NOISE)
					table.insert(chars, string.sub(NOISE, idx, idx))
				end
			end
			shown_by_id:set_key(props.id, table.concat(chars))
			return nil
		end)
	end)

	return ui.text {
		id = props.id,
		literal = true,
		weight = 700,
		text_size = theme.size.md,
		color = function(): Color
			return resolve_tone(props.tone())
		end,
		function(): string
			local current = props.text()
			local map = shown_by_id:get()
			local s = map[props.id]
			if s ~= nil and #s > 0 then
				return s
			end
			return current
		end,
	}
end
