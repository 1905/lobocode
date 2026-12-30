--!strict

local theme = require("../lib/theme")

export type Props = {
	id: string,
	label: string,
	options: () -> { string },
	value: () -> string,
	on_pick: (string) -> (),
}

return function(props: Props): Node
	local options_list = ui.computed(function(): { string }
		return props.options()
	end)

	return ui.row {
		id = props.id,
		items = "center",
		gap = 0,
		ui.text {
			"> " .. props.label,
			literal = true,
			w = 84,
			shrink = 0,
			color = theme.dim,
			text_size = theme.size.base,
		},
		ui.each(options_list, function(option: string): Node
			local option_id = if props.id == "provider" then "provider-" .. option else props.id .. "-" .. option
			return ui.button {
				id = option_id,
				bg = "transparent",
				border = 0,
				px = 0,
				py = 0,
				rounded = 0,
				cursor = "pointer",
				pressed = function(): boolean
					return props.value() == option
				end,
				color = function(): Color
					return if props.value() == option then theme.green else theme.dim
				end,
				hover = {
					bg = "transparent",
					color = theme.text,
				},
				on_click = function()
					props.on_pick(option)
				end,
				ui.text {
					function(): string
						if props.value() == option then
							return "[" .. option .. "]"
						end
						return " " .. option .. " "
					end,
					literal = true,
					text_size = theme.size.base,
				},
			}
		end, {
			direction = "row",
			flex_wrap = true,
			gap = 8,
			grow = 1,
			min_w = 0,
			key = function(option: string): string
				return option
			end,
		}),
	}
end
