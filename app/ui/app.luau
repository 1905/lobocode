--!strict

local view: State<any> = ui.state("view", nil :: any)

local PHASE_WORDS: { [string]: string } = {
	loading = "SCAN",
	no_config = "SETUP",
	off = "OFF",
	booting = "BOOT",
	ready = "RUN",
	stopping = "STOP",
	failed = "FAIL",
}

ui.socket("app://view", {
	json = true,
	on_message = function(m: any)
		view:set(m)
	end,
})

return ui.column {
	id = "root",
	ui.text {
		id = "phase-word",
		function()
			local v = view:get()
			if v == nil or v.panel == nil or v.panel.phase == nil then
				return ""
			end
			return PHASE_WORDS[v.panel.phase.kind] or ""
		end,
	},
}
