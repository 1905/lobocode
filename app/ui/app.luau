--!strict

local theme = require("./lib/theme")
local host = require("./lib/host")
local view_lib = require("./lib/view")
local clients_lib = require("./lib/clients")
local panel_view = require("./panel/panel")
local settings_view = require("./settings/settings")
local clients_view = require("./settings/clients")

type View = view_lib.View

local view: State<View?> = ui.state("view", nil :: View?)
local now_s: State<number> = ui.state("now_s", os.time())
local panel_error: State<string> = ui.state("panel_error", "")

local last_runtime_key: string? = nil
local was_in_settings = false
local was_in_clients = false

ui.every(1000, function()
	now_s:set(os.time())
end)

ui.socket("app://view", {
	json = true,
	on_message = function(m: any)
		view:set(m :: View)
	end,
})

ui.effect(function()
	local v = view:get()
	if v == nil then
		was_in_settings = false
		was_in_clients = false
		return
	end
	local mode = if v.nav ~= nil and type(v.nav.mode) == "string" then v.nav.mode else "panel"
	local tab = if v.nav ~= nil and type(v.nav.tab) == "string" then v.nav.tab else "cloud"
	local in_settings = mode == "settings"
	local in_clients = in_settings and tab == "clients"

	local next_key = clients_lib.runtime_key(v.panel)
	local key_changed = false
	if last_runtime_key == nil then
		last_runtime_key = next_key
	elseif next_key ~= last_runtime_key then
		last_runtime_key = next_key
		key_changed = true
	end

	if in_settings and not was_in_settings then
		settings_view.ensure_loaded()
	end
	was_in_settings = in_settings

	if key_changed then
		clients_view.invalidate(in_clients)
	elseif in_clients and not was_in_clients then
		clients_view.enter_tab()
	end
	was_in_clients = in_clients
end)

ui.command {
	id = "settings",
	title = "Settings…",
	menu = "Application",
	key = "cmd+,",
	run = function()
		ui.invoke("navigate", { mode = "settings" })
	end,
}

ui.command {
	id = "save",
	title = "Save",
	menu = "File",
	key = "cmd+s",
	run = function()
		local v = view:peek()
		if v ~= nil and v.nav ~= nil and v.nav.mode == "settings" and v.nav.tab ~= "clients" then
			settings_view.save_now()
		end
	end,
}

local function run_async(name: string)
	ui.task(function()
		local r = host.call(name)
		if r.ok then
			panel_error:set("")
		else
			panel_error:set(host.message(r))
		end
	end)
end

local function nav_mode(): string
	local v = view:get()
	if v ~= nil and v.nav ~= nil and type(v.nav.mode) == "string" then
		return v.nav.mode
	end
	return "panel"
end

return ui.column {
	id = "root",
	w_full = true,
	h_full = true,
	items = "start",
	font = theme.font,
	bg = theme.bg,
	color = theme.text,
	text_size = theme.size.base,
	on_key = function(e: KeyEvent): boolean?
		if e.editing then
			return nil
		end
		local v = view:peek()
		if v == nil then
			return nil
		end
		local mode = if v.nav ~= nil then v.nav.mode else "panel"
		if mode == "panel" and e.key == "Enter" then
			local p = v.panel
			if p ~= nil and p.phase ~= nil and p.phase.kind == "off" and view_lib.can_start(p) then
				run_async("start")
				return true
			end
		elseif mode == "settings" and e.key == "Escape" then
			ui.invoke("navigate", { mode = "panel" })
			return true
		end
		return nil
	end,
	ui.column {
		id = "content",
		shrink = 0,
		w = function(): Length
			return if nav_mode() == "settings" then 520 else 340
		end,
		on_resize = function(size: Size)
			pcall(ui.invoke, "fit", { w = size.w, h = size.h })
		end,
		ui.show(function(): boolean
			return view:get() ~= nil
		end, function(): Node
			return ui.switch(nav_mode, {
				panel = function(): Node
					return panel_view {
						view = view,
						now_s = now_s,
						error = panel_error,
					}
				end,
				settings = function(): Node
					return settings_view.render {
						view = view,
					}
				end,
			})
		end),
		ui.show(function(): boolean
			local v = view:get()
			return v ~= nil and type(v.notice) == "string" and #v.notice > 0
		end, function(): Node
			return ui.text {
				id = "notice",
				function(): string
					local v = view:get()
					return if v ~= nil and type(v.notice) == "string" then v.notice else ""
				end,
				literal = true,
				px = 14,
				py = 8,
				text_size = theme.size.md,
				color = theme.amber,
				wrap = true,
			}
		end),
	},
}
