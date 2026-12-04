local ADDON_NAME, ns = ...

-- The single authority for client differences. One TOC serves every supported
-- build through its multi-interface declaration; the profile below is derived
-- from the running client's own build observation, never from which TOC file
-- a particular engine chose to read. Keep every product-specific value in the
-- baselines table and every product-specific branch behind ns.Client.
ns.PlatformProfile = nil
ns.Client = nil

local baselines = {
	{ product = "forever", version = "1.60.1", interface = 16001, minInterface = 16000, maxInterface = 16999 },
	{ product = "classic", version = "5.5.4", interface = 50504, minInterface = 50500, maxInterface = 50599 },
	{ product = "classic-era", version = "1.15.9", interface = 11509, minInterface = 11500, maxInterface = 11599 },
	{ product = "anniversary", version = "2.5.6", interface = 20506, minInterface = 20500, maxInterface = 20599 },
	{ product = "titan", version = "3.80.2", interface = 38002, minInterface = 38000, maxInterface = 38999 },
	{ product = "retail", version = "12.1.7", interface = 120107, minInterface = 120000, maxInterface = 129999 },
}

-- Select strictly by the observed product interface band. Unsupported builds stay
-- unselected: Runtime reports the failure instead of guessing a profile.
-- GetBuildInfo is guarded so catalog-only loads (hosted test harnesses without
-- engine stubs) simply leave the client unselected instead of erroring.
local interface = type(GetBuildInfo) == "function" and select(4, GetBuildInfo()) or nil
if type(interface) == "number" then
	for _, baseline in ipairs(baselines) do
		if interface >= baseline.minInterface and interface <= baseline.maxInterface then
			ns.PlatformProfile = baseline
			ns.Client = baseline.product
			break
		end
	end
end
