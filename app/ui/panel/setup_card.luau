--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")
local bracket_button = require("../widgets/bracket_button")

type View = view_lib.View

export type Props = {
	view: State<View?>,
}

return function(props: Props): Node
	return ui.column {
		gap = 8,
		ui.text {
			"no usable config yet",
			literal = true,
			weight = 700,
			color = theme.amber,
			text_size = theme.size.base,
		},
		ui.text {
			id = "config-path",
			function(): string
				local v = props.view:get()
				local path = if v ~= nil and v.panel ~= nil and v.panel.config ~= nil then v.panel.config.path else nil
				if type(path) == "string" and #path > 0 then
					return path
				end
				return "~/.config/lobo/config.env"
			end,
			literal = true,
			text_size = theme.size.sm,
			color = theme.dim,
			selectable = true,
			wrap = true,
		},
		ui.text {
			"needs a provider key (RunPod, Vast, or Lium).",
			literal = true,
			text_size = theme.size.sm,
			color = theme.dim,
			wrap = true,
		},
		bracket_button {
			id = "setup",
			label = "SETUP",
			tone = "amber",
			wide = true,
			on_click = function()
				ui.invoke("navigate", { mode = "settings", tab = "cloud" })
			end,
		},
	}
end
