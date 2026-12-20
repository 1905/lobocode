--!strict

local theme = require("../lib/theme")
local host = require("../lib/host")
local view_lib = require("../lib/view")
local bracket_button = require("../widgets/bracket_button")
local bracket_picker = require("../widgets/bracket_picker")
local model_select = require("../widgets/model_select")

type View = view_lib.View

export type Props = {
	view: State<View?>,
	start_label: string?,
	error: State<string>,
}

local CLOUD_PROVIDERS: { [string]: boolean } = {
	runpod = true,
	vast = true,
	lium = true,
}

local function cloud_providers(list: { string }?): { string }
	local out: { string } = {}
	if type(list) ~= "table" then
		return out
	end
	for _, name in list do
		if CLOUD_PROVIDERS[name] then
			table.insert(out, name)
		end
	end
	return out
end

return function(props: Props): Node
	local function panel(): any
		local v = props.view:get()
		return if v ~= nil then v.panel else nil
	end

	local function providers(): { string }
		local p = panel()
		local raw = if p ~= nil and p.readiness ~= nil then p.readiness.providers else nil
		return cloud_providers(raw)
	end

	return ui.show(function(): boolean
		local p = panel()
		return p ~= nil and p.readiness ~= nil and p.readiness.cloud_ready == true
	end, function(): Node
		return ui.column {
			gap = 10,
			ui.show(function(): boolean
				return #providers() > 1
			end, function(): Node
				return bracket_picker {
					id = "provider",
					label = "provider",
					options = providers,
					value = function(): string
						local p = panel()
						return if p ~= nil and type(p.provider) == "string" then p.provider else ""
					end,
					on_pick = function(choice: string)
						ui.task(function()
							local r = host.call("set_provider", choice)
							if r.ok then
								props.error:set("")
							else
								props.error:set(host.message(r))
							end
						end)
					end,
				}
			end, function(): Node
				return ui.row {
					id = "provider-text",
					items = "center",
					gap = 0,
					ui.text {
						"> provider",
						literal = true,
						w = 84,
						shrink = 0,
						color = theme.dim,
						text_size = theme.size.base,
					},
					ui.text {
						function(): string
							local p = panel()
							return if p ~= nil and type(p.provider) == "string" then p.provider else ""
						end,
						literal = true,
						color = theme.text,
						text_size = theme.size.base,
					},
				}
			end),
			model_select {
				label = "model",
				models = function(): { any }
					local p = panel()
					return if p ~= nil and type(p.catalog) == "table" then p.catalog else {}
				end,
				value = function(): string
					local p = panel()
					return if p ~= nil and type(p.model) == "string" then p.model else ""
				end,
			},
			ui.row {
				items = "center",
				gap = 0,
				ui.text {
					"> limits",
					literal = true,
					w = 84,
					shrink = 0,
					color = theme.dim,
					text_size = theme.size.md,
				},
				ui.text {
					id = "limits",
					function(): string
						local p = panel()
						local vals = if p ~= nil and p.config ~= nil and type(p.config.values) == "table"
							then p.config.values
							else {}
						return view_lib.limits(vals)
					end,
					literal = true,
					color = theme.dim,
					text_size = theme.size.md,
				},
			},
			bracket_button {
				id = "start",
				label = props.start_label or "START",
				wide = true,
				disabled = function(): boolean
					return not view_lib.can_start(panel())
				end,
				on_click = function()
					ui.task(function()
						local r = host.call("start")
						if r.ok then
							props.error:set("")
						else
							props.error:set(host.message(r))
						end
					end)
				end,
			},
		}
	end, function(): Node
		return ui.column {
			gap = 10,
			ui.row {
				items = "center",
				gap = 0,
				ui.text {
					"> cloud",
					literal = true,
					w = 84,
					shrink = 0,
					color = theme.dim,
					text_size = theme.size.base,
				},
				ui.text {
					"no keys",
					literal = true,
					color = theme.amber,
					text_size = theme.size.base,
				},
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
	end)
end
