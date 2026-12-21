--!strict

local theme = require("../lib/theme")
local view_lib = require("../lib/view")
local bracket_button = require("../widgets/bracket_button")
local start_card = require("./start_card")

type View = view_lib.View
type FailView = view_lib.FailView

export type Props = {
	view: State<View?>,
	error: State<string>,
}

return function(props: Props): Node
	local function panel(): any
		local v = props.view:get()
		return if v ~= nil then v.panel else nil
	end

	local fail_state = ui.computed(function(): FailView
		return view_lib.fail(panel())
	end)

	local tail_state = ui.computed(function(): { string }
		return fail_state:get().tail
	end)

	return ui.column {
		gap = 8,
		ui.rich {
			id = "fail-message",
			literal = true,
			text_size = theme.size.md,
			wrap = true,
			lines = 3,
			truncate = true,
			ui.span {
				"[FAIL] ",
				literal = true,
				color = theme.red,
				weight = 700,
			},
			ui.span {
				function(): string
					return fail_state:get().message
				end,
				literal = true,
				color = theme.text,
			},
		},
		ui.show(function(): boolean
			return #tail_state:get() > 0
		end, function(): Node
			return ui.column {
				id = "fail-tail",
				bg = theme.card,
				rounded = theme.radius.button,
				p = 8,
				gap = 2,
				ui.each(tail_state, function(_line: string, _i: number, row: State<string>): Node
					return ui.text {
						function(): string
							return row:get()
						end,
						literal = true,
						text_size = theme.size.xs,
						color = theme.faint,
						truncate = true,
					}
				end, {
					gap = 2,
				}),
			}
		end),
		ui.show(function(): boolean
			local p = panel()
			local has_pod = p ~= nil and p.snap ~= nil and p.snap.pod ~= nil
			return not has_pod and p ~= nil and p.start_allowed == true
		end, function(): Node
			return start_card {
				view = props.view,
				start_label = "RETRY",
				error = props.error,
			}
		end),
		ui.row {
			gap = 8,
			ui.show(function(): boolean
				local p = panel()
				if p == nil then
					return false
				end
				local has_pod = p.snap ~= nil and p.snap.pod ~= nil
				return p.start_allowed ~= true or has_pod
			end, function(): Node
				return bracket_button {
					id = "fail-stop",
					label = function(): string
						local p = panel()
						if p ~= nil and p.start_allowed ~= true then
							return "RETRY STOP"
						end
						return fail_state:get().primary.label
					end,
					tone = "red",
					on_click = function()
						ui.invoke("stop")
					end,
				}
			end),
			bracket_button {
				id = "dismiss",
				label = "DISMISS",
				tone = "dim",
				disabled = function(): boolean
					local p = panel()
					return p == nil or p.start_allowed ~= true
				end,
				on_click = function()
					ui.invoke("dismiss")
				end,
			},
		},
	}
end
