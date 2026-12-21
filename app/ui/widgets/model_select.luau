--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")

export type Props = {
	label: string?,
	models: () -> { any },
	value: () -> string,
}

return function(props: Props): Node
	local function selected_model(): any
		local models = props.models()
		if type(models) ~= "table" or #models == 0 then
			return nil
		end
		local want = props.value()
		for _, m in models do
			if m.id == want then
				return m
			end
		end
		return models[1]
	end

	local value_node = ui.show(function(): boolean
		return selected_model() ~= nil
	end, function(): Node
		return ui.text {
			function(): string
				local m = selected_model()
				if m == nil then
					return ""
				end
				return view_lib.model_option(m)
			end,
			literal = true,
			grow = 1,
			min_w = 0,
			py = 5,
			text_size = theme.size.base,
			color = theme.text,
			truncate = true,
		}
	end)

	local header_row = if props.label ~= nil and #props.label > 0
		then ui.row {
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
			value_node,
		}
		else ui.row {
			items = "center",
			gap = 0,
			value_node,
		}

	return ui.column {
		gap = 4,
		grow = 1,
		min_w = 0,
		header_row,
		ui.show(function(): boolean
			return selected_model() ~= nil
		end, function(): Node
			return ui.text {
				function(): string
					local m = selected_model()
					if m == nil then
						return ""
					end
					return view_lib.model_caption(m)
				end,
				literal = true,
				text_size = theme.size.xs,
				color = theme.dim,
			}
		end),
	}
end
