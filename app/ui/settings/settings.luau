--!strict

local theme = require("../lib/theme")
local host = require("../lib/host")
local settings_lib = require("../lib/settings")
local view_lib = require("../lib/view")
local logo = require("../widgets/logo")
local raster_bar = require("../widgets/raster_bar")
local link_button = require("../widgets/link_button")
local bracket_button = require("../widgets/bracket_button")
local model_select = require("../widgets/model_select")
local clients_view = require("./clients")

type View = view_lib.View
type Fields = settings_lib.Fields

export type Props = {
	view: State<View?>,
}

local COPPER: Gradient = {
	angle = theme.copper.angle,
	stops = { theme.copper.stops[1], theme.copper.stops[2], theme.copper.stops[3] },
}

local TONES: { [string]: string } = {
	green = theme.green,
	cyan = theme.cyan,
	magenta = theme.magenta,
	amber = theme.amber,
	red = theme.red,
	dim = theme.dim,
	faint = theme.faint,
	text = theme.text,
}

local SECRET_ROWS: { { string } } = {
	{ "RUNPOD_API_KEY", "runpod key" },
	{ "VASTAI_API_KEY", "vast key" },
	{ "LIUM_API_KEY", "lium key" },
}

local NUMERIC_TOP: { { string } } = {
	{ "LOBO_CTX", "context", "65536" },
	{ "LOBO_IDLE_MIN", "idle min", "30" },
	{ "LOBO_MAX_HOURS", "max hours", "12" },
}

local NUMERIC_BOTTOM: { { string } } = {
	{ "LOBO_VAST_MAX_DPH", "vast max $/h", "1.20" },
	{ "LOBO_LIUM_MAX_DPH", "lium max $/h", "1.20" },
}

local TABS: { { string } } = {
	{ "cloud", "Cloud" },
	{ "defaults", "Defaults" },
	{ "clients", "Clients" },
}

local CLOUD_OPTIONS: { string } = { "secure", "community" }

local config: State<any> = ui.state("config", nil :: any)
local fields: State<Fields> = ui.state("fields", settings_lib.load_fields(nil))
local status: State<string> = ui.state("status", "")
local tone: State<string> = ui.state("tone", "dim")
local saving: State<boolean> = ui.state("saving", false)

local loading_config = false

local function clone_fields(f: Fields): Fields
	return {
		secrets = table.clone(f.secrets),
		plain = table.clone(f.plain),
		new_api_key = f.new_api_key,
	}
end

local function count_keys(t: { [string]: string }): number
	local n = 0
	for _ in t do
		n += 1
	end
	return n
end

local function set_plain(key: string, value: string)
	local next_fields = clone_fields(fields:peek())
	next_fields.plain[key] = value
	fields:set(next_fields)
end

local function set_secret(key: string, value: string)
	local next_fields = clone_fields(fields:peek())
	next_fields.secrets[key] = value
	fields:set(next_fields)
end

local function ensure_loaded()
	if config:peek() ~= nil or loading_config then
		return
	end
	loading_config = true
	ui.task(function()
		local r = host.call("config_show")
		loading_config = false
		if r.ok then
			if config:peek() == nil then
				config:set(r.value)
				fields:set(settings_lib.load_fields(r.value))
			end
		else
			status:set(host.message(r))
			tone:set("red")
		end
	end)
end

local function run_action(name: string)
	ui.task(function()
		local r = host.call(name)
		if not r.ok then
			status:set(host.message(r))
			tone:set("red")
		end
	end)
end

local function is_locked(): boolean
	return saving:get() or config:get() == nil
end

local function is_locked_peek(): boolean
	return saving:peek() or config:peek() == nil
end

local function run_gen_api_key()
	if saving:peek() or config:peek() == nil then
		return
	end
	ui.task(function()
		local r = host.call("gen_api_key")
		if r.ok and type(r.value) == "string" then
			local next_fields = clone_fields(fields:peek())
			next_fields.new_api_key = r.value
			fields:set(next_fields)
		else
			status:set(host.message(r))
			tone:set("red")
		end
	end)
end

local function save_now()
	if saving:peek() or config:peek() == nil then
		return
	end
	saving:set(true)
	status:set("")
	ui.task(function()
		local _, task_err = ui.try(function()
			local c = config:peek()
			local set_map: { [string]: any } = if type(c) == "table" and type(c.set) == "table" then c.set else {}
			local vals: { [string]: string } = if type(c) == "table" and type(c.values) == "table" then c.values else {}

			local cur_fields = fields:peek()
			if not set_map.LOBO_API_KEY and (cur_fields.new_api_key == nil or cur_fields.new_api_key == "") then
				local gen_res = host.call("gen_api_key")
				if not gen_res.ok or type(gen_res.value) ~= "string" then
					status:set("save failed: " .. host.message(gen_res))
					tone:set("red")
					return
				end
				local next_fields = clone_fields(fields:peek())
				next_fields.new_api_key = gen_res.value
				fields:set(next_fields)
				cur_fields = next_fields
			end

			local set = settings_lib.changes(cur_fields, vals)
			local n = count_keys(set)
			if n == 0 then
				status:set("nothing changed")
				tone:set("dim")
				return
			end

			local save_res = host.call("config_save", ui.object(set))
			if not save_res.ok then
				if save_res.error ~= nil and save_res.error.kind == "invalid" then
					status:set(host.message(save_res))
				else
					status:set("save failed: " .. host.message(save_res))
				end
				tone:set("red")
				return
			end

			local show_res = host.call("config_show")
			if not show_res.ok then
				status:set("save failed: " .. host.message(show_res))
				tone:set("red")
				return
			end

			config:set(show_res.value)
			fields:set(settings_lib.load_fields(show_res.value))
			status:set(settings_lib.saved_message(n))
			tone:set("green")
		end)
		if task_err ~= nil then
			status:set("save failed: " .. task_err.message)
			tone:set("red")
		end
		saving:set(false)
	end)
end

local function plain_field_row(key: string, label: string, placeholder: string): Node
	return ui.row {
		w_full = true,
		items = "center",
		gap = 8,
		min_w = 0,
		ui.text {
			label,
			literal = true,
			w = 110,
			shrink = 0,
			color = theme.dim,
			text_size = theme.size.md,
		},
		ui.input {
			id = "field-" .. key,
			grow = 1,
			min_w = 0,
			px = 8,
			py = 4,
			bg = theme.card,
			border = 1,
			border_color = theme.line,
			rounded = theme.radius.button,
			color = theme.text,
			text_size = theme.size.base,
			placeholder = placeholder,
			placeholder_color = theme.faint,
			value = function(): string
				return fields:get().plain[key] or ""
			end,
			on_change = function(text: string)
				if not is_locked_peek() then
					set_plain(key, text)
				end
			end,
			disabled = is_locked,
			spellcheck = false,
			autocorrect = false,
			smart_punctuation = false,
		},
	}
end

local function secret_field_row(key: string, label: string): Node
	return ui.row {
		w_full = true,
		items = "center",
		gap = 8,
		min_w = 0,
		ui.text {
			label,
			literal = true,
			w = 110,
			shrink = 0,
			color = theme.dim,
			text_size = theme.size.md,
		},
		ui.input {
			id = "field-" .. key,
			secure = true,
			grow = 1,
			min_w = 0,
			px = 8,
			py = 4,
			bg = theme.card,
			border = 1,
			border_color = theme.line,
			rounded = theme.radius.button,
			color = theme.text,
			text_size = theme.size.base,
			placeholder = function(): string
				return settings_lib.secret_hint(config:get(), key)
			end,
			placeholder_color = theme.faint,
			value = function(): string
				return fields:get().secrets[key] or ""
			end,
			on_change = function(text: string)
				if not is_locked_peek() then
					set_secret(key, text)
				end
			end,
			disabled = is_locked,
			spellcheck = false,
			autocorrect = false,
			smart_punctuation = false,
		},
	}
end

local function render(props: Props): Node
	local function current_tab(): string
		local v = props.view:get()
		if v ~= nil and v.nav ~= nil and type(v.nav.tab) == "string" then
			return v.nav.tab
		end
		return "cloud"
	end

	local function get_readiness(): any
		local v = props.view:get()
		if v ~= nil and v.panel ~= nil then
			return v.panel.readiness
		end
		return nil
	end

	local function get_catalog(): { any }
		local v = props.view:get()
		if v ~= nil and v.panel ~= nil and type(v.panel.catalog) == "table" then
			return v.panel.catalog
		end
		return {}
	end

	local function get_default_model(): string
		local r = get_readiness()
		if type(r) == "table" and type(r.default_model) == "string" then
			return r.default_model
		end
		return ""
	end

	local provider_targets = ui.computed(function(): settings_lib.ProviderTargets?
		return settings_lib.provider_targets(get_readiness())
	end)

	local provider_options = ui.computed(function(): { string }
		local t = provider_targets:get()
		return if t ~= nil then t.options else {}
	end)

	local tab_buttons: { Node } = {}
	for _, entry in TABS do
		local tab_id = entry[1]
		local tab_label = entry[2]
		table.insert(
			tab_buttons,
			ui.button {
				id = "tab-" .. tab_id,
				role = "tab",
				selected = function(): boolean
					return current_tab() == tab_id
				end,
				grow = 1,
				px = 12,
				py = 7,
				border = 0,
				rounded = 5,
				justify = "center",
				items = "center",
				cursor = "pointer",
				bg = function(): Color
					return if current_tab() == tab_id then theme.line else "transparent"
				end,
				color = function(): Color
					return if current_tab() == tab_id then theme.text else theme.dim
				end,
				hover = {
					color = theme.text,
				},
				on_click = function()
					ui.invoke("navigate", { mode = "settings", tab = tab_id })
				end,
				ui.text {
					tab_label,
					literal = true,
					text_size = theme.size.base,
				},
			}
		)
	end

	local tab_bar_props: { [any]: any } = {
		role = "tablist",
		w_full = true,
		p = 3,
		gap = 3,
		bg = theme.card,
		border = 1,
		border_color = theme.line,
		rounded = 8,
	}
	for i, btn in tab_buttons do
		tab_bar_props[i] = btn
	end

	local function cloud_tab(): Node
		local provider_rows: { Node } = {
			ui.text {
				"// providers (one is enough)",
				literal = true,
				text_gradient = COPPER,
				weight = 700,
				text_size = theme.size.md,
			},
		}
		for _, row in SECRET_ROWS do
			table.insert(provider_rows, secret_field_row(row[1], row[2]))
		end

		local providers_section_props: { [any]: any } = {
			w_full = true,
			gap = 8,
			min_w = 0,
		}
		for i, child in provider_rows do
			providers_section_props[i] = child
		end

		return ui.column {
			id = "section-cloud",
			w_full = true,
			gap = 16,
			min_h = 280,
			min_w = 0,
			ui.column(providers_section_props),
			ui.column {
				w_full = true,
				gap = 8,
				min_w = 0,
				ui.text {
					"// access",
					literal = true,
					text_gradient = COPPER,
					weight = 700,
					text_size = theme.size.md,
				},
				ui.row {
					w_full = true,
					items = "center",
					gap = 8,
					ui.text {
						"connection",
						literal = true,
						w = 110,
						shrink = 0,
						color = theme.dim,
						text_size = theme.size.md,
					},
					ui.text {
						"Private · encrypted SSH",
						literal = true,
						color = theme.text,
						text_size = theme.size.sm,
					},
				},
				ui.text {
					"No domain or tunnel account required.",
					literal = true,
					color = theme.dim,
					text_size = theme.size.sm,
				},
				ui.row {
					w_full = true,
					items = "center",
					gap = 8,
					min_w = 0,
					ui.text {
						"api key",
						literal = true,
						w = 110,
						shrink = 0,
						color = theme.dim,
						text_size = theme.size.md,
					},
					ui.row {
						grow = 1,
						min_w = 0,
						items = "center",
						gap = 8,
						ui.text {
							id = "field-LOBO_API_KEY",
							function(): string
								local f = fields:get()
								if f.new_api_key ~= nil and #f.new_api_key > 0 then
									return settings_lib.mask_new(f.new_api_key)
								end
								local c = config:get()
								local val = if type(c) == "table" and type(c.values) == "table"
									then c.values.LOBO_API_KEY
									else nil
								if type(val) == "string" and #val > 0 then
									return val
								end
								return "not set"
							end,
							literal = true,
							grow = 1,
							min_w = 0,
							truncate = true,
							text_size = theme.size.sm,
							color = function(): Color
								local f = fields:get()
								return if f.new_api_key ~= nil and #f.new_api_key > 0 then theme.amber else theme.text
							end,
						},
						link_button {
							id = "gen-api-key",
							label = "generate",
							tone = "cyan",
							disabled = is_locked,
							on_click = run_gen_api_key,
						},
					},
				},
				plain_field_row("LOBO_CLOUD_PORT", "cloud port", "8933"),
			},
		}
	end

	local function defaults_tab(): Node
		local cloud_buttons: { Node } = {}
		for _, option in CLOUD_OPTIONS do
			table.insert(
				cloud_buttons,
				ui.button {
					id = "field-LOBO_CLOUD-" .. option,
					bg = "transparent",
					border = 0,
					px = 0,
					py = 0,
					rounded = 0,
					dim = false,
					disabled = is_locked,
					cursor = function(): Cursor
						return if is_locked() then "default" else "pointer"
					end,
					pressed = function(): boolean
						return settings_lib.picker_value(fields:get(), "LOBO_CLOUD", "secure") == option
					end,
					color = function(): Color
						if is_locked() then
							return theme.faint
						end
						return if settings_lib.picker_value(fields:get(), "LOBO_CLOUD", "secure") == option
							then theme.green
							else theme.dim
					end,
					hover = {
						bg = "transparent",
						color = theme.text,
					},
					on_click = function()
						if not is_locked_peek() then
							set_plain("LOBO_CLOUD", option)
						end
					end,
					ui.text {
						function(): string
							if settings_lib.picker_value(fields:get(), "LOBO_CLOUD", "secure") == option then
								return "[" .. option .. "]"
							end
							return " " .. option .. " "
						end,
						literal = true,
						text_size = theme.size.base,
					},
				}
			)
		end

		local cloud_picker_row_props: { [any]: any } = {
			gap = 8,
			items = "center",
		}
		for i, btn in cloud_buttons do
			cloud_picker_row_props[i] = btn
		end

		local rows: { Node } = {
			ui.text {
				"// cloud defaults (empty = built-in)",
				literal = true,
				text_gradient = COPPER,
				weight = 700,
				text_size = theme.size.md,
			},
			ui.show(function(): boolean
				return provider_targets:get() ~= nil
			end, function(): Node
				return ui.row {
					id = "field-LOBO_PROVIDER",
					w_full = true,
					items = "center",
					gap = 8,
					min_w = 0,
					ui.text {
						"provider",
						literal = true,
						w = 110,
						shrink = 0,
						color = theme.dim,
						text_size = theme.size.md,
					},
					ui.each(provider_options, function(option: string): Node
						local function is_selected(): boolean
							local t = provider_targets:get()
							local def = if t ~= nil then t.def else ""
							return settings_lib.picker_value(fields:get(), "LOBO_PROVIDER", def) == option
						end

						return ui.button {
							id = "field-LOBO_PROVIDER-" .. option,
							bg = "transparent",
							border = 0,
							px = 0,
							py = 0,
							rounded = 0,
							dim = false,
							disabled = is_locked,
							cursor = function(): Cursor
								return if is_locked() then "default" else "pointer"
							end,
							pressed = is_selected,
							color = function(): Color
								if is_locked() then
									return theme.faint
								end
								return if is_selected() then theme.green else theme.dim
							end,
							hover = {
								bg = "transparent",
								color = theme.text,
							},
							on_click = function()
								if not is_locked_peek() then
									set_plain("LOBO_PROVIDER", option)
								end
							end,
							ui.text {
								function(): string
									if is_selected() then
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
			end),
			ui.row {
				w_full = true,
				items = "center",
				gap = 8,
				min_w = 0,
				ui.text {
					"model",
					literal = true,
					w = 110,
					shrink = 0,
					color = theme.dim,
					text_size = theme.size.md,
				},
				model_select {
					models = get_catalog,
					value = function(): string
						return settings_lib.picker_value(fields:get(), "LOBO_MODEL", get_default_model())
					end,
				},
			},
			plain_field_row("LOBO_IMAGE", "pod image", "ghcr.io/1905/lobocode:latest-qwen4-q4"),
		}

		for _, row in NUMERIC_TOP do
			table.insert(rows, plain_field_row(row[1], row[2], row[3]))
		end

		table.insert(
			rows,
			ui.row {
				id = "field-LOBO_CLOUD",
				w_full = true,
				items = "center",
				gap = 8,
				min_w = 0,
				ui.text {
					"runpod cloud",
					literal = true,
					w = 110,
					shrink = 0,
					color = theme.dim,
					text_size = theme.size.md,
				},
				ui.row(cloud_picker_row_props),
			}
		)

		for _, row in NUMERIC_BOTTOM do
			table.insert(rows, plain_field_row(row[1], row[2], row[3]))
		end

		local section_props: { [any]: any } = {
			w_full = true,
			gap = 8,
			min_w = 0,
		}
		for i, child in rows do
			section_props[i] = child
		end

		return ui.column {
			id = "section-defaults",
			w_full = true,
			gap = 16,
			min_h = 280,
			min_w = 0,
			ui.column(section_props),
		}
	end

	return ui.column {
		id = "settings",
		w_full = true,
		p = 22,
		gap = 16,
		bg = theme.bg,
		ui.column {
			w_full = true,
			gap = 12,
			ui.row {
				w_full = true,
				justify = "between",
				items = "end",
				gap = 12,
				ui.row {
					items = "end",
					gap = 12,
					logo {},
					ui.text {
						"config",
						literal = true,
						text_size = theme.size.sm,
						color = theme.dim,
					},
				},
				link_button {
					id = "back",
					label = "← panel",
					tone = "dim",
					on_click = function()
						ui.invoke("navigate", { mode = "panel" })
					end,
				},
			},
			raster_bar {
				active = function(): boolean
					return saving:get() or clients_view.is_active()
				end,
			},
		},
		ui.show(function(): boolean
			return current_tab() ~= "clients"
		end, function(): Node
			return ui.column {
				w_full = true,
				min_w = 0,
				p = 10,
				gap = 8,
				bg = theme.card,
				border = 1,
				border_color = theme.line,
				rounded = theme.radius.box,
				ui.text {
					id = "config-path",
					function(): string
						local c = config:get()
						if type(c) == "table" and type(c.path) == "string" and #c.path > 0 then
							return c.path
						end
						return "~/.config/lobo/config.env"
					end,
					literal = true,
					w_full = true,
					min_w = 0,
					text_size = theme.size.md,
					color = theme.text,
					selectable = true,
					wrap = true,
				},
				ui.row {
					gap = 14,
					items = "center",
					link_button {
						id = "reveal-config",
						label = "reveal in finder",
						tone = "cyan",
						on_click = function()
							run_action("reveal_config")
						end,
					},
					link_button {
						id = "open-config",
						label = "open in editor",
						tone = "cyan",
						disabled = function(): boolean
							local c = config:get()
							return not (type(c) == "table" and c.exists == true)
						end,
						on_click = function()
							run_action("open_config")
						end,
					},
				},
			}
		end),
		ui.row(tab_bar_props),
		ui.switch(current_tab, {
			cloud = cloud_tab,
			defaults = defaults_tab,
			clients = function(): Node
				return ui.column {
					id = "section-clients",
					w_full = true,
					gap = 16,
					min_h = 280,
					min_w = 0,
					clients_view.render { view = props.view },
				}
			end,
		}),
		ui.show(function(): boolean
			return current_tab() ~= "clients"
		end, function(): Node
			return ui.row {
				w_full = true,
				items = "start",
				gap = 8,
				ui.text {
					id = "status",
					status,
					literal = true,
					grow = 1,
					min_w = 0,
					wrap = true,
					text_size = theme.size.sm,
					live = "polite",
					color = function(): Color
						return TONES[tone:get()] or theme.dim
					end,
				},
				ui.row {
					gap = 8,
					shrink = 0,
					items = "center",
					bracket_button {
						id = "revert",
						label = "REVERT",
						tone = "dim",
						disabled = is_locked,
						on_click = function()
							if is_locked_peek() then
								return
							end
							fields:set(settings_lib.load_fields(config:peek()))
							status:set("")
							tone:set("dim")
						end,
					},
					bracket_button {
						id = "save",
						label = "SAVE",
						tone = "green",
						disabled = is_locked,
						on_click = save_now,
					},
				},
			}
		end),
	}
end

return {
	render = render,
	ensure_loaded = ensure_loaded,
	save_now = save_now,
}
