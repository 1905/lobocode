--!strict

local theme = require("../lib/theme")

local COPPER: Gradient = {
	angle = theme.copper.angle,
	stops = { theme.copper.stops[1], theme.copper.stops[2], theme.copper.stops[3] },
}

export type Props = {
	active: () -> boolean,
}

return function(props: Props): Node
	return ui.div {
		aria_hidden = true,
		relative = true,
		w_full = true,
		h = 2,
		overflow = "hidden",
		gradient = COPPER,
		ui.div {
			absolute = true,
			top = 0,
			right = 0,
			bottom = 0,
			left = 0,
			bg = theme.card,
			opacity = 0.65,
			pointer_events = "none",
		},
		ui.show(function(): boolean
			return props.active() and not ui.prefers.reduced_motion:get()
		end, function(): Node
			return ui.div {
				absolute = true,
				top = 0,
				h = 2,
				w = "25%",
				left = ui.loop {
					duration = 1600,
					ease = "linear",
					yoyo = false,
					from = "-25%",
					to = "100%",
				},
				gradient = {
					angle = 90,
					stops = { "#ffffff00", "#ffffffe6", "#ffffff00" },
				},
				pointer_events = "none",
			}
		end),
	}
end
