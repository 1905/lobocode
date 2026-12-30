--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")
local scanlines = require("../widgets/scanlines")
local logo = require("../widgets/logo")
local raster_bar = require("../widgets/raster_bar")
local glitch_text = require("../widgets/glitch_text")

type View = view_lib.View

export type Props = {
	view: State<View?>,
}

return function(props: Props): Node
	local function panel(): any
		local v = props.view:get()
		return if v ~= nil then v.panel else nil
	end

	return ui.column {
		relative = true,
		gap = 8,
		pt = 14,
		pr = 14,
		pb = 10,
		pl = 14,
		bg = theme.card,
		border_sides = { 0, 0, 1, 0 },
		border_color = theme.line,
		window_drag = true,
		scanlines {},
		logo {},
		raster_bar {
			active = function(): boolean
				return view_lib.active(panel())
			end,
		},
		ui.row {
			items = "center",
			gap = 6,
			ui.text {
				"sys:",
				literal = true,
				color = theme.dim,
				text_size = theme.size.md,
			},
			glitch_text {
				id = "phase-word",
				text = function(): string
					return view_lib.phase_word(panel())
				end,
				tone = function(): string
					return view_lib.phase_tone(panel())
				end,
			},
			ui.div { grow = 1 },
			ui.text {
				id = "version",
				function(): string
					local p = panel()
					local ver = if p ~= nil and p.snap ~= nil and p.snap.version ~= nil
						then p.snap.version.version
						else nil
					return if type(ver) == "string" then ver else ""
				end,
				literal = true,
				text_size = theme.size.xs,
				color = theme.faint,
				truncate = true,
			},
		},
		ui.show(function(): boolean
			return #view_lib.header_detail(panel()) > 0
		end, function(): Node
			return ui.text {
				id = "header-detail",
				function(): string
					return view_lib.header_detail(panel())
				end,
				literal = true,
				text_size = theme.size.sm,
				color = theme.dim,
				wrap = true,
				lines = 2,
				truncate = true,
			}
		end),
	}
end
