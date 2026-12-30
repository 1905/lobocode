--!strict

local fmt = require("../lib/fmt")
local cases = require("./fixtures/time_cases")

test("shared duration cases", function()
	for _, c in cases.duration do
		expect(fmt.duration(c[1])).to_be(c[2])
	end
end)

test("number formats", function()
	expect(fmt.gb(22082528352)).to_be("22.1")
	expect(fmt.bar(0.5, 4)).to_be("▓▓░░")
	expect(fmt.bar(0 / 0, 2)).to_be("░░")
	expect(fmt.tps(503.9)).to_be("504")
	expect(fmt.tps(45.1)).to_be("45.1")
	expect(fmt.tps(nil)).to_be("—")
	expect(fmt.usd(0.73)).to_be("$0.73")
end)
