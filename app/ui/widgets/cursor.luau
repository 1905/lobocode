--!strict

local theme = require("../lib/theme")

local blink_on: State<boolean> = ui.state("cursor_blink", true)

ui.every(500, function()
	if ui.prefers.reduced_motion:peek() then
		if not blink_on:peek() then
			blink_on:set(true)
		end
		return
	end
	blink_on:toggle()
end)

export type Props = {}

return function(_props: Props?): Node
	return ui.text {
		"█",
		literal = true,
		aria_hidden = true,
		color = theme.cyan,
		text_size = theme.size.sm,
		opacity = function(): number
			if ui.prefers.reduced_motion:get() then
				return 1
			end
			return if blink_on:get() then 1 else 0
		end,
	}
end
