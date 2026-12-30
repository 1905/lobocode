--!strict

local theme = require("../lib/theme")

export type TextValue = string | Readable<string> | (() -> string)
export type BoolValue = boolean | Readable<boolean> | (() -> boolean)

export type Props = {
	id: string,
	label: TextValue,
	tone: TextValue?,
	disabled: BoolValue?,
	wide: boolean?,
	on_click: (() -> ())?,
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
	return TONES[name] or theme.green
end

return function(props: Props): Node
	local function is_disabled(): boolean
		return read_bool(props.disabled)
	end

	local function get_tone(): string
		return resolve_tone(read_text(props.tone, "green"))
	end

	local initial_tone = get_tone()

	return ui.button {
		id = props.id,
		px = 10,
		py = 7,
		border = 1,
		border_color = function(): Color
			if is_disabled() then
				return theme.faint
			end
			return theme.alpha(get_tone(), 0.70)
		end,
		rounded = theme.radius.button,
		bg = function(): Color
			return theme.alpha(get_tone(), 0.06)
		end,
		color = function(): Color
			if is_disabled() then
				return theme.faint
			end
			return get_tone()
		end,
		weight = 700,
		text_size = theme.size.base,
		justify = "center",
		items = "center",
		w_full = props.wide == true,
		disabled = is_disabled,
		dim = false,
		cursor = function(): Cursor
			return if is_disabled() then "default" else "pointer"
		end,
		hover = {
			bg = initial_tone,
			color = theme.bg,
			shadow = {
				x = 0,
				y = 0,
				blur = 8,
				color = theme.alpha(initial_tone, 0.45),
			},
		},
		active = {
			bg = theme.alpha(initial_tone, 0.25),
		},
		on_click = if props.on_click ~= nil
			then function()
				if not is_disabled() and props.on_click ~= nil then
					props.on_click()
				end
			end
			else nil,
		ui.text {
			function(): string
				return "[ " .. read_text(props.label, "") .. " ]"
			end,
			literal = true,
			weight = 700,
			text_size = theme.size.base,
		},
	}
end
