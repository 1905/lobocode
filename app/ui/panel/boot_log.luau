--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")
local cursor = require("../widgets/cursor")
local bracket_button = require("../widgets/bracket_button")

type View = view_lib.View
type StepRow = view_lib.StepRow
type DownloadLine = view_lib.DownloadLine

export type Props = {
	view: State<View?>,
	now_s: State<number>,
}

return function(props: Props): Node
	local function panel(): any
		local v = props.view:get()
		return if v ~= nil then v.panel else nil
	end

	local rows_state = ui.computed(function(): { StepRow }
		return view_lib.step_rows(panel())
	end)

	local dl_state = ui.computed(function(): DownloadLine?
		return view_lib.download_line(panel())
	end)

	local health_state = ui.computed(function(): view_lib.BootHealth
		return view_lib.boot_health(panel(), props.now_s:get() * 1000)
	end)

	return ui.column {
		gap = 5,
		ui.each(rows_state, function(initial_row: StepRow, _i: number, row: State<StepRow>): Node
			local step_name = initial_row.step
			return ui.column {
				gap = 3,
				ui.row {
					id = "step-" .. step_name,
					items = "center",
					gap = 8,
					ui.text {
						function(): string
							local m = row:get().mark
							if m == "ok" then
								return "[ OK ]"
							elseif m == "cur" then
								return "[ >> ]"
							end
							return "[ .. ]"
						end,
						literal = true,
						text_size = theme.size.md,
						color = function(): Color
							local m = row:get().mark
							if m == "ok" then
								return theme.green
							elseif m == "cur" then
								return theme.cyan
							end
							return theme.faint
						end,
					},
					ui.text {
						function(): string
							return row:get().label
						end,
						literal = true,
						text_size = theme.size.md,
						color = function(): Color
							return if row:get().mark == "wait" then theme.faint else theme.text
						end,
					},
					ui.show(function(): boolean
						return row:get().mark == "cur"
					end, function(): Node
						return cursor {}
					end),
					ui.div { grow = 1 },
					ui.show(function(): boolean
						return row:get().at ~= nil
					end, function(): Node
						return ui.text {
							function(): string
								return row:get().at or ""
							end,
							literal = true,
							text_size = theme.size.md,
							color = theme.dim,
						}
					end),
				},
				ui.show(function(): boolean
					return step_name == "download" and row:get().mark == "cur" and dl_state:get() ~= nil
				end, function(): Node
					return ui.rich {
						id = "download-line",
						literal = true,
						ml = 56,
						text_size = theme.size.sm,
						letter_spacing = -0.3,
						ui.span {
							function(): string
								local dl = dl_state:get()
								if dl == nil then
									return ""
								end
								if dl.kind == "verify" then
									return "verify"
								end
								return dl.bar or ""
							end,
							literal = true,
							color = function(): Color
								local dl = dl_state:get()
								if dl ~= nil and dl.kind == "verify" then
									return theme.text
								end
								return theme.cyan
							end,
						},
						ui.span {
							function(): string
								local dl = dl_state:get()
								if dl == nil or dl.kind == "verify" then
									return ""
								end
								if dl.kind == "sha" then
									return " verify sha256"
								end
								return " " .. (dl.gb or "") .. " "
							end,
							literal = true,
							color = theme.text,
						},
						ui.span {
							function(): string
								local dl = dl_state:get()
								if dl == nil or dl.kind ~= "bytes" then
									return ""
								end
								return dl.mbps or ""
							end,
							literal = true,
							color = function(): Color
								local dl = dl_state:get()
								if dl ~= nil and dl.mbps_tone == "green" then
									return theme.green
								end
								return theme.amber
							end,
						},
						ui.span {
							function(): string
								local dl = dl_state:get()
								if dl == nil or dl.kind ~= "bytes" or dl.eta == nil then
									return ""
								end
								return " " .. dl.eta
							end,
							literal = true,
							color = theme.dim,
						},
					}
				end),
			}
		end, {
			gap = 5,
			key = function(r: StepRow): string
				return r.step
			end,
		}),
		ui.show(function(): boolean
			local p = panel()
			return p ~= nil and type(p.last_detail) == "string" and #p.last_detail > 0
		end, function(): Node
			return ui.text {
				id = "boot-detail",
				function(): string
					local p = panel()
					return if p ~= nil and type(p.last_detail) == "string" then p.last_detail else ""
				end,
				literal = true,
				mt = 2,
				text_size = theme.size.xs,
				color = theme.faint,
				wrap = true,
				lines = 2,
				truncate = true,
			}
		end),
		ui.text {
			id = "boot-health",
			function(): string
				return health_state:get().text
			end,
			literal = true,
			text_size = theme.size.xs,
			color = function(): Color
				return if health_state:get().stale then theme.amber else theme.dim
			end,
		},
		ui.row {
			mt = 4,
			items = "center",
			justify = "between",
			ui.text {
				id = "boot-elapsed",
				function(): string
					return view_lib.boot_elapsed(panel(), props.now_s:get() * 1000)
				end,
				literal = true,
				weight = 700,
				text_size = theme.size.md,
				color = theme.cyan,
			},
			bracket_button {
				id = "abort",
				label = "ABORT",
				tone = "red",
				on_click = function()
					ui.invoke("stop")
				end,
			},
		},
	}
end
