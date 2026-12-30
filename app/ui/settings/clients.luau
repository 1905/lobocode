--!strict

local theme = require("../lib/theme")
local host = require("../lib/host")
local clients_lib = require("../lib/clients")
local view_lib = require("../lib/view")
local link_button = require("../widgets/link_button")
local bracket_button = require("../widgets/bracket_button")

type View = view_lib.View
type ClientsState = clients_lib.ClientsState
type ClientsView = clients_lib.ClientsView

export type Props = {
	view: State<View?>,
}

local COPPER: Gradient = {
	angle = theme.copper.angle,
	stops = { theme.copper.stops[1], theme.copper.stops[2], theme.copper.stops[3] },
}

local clients_state: State<ClientsState> = ui.state("clients", clients_lib.new(nil))

local function refresh_with(chosen_path: string?, gen: number)
	local r = host.call("opencode_info", chosen_path)
	clients_state:set(clients_lib.finish_refresh(clients_state:peek(), gen, r))
end

local function refresh_body()
	local next_s, gen = clients_lib.begin_refresh(clients_state:peek())
	clients_state:set(next_s)
	refresh_with(next_s.chosen_path, gen)
end

local function run_refresh()
	local next_s, gen = clients_lib.begin_refresh(clients_state:peek())
	clients_state:set(next_s)
	ui.task(function()
		refresh_with(next_s.chosen_path, gen)
	end)
end

local function enter_tab()
	if clients_lib.can_enter(clients_state:peek()) then
		run_refresh()
	end
end

local function run_choose()
	local started = clients_lib.begin_choose(clients_state:peek())
	if started == nil then
		return
	end
	clients_state:set(started)
	ui.task(function()
		local files, err = ui.try(function(): { File }
			return ui.open_files({
				title = "Choose OpenCode configuration",
				filters = { { "OpenCode configuration", { "json", "jsonc" } } },
			}):await()
		end)
		if err ~= nil then
			clients_state:set(clients_lib.fail_choose(clients_state:peek(), err))
			return
		end
		if files == nil or #files == 0 then
			clients_state:set(clients_lib.end_choose(clients_state:peek()))
			return
		end
		local picked_path = files[1].path
		local check = host.call("check_opencode_config", picked_path)
		if check.ok then
			local validated = if type(check.value) == "string" then check.value else picked_path
			clients_state:set(clients_lib.finish_choose(clients_state:peek(), validated))
			refresh_body()
			clients_state:set(clients_lib.end_choose(clients_state:peek()))
		else
			clients_state:set(clients_lib.fail_choose(clients_state:peek(), check.error))
		end
	end)
end

local function run_configure()
	local next_s, path, make_default, gen = clients_lib.begin_submit(clients_state:peek())
	if next_s == nil or path == nil or make_default == nil or gen == nil then
		return
	end
	clients_state:set(next_s)
	ui.task(function()
		local r = host.call("configure_opencode", {
			path = path,
			make_default = make_default,
		})
		clients_state:set(clients_lib.finish_submit(clients_state:peek(), gen, r))
	end)
end

local function invalidate(on_clients_tab: boolean)
	clients_state:set(clients_lib.invalidate(clients_state:peek()))
	if on_clients_tab then
		run_refresh()
	end
end

local function is_active(): boolean
	local s = clients_state:get()
	return s.busy or s.refreshing
end

local function render(_props: Props): Node
	local derived = ui.computed(function(): ClientsView
		return clients_lib.view(clients_state:get())
	end)

	local warnings_list = ui.computed(function(): { string }
		return derived:get().warnings
	end)

	return ui.column {
		w_full = true,
		gap = 12,
		min_w = 0,
		ui.row {
			w_full = true,
			items = "center",
			justify = "between",
			gap = 8,
			ui.text {
				"// OpenCode",
				literal = true,
				text_gradient = COPPER,
				weight = 700,
				text_size = theme.size.md,
			},
			link_button {
				id = "clients-refresh",
				label = "refresh",
				tone = "cyan",
				disabled = function(): boolean
					local s = clients_state:get()
					return s.busy or s.refreshing
				end,
				on_click = enter_tab,
			},
		},
		ui.column {
			w_full = true,
			min_w = 0,
			p = 10,
			gap = 8,
			items = "start",
			bg = theme.card,
			border = 1,
			border_color = theme.line,
			rounded = theme.radius.box,
			ui.text {
				"config file",
				literal = true,
				text_size = theme.size.sm,
				color = theme.dim,
			},
			ui.text {
				id = "clients-path",
				function(): string
					local p = derived:get().path
					return if #p > 0 then p else "Finding OpenCode config…"
				end,
				literal = true,
				w_full = true,
				min_w = 0,
				text_size = theme.size.sm,
				color = theme.text,
				selectable = true,
				wrap = true,
			},
			link_button {
				id = "clients-choose",
				label = "choose existing config…",
				tone = "cyan",
				disabled = function(): boolean
					return clients_state:get().busy
				end,
				on_click = run_choose,
			},
		},
		ui.column {
			w_full = true,
			gap = 6,
			min_w = 0,
			ui.row {
				w_full = true,
				gap = 8,
				min_w = 0,
				items = "start",
				ui.text {
					"endpoint",
					literal = true,
					w = 64,
					shrink = 0,
					text_size = theme.size.sm,
					color = theme.dim,
				},
				ui.text {
					id = "clients-endpoint",
					function(): string
						return derived:get().endpoint
					end,
					literal = true,
					grow = 1,
					min_w = 0,
					text_size = theme.size.sm,
					color = theme.text,
					selectable = true,
					wrap = true,
				},
			},
			ui.row {
				w_full = true,
				gap = 8,
				min_w = 0,
				items = "start",
				ui.text {
					"model",
					literal = true,
					w = 64,
					shrink = 0,
					text_size = theme.size.sm,
					color = theme.dim,
				},
				ui.text {
					id = "clients-model",
					function(): string
						return derived:get().model
					end,
					literal = true,
					grow = 1,
					min_w = 0,
					text_size = theme.size.sm,
					color = theme.text,
					selectable = true,
					wrap = true,
				},
			},
			ui.show(function(): boolean
				return derived:get().context ~= nil
			end, function(): Node
				return ui.row {
					w_full = true,
					gap = 8,
					min_w = 0,
					items = "start",
					ui.text {
						"context",
						literal = true,
						w = 64,
						shrink = 0,
						text_size = theme.size.sm,
						color = theme.dim,
					},
					ui.text {
						id = "clients-context",
						function(): string
							return derived:get().context or ""
						end,
						literal = true,
						grow = 1,
						min_w = 0,
						text_size = theme.size.sm,
						color = theme.text,
						wrap = true,
					},
				}
			end),
		},
		ui.button {
			id = "clients-default",
			role = "checkbox",
			checked = function(): boolean
				return clients_state:get().make_default
			end,
			disabled = function(): boolean
				return clients_state:get().busy
			end,
			bg = "transparent",
			border = 0,
			p = 0,
			rounded = 0,
			dim = false,
			cursor = function(): Cursor
				return if clients_state:get().busy then "default" else "pointer"
			end,
			hover = { bg = "transparent" },
			on_click = function()
				local s = clients_state:peek()
				if not s.busy then
					clients_state:set(clients_lib.set_make_default(s, not s.make_default))
				end
			end,
			ui.row {
				items = "center",
				gap = 8,
				ui.text {
					function(): string
						return if clients_state:get().make_default then "[x]" else "[ ]"
					end,
					literal = true,
					text_size = theme.size.sm,
					weight = 700,
					color = function(): Color
						local s = clients_state:get()
						if s.busy then
							return theme.faint
						end
						return if s.make_default then theme.green else theme.dim
					end,
				},
				ui.text {
					"Use Lobocode by default",
					literal = true,
					text_size = theme.size.sm,
					color = function(): Color
						return if clients_state:get().busy then theme.faint else theme.text
					end,
				},
			},
		},
		bracket_button {
			id = "clients-configure",
			label = function(): string
				return if clients_state:get().busy then "WORKING…" else "Configure/Repair"
			end,
			disabled = function(): boolean
				return derived:get().disabled
			end,
			on_click = run_configure,
		},
		ui.column {
			w_full = true,
			gap = 6,
			min_w = 0,
			live = "polite",
			ui.show(function(): boolean
				return clients_state:get().refreshing
			end, function(): Node
				return ui.text {
					"Checking OpenCode setup…",
					literal = true,
					text_size = theme.size.sm,
					color = theme.dim,
					wrap = true,
				}
			end),
			ui.show(function(): boolean
				return #derived:get().reason > 0
			end, function(): Node
				return ui.text {
					id = "clients-reason",
					function(): string
						return derived:get().reason
					end,
					literal = true,
					text_size = theme.size.sm,
					color = theme.dim,
					wrap = true,
				}
			end),
			ui.show(function(): boolean
				return #warnings_list:get() > 0
			end, function(): Node
				return ui.each(warnings_list, function(warning: string): Node
					return ui.text {
						warning,
						literal = true,
						text_size = theme.size.sm,
						color = theme.amber,
						wrap = true,
					}
				end, {
					id = "clients-warnings",
					direction = "column",
					gap = 4,
					w_full = true,
					min_w = 0,
				})
			end),
			ui.show(function(): boolean
				return #clients_state:get().error > 0
			end, function(): Node
				return ui.text {
					id = "clients-error",
					function(): string
						return clients_state:get().error
					end,
					literal = true,
					text_size = theme.size.sm,
					color = theme.red,
					wrap = true,
				}
			end),
			ui.show(function(): boolean
				return clients_state:get().result ~= nil
			end, function(): Node
				return ui.column {
					w_full = true,
					gap = 4,
					min_w = 0,
					ui.text {
						id = "clients-result",
						function(): string
							return derived:get().result
						end,
						literal = true,
						text_size = theme.size.sm,
						color = theme.green,
						wrap = true,
					},
					ui.text {
						function(): string
							local r = clients_state:get().result
							return if type(r) == "table" and type(r.path) == "string" then r.path else ""
						end,
						literal = true,
						text_size = theme.size.sm,
						color = theme.dim,
						wrap = true,
					},
				}
			end),
		},
	}
end

return {
	render = render,
	enter_tab = enter_tab,
	run_refresh = run_refresh,
	invalidate = invalidate,
	is_active = is_active,
}
