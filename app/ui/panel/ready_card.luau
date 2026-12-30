--!strict

local theme = require("../lib/theme")
local host = require("../lib/host")
local view_lib = require("../lib/view")
local link_button = require("../widgets/link_button")
local bracket_button = require("../widgets/bracket_button")

type View = view_lib.View
type ReadyView = view_lib.ReadyView

local COPPER: Gradient = {
	angle = theme.copper.angle,
	stops = { theme.copper.stops[1], theme.copper.stops[2], theme.copper.stops[3] },
}

local copied_kind: State<string?> = ui.state("ready_copied", nil :: string?)
local copied_gen = 0

export type Props = {
	view: State<View?>,
	now_s: State<number>,
	error: State<string>,
}

return function(props: Props): Node
	local ready_state = ui.computed(function(): ReadyView
		local v = props.view:get()
		local p = if v ~= nil then v.panel else nil
		local clock: view_lib.Clock = if v ~= nil and v.clock ~= nil then v.clock else {}
		return view_lib.ready(p, clock, props.now_s:get() * 1000)
	end)

	local function do_copy(kind: string, action_name: string)
		ui.task(function()
			local r = host.call(action_name)
			if r.ok then
				props.error:set("")
				copied_kind:set(kind)
				copied_gen += 1
				local gen = copied_gen
				ui.after(1200, function()
					if gen == copied_gen then
						copied_kind:set(nil)
					end
				end)
			else
				props.error:set(host.message(r))
			end
		end)
	end

	return ui.column {
		gap = 10,
		ui.row {
			items = "center",
			gap = 8,
			ui.text {
				"endpoint",
				literal = true,
				w = 64,
				shrink = 0,
				color = theme.dim,
				text_size = theme.size.md,
			},
			ui.text {
				id = "endpoint",
				function(): string
					return ready_state:get().endpoint
				end,
				literal = true,
				grow = 1,
				min_w = 0,
				truncate = true,
				selectable = true,
				color = theme.text,
				text_size = theme.size.md,
			},
			link_button {
				id = "copy-endpoint",
				label = function(): string
					return if copied_kind:get() == "url" then "copied" else "copy"
				end,
				tone = function(): string
					return if copied_kind:get() == "url" then "green" else "cyan"
				end,
				on_click = function()
					do_copy("url", "copy_endpoint")
				end,
			},
		},
		ui.row {
			items = "center",
			gap = 8,
			ui.text {
				"api key",
				literal = true,
				w = 64,
				shrink = 0,
				color = theme.dim,
				text_size = theme.size.md,
			},
			ui.text {
				id = "api-key",
				function(): string
					return ready_state:get().api_key
				end,
				literal = true,
				grow = 1,
				min_w = 0,
				truncate = true,
				selectable = true,
				color = theme.text,
				text_size = theme.size.md,
			},
			link_button {
				id = "copy-api-key",
				label = function(): string
					return if copied_kind:get() == "key" then "copied" else "copy"
				end,
				tone = function(): string
					return if copied_kind:get() == "key" then "green" else "cyan"
				end,
				on_click = function()
					do_copy("key", "copy_api_key")
				end,
			},
		},
		ui.row {
			items = "center",
			link_button {
				id = "opencode",
				label = "OpenCode…",
				tone = "cyan",
				on_click = function()
					ui.invoke("navigate", { mode = "settings", tab = "clients" })
				end,
			},
		},
		ui.row {
			gap = 8,
			ui.column {
				grow = 1,
				min_w = 0,
				p = 10,
				gap = 2,
				bg = theme.card,
				border = 1,
				border_color = theme.line,
				rounded = theme.radius.box,
				ui.text {
					"gen",
					literal = true,
					text_size = theme.size.xs,
					color = theme.dim,
				},
				ui.row {
					items = "baseline",
					gap = 4,
					ui.text {
						id = "gen-tps",
						function(): string
							return ready_state:get().gen
						end,
						literal = true,
						text_size = theme.size.xl,
						weight = 700,
						color = theme.green,
						text_shadow = { x = 0, y = 0, blur = 6, color = "#39ff8859" },
					},
					ui.text {
						"tok/s",
						literal = true,
						text_size = theme.size.xs,
						color = theme.dim,
					},
				},
			},
			ui.column {
				grow = 1,
				min_w = 0,
				p = 10,
				gap = 2,
				bg = theme.card,
				border = 1,
				border_color = theme.line,
				rounded = theme.radius.box,
				ui.text {
					"prompt",
					literal = true,
					text_size = theme.size.xs,
					color = theme.dim,
				},
				ui.row {
					items = "baseline",
					gap = 4,
					ui.text {
						id = "prompt-tps",
						function(): string
							return ready_state:get().prompt
						end,
						literal = true,
						text_size = theme.size.xl,
						weight = 700,
						color = theme.green,
						text_shadow = { x = 0, y = 0, blur = 6, color = "#39ff8859" },
					},
					ui.text {
						"tok/s",
						literal = true,
						text_size = theme.size.xs,
						color = theme.dim,
					},
				},
			},
		},
		ui.show(function(): boolean
			return ready_state:get().mem ~= nil
		end, function(): Node
			return ui.row {
				id = "vram-row",
				items = "center",
				gap = 6,
				ui.text {
					function(): string
						local m = ready_state:get().mem
						return if m ~= nil then m.label else ""
					end,
					literal = true,
					w = 52,
					shrink = 0,
					color = theme.dim,
					text_size = theme.size.sm,
				},
				ui.text {
					function(): string
						local m = ready_state:get().mem
						return if m ~= nil then m.bar else ""
					end,
					literal = true,
					text_gradient = COPPER,
					text_size = theme.size.sm,
					letter_spacing = -1,
				},
				ui.text {
					id = "vram-text",
					function(): string
						local m = ready_state:get().mem
						return if m ~= nil then m.text else ""
					end,
					literal = true,
					color = theme.text,
					text_size = theme.size.sm,
				},
				ui.div { grow = 1 },
				ui.text {
					id = "gpu-util",
					function(): string
						local m = ready_state:get().mem
						return if m ~= nil and m.gpu ~= nil then m.gpu.text else ""
					end,
					literal = true,
					text_size = theme.size.sm,
					color = function(): Color
						local m = ready_state:get().mem
						return if m ~= nil and m.gpu ~= nil and m.gpu.hot then theme.green else theme.dim
					end,
				},
			}
		end),
		ui.row {
			items = "center",
			gap = 0,
			ui.show(function(): boolean
				return ready_state:get().kill ~= nil
			end, function(): Node
				return ui.row {
					items = "center",
					gap = 0,
					ui.text {
						function(): string
							local k = ready_state:get().kill
							return if k ~= nil then k.label else ""
						end,
						literal = true,
						color = theme.dim,
						text_size = theme.size.sm,
					},
					ui.text {
						id = "kill-left",
						function(): string
							local k = ready_state:get().kill
							return if k ~= nil then k.text else ""
						end,
						literal = true,
						text_size = theme.size.sm,
						color = function(): Color
							local k = ready_state:get().kill
							return if k ~= nil and k.warn then theme.amber else theme.text
						end,
					},
				}
			end),
			ui.text {
				id = "uptime",
				function(): string
					return " · T+" .. ready_state:get().uptime
				end,
				literal = true,
				color = theme.dim,
				text_size = theme.size.sm,
			},
			ui.div { grow = 1 },
			ui.text {
				id = "cost",
				function(): string
					return ready_state:get().cost
				end,
				literal = true,
				color = theme.text,
				text_size = theme.size.sm,
			},
		},
		bracket_button {
			id = "stop",
			label = "STOP",
			tone = "red",
			wide = true,
			on_click = function()
				ui.invoke("stop")
			end,
		},
	}
end
