--!strict

local theme = require("../lib/theme")

export type TextValue = string | Readable<string> | (() -> string)
export type BoolValue = boolean | Readable<boolean> | (() -> boolean)

export type Props = {
	id: string,
	label: TextValue,
	tone: TextValue?,
	disabled: BoolValue?,
	on_click: () -> (),
}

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

local function read_text(v: TextValue?, fallback: string): string
	if v == nil then
		return fallback
	end
	if type(v) == "string" then
		return v
	end
	if type(v) == "function" then
		return v()
	end
	return (v :: any):get()
end

local function read_bool(v: BoolValue?): boolean
	if v == nil then
		return false
	end
	if type(v) == "boolean" then
		return v
	end
	if type(v) == "function" then
		return v()
	end
	return (v :: any):get()
end

local function resolve_tone(name: string): string
	if string.sub(name, 1, 1) == "#" then
		return name
	end
	return TONES[name] or theme.dim
end

return function(props: Props): Node
	local function is_disabled(): boolean
		return read_bool(props.disabled)
	end

	local function get_tone(): string
		return resolve_tone(read_text(props.tone, "dim"))
	end

	return ui.button {
		id = props.id,
		bg = "transparent",
		border = 0,
		px = 0,
		py = 0,
		rounded = 0,
		text_size = theme.size.sm,
		color = function(): Color
			if is_disabled() then
				return theme.faint
			end
			return get_tone()
		end,
		hover = {
			bg = "transparent",
			color = theme.text,
		},
		disabled = is_disabled,
		dim = false,
		cursor = function(): Cursor
			return if is_disabled() then "default" else "pointer"
		end,
		on_click = function()
			if not is_disabled() then
				props.on_click()
			end
		end,
		ui.text {
			function(): string
				return read_text(props.label, "")
			end,
			literal = true,
			text_size = theme.size.sm,
		},
	}
end
