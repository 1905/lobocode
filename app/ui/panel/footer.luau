--!strict

local theme = require("../lib/theme")
local host = require("../lib/host")
local link_button = require("../widgets/link_button")

export type Props = {
	error: State<string>,
}

return function(props: Props): Node
	local function run_async(name: string)
		ui.task(function()
			local r = host.call(name)
			if r.ok then
				props.error:set("")
			else
				props.error:set(host.message(r))
			end
		end)
	end

	return ui.row {
		gap = 14,
		px = 14,
		py = 9,
		bg = theme.card,
		border_sides = { 1, 0, 0, 0 },
		border_color = theme.line,
		items = "center",
		link_button {
			id = "nav-settings",
			label = "settings ⌘,",
			on_click = function()
				ui.invoke("navigate", { mode = "settings" })
			end,
		},
		link_button {
			id = "nav-config",
			label = "config",
			on_click = function()
				run_async("reveal_config")
			end,
		},
		link_button {
			id = "nav-logs",
			label = "logs",
			on_click = function()
				run_async("open_logs")
			end,
		},
		ui.div { grow = 1 },
		link_button {
			id = "nav-quit",
			label = "quit ⌘q",
			on_click = function()
				run_async("quit")
			end,
		},
	}
end
