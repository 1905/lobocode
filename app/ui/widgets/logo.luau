--!strict

local theme = require("../lib/theme")

local ART = "█     ▄▀▀▀▄ █▀▀▀▄ ▄▀▀▀▄ ▄▀▀▀▀ ▄▀▀▀▄ █▀▀▀▄ █▀▀▀▀\n"
	.. "█     █   █ █▀▀▀▄ █   █ █     █   █ █   █ █▀▀▀\n"
	.. "▀▀▀▀   ▀▀▀  ▀▀▀▀   ▀▀▀   ▀▀▀▀  ▀▀▀  ▀▀▀▀  ▀▀▀▀▀"

local COPPER: Gradient = {
	angle = theme.copper.angle,
	stops = { theme.copper.stops[1], theme.copper.stops[2], theme.copper.stops[3] },
}

export type Props = {}

return function(_props: Props?): Node
	return ui.text {
		ART,
		literal = true,
		font = theme.font,
		weight = 700,
		text_size = theme.size.xs,
		line_height = 10,
		text_gradient = COPPER,
	}
end
