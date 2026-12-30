--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")
local cursor = require("../widgets/cursor")
local header = require("./header")
local footer = require("./footer")
local setup_card = require("./setup_card")
local start_card = require("./start_card")
local boot_log = require("./boot_log")
local ready_card = require("./ready_card")
local fail_card = require("./fail_card")

type View = view_lib.View

export type Props = {
	view: State<View?>,
	now_s: State<number>,
	error: State<string>,
}

return function(props: Props): Node
	local function panel(): any
		local v = props.view:get()
		return if v ~= nil then v.panel else nil
	end

	local function phase_kind(): string
		local p = panel()
		if p ~= nil and p.phase ~= nil and type(p.phase.kind) == "string" then
			return p.phase.kind
		end
		return "loading"
	end

	return ui.column {
		id = "panel",
		w_full = true,
		bg = theme.bg,
		header { view = props.view },
		ui.column {
			p = 14,
			gap = 12,
			ui.switch(phase_kind, {
				loading = function(): Node
					return ui.row {
						id = "phase-loading",
						items = "center",
						gap = 6,
						ui.text {
							"scanning providers",
							literal = true,
							color = theme.dim,
							text_size = theme.size.base,
						},
						cursor {},
					}
				end,
				no_config = function(): Node
					return setup_card { view = props.view }
				end,
				off = function(): Node
					return start_card {
						view = props.view,
						error = props.error,
					}
				end,
				booting = function(): Node
					return boot_log {
						view = props.view,
						now_s = props.now_s,
					}
				end,
				ready = function(): Node
					return ready_card {
						view = props.view,
						now_s = props.now_s,
						error = props.error,
					}
				end,
				stopping = function(): Node
					return ui.row {
						id = "phase-stopping",
						items = "center",
						gap = 6,
						ui.text {
							"[ .. ]",
							literal = true,
							color = theme.cyan,
							text_size = theme.size.base,
						},
						ui.text {
							id = "stopping-detail",
							function(): string
								return view_lib.stopping(panel())
							end,
							literal = true,
							color = theme.text,
							text_size = theme.size.base,
						},
						cursor {},
					}
				end,
				failed = function(): Node
					return fail_card {
						view = props.view,
						error = props.error,
					}
				end,
			}, function(): Node
				return fail_card {
					view = props.view,
					error = props.error,
				}
			end),
			ui.show(function(): boolean
				local p = panel()
				return p ~= nil and type(p.warning) == "string" and #p.warning > 0
			end, function(): Node
				return ui.text {
					id = "warning",
					function(): string
						local p = panel()
						return if p ~= nil and type(p.warning) == "string" then "! " .. p.warning else ""
					end,
					literal = true,
					color = theme.amber,
					text_size = theme.size.sm,
					wrap = true,
					lines = 2,
					truncate = true,
				}
			end),
			ui.show(function(): boolean
				local p = panel()
				return p ~= nil and type(p.logging_error) == "string" and #p.logging_error > 0
			end, function(): Node
				return ui.text {
					id = "logging-error",
					function(): string
						local p = panel()
						return if p ~= nil and type(p.logging_error) == "string"
							then "Logs unavailable: " .. p.logging_error
							else ""
					end,
					literal = true,
					color = theme.amber,
					text_size = theme.size.sm,
					wrap = true,
					lines = 2,
					truncate = true,
				}
			end),
			ui.show(function(): boolean
				local err = props.error:get()
				if #err == 0 then
					return false
				end
				local p = panel()
				if p ~= nil and p.phase ~= nil and p.phase.kind == "failed" and p.phase.message == err then
					return false
				end
				return true
			end, function(): Node
				return ui.text {
					id = "action-error",
					function(): string
						return props.error:get()
					end,
					literal = true,
					color = theme.red,
					text_size = theme.size.sm,
					wrap = true,
				}
			end),
		},
		footer { error = props.error },
	}
end
