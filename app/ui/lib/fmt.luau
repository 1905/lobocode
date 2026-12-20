--!strict

local fmt = {}

local function is_finite(n: number): boolean
	return n == n and n ~= math.huge and n ~= -math.huge
end

function fmt.duration(secs: number): string
	local v = if is_finite(secs) then secs else 0
	local t = math.max(0, math.round(v)) + 0
	if t >= 3600 then
		return string.format("%d:%02d:%02d", math.floor(t / 3600), math.floor(t / 60) % 60, t % 60)
	end
	return string.format("%d:%02d", math.floor(t / 60), t % 60)
end

function fmt.gb(bytes: number): string
	return string.format("%.1f", bytes / 1e9)
end

function fmt.bar(frac: number, width: number): string
	local v = if is_finite(frac) then frac else 0
	local n = math.round(math.min(1, math.max(0, v)) * width)
	return string.rep("▓", n) .. string.rep("░", math.max(0, width - n))
end

function fmt.tps(v: number?): string
	if v == nil then
		return "—"
	end
	if v >= 100 then
		return string.format("%.0f", v)
	end
	return string.format("%.1f", v)
end

function fmt.usd(v: number): string
	return string.format("$%.2f", v)
end

return fmt
