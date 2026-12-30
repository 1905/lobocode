--!strict

export type Props = {}

return function(_props: Props?): Node
	return ui.canvas {
		aria_hidden = true,
		absolute = true,
		top = 0,
		right = 0,
		bottom = 0,
		left = 0,
		pointer_events = "none",
		draw = function(c: Canvas, w: number, h: number)
			local y = 0
			while y < h do
				c:rect(0, y, w, 1, "#ffffff08")
				y += 3
			end
		end,
	}
end
