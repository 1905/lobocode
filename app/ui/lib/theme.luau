--!strict

export type CopperGradient = {
	angle: number,
	stops: { string },
}

export type Theme = {
	bg: string,
	card: string,
	line: string,
	text: string,
	dim: string,
	faint: string,
	green: string,
	cyan: string,
	magenta: string,
	amber: string,
	red: string,
	copper: CopperGradient,
	font: string,
	size: {
		xs: number,
		sm: number,
		md: number,
		base: number,
		xl: number,
	},
	line_height: number,
	radius: {
		box: number,
		button: number,
		surface: number,
	},
	alpha: (hex: string, a: number) -> string,
}

local function alpha(hex: string, a: number): string
	local v = if a == a and a ~= math.huge and a ~= -math.huge then a else 0
	local clamped = math.min(1, math.max(0, v))
	local byte = math.round(clamped * 255)
	return string.format("%s%02x", string.sub(hex, 1, 7), byte)
end

local theme: Theme = {
	bg = "#0b0d10",
	card = "#12161b",
	line = "#1f252d",
	text = "#d6dee8",
	dim = "#6b7685",
	faint = "#3a424d",
	green = "#39ff88",
	cyan = "#00e5ff",
	magenta = "#ff2bd6",
	amber = "#ffb020",
	red = "#ff4d5e",
	copper = {
		angle = 90,
		stops = { "#00e5ff", "#8a7bff", "#ff2bd6" },
	},
	font = "mono",
	size = {
		xs = 9,
		sm = 10,
		md = 11,
		base = 12,
		xl = 22,
	},
	line_height = 1.25,
	radius = {
		box = 6,
		button = 4,
		surface = 12,
	},
	alpha = alpha,
}

return theme
