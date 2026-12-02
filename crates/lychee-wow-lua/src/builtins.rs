//! Client globals implemented in C but absent from the generated API documentation.
//!
//! The generated documentation omits `CreateFrame`, the WoW string and table helpers
//! and the secure binding functions. These records let validation, flow analysis,
//! query and definitions treat them as known client functions.
use std::collections::BTreeMap;

use serde_json::Value;

use crate::api_doc::{ApiKind, ApiRecord, ApiSlot};

/// Source path used for records synthesized from this table.
pub const BUILTIN_PATH: &str = "<builtin>";

struct Builtin {
    name: &'static str,
    args: &'static [(&'static str, &'static str, bool)],
    returns: &'static [(&'static str, &'static str, bool)],
    doc: &'static str,
    protected: bool,
}

const fn f(
    name: &'static str,
    args: &'static [(&'static str, &'static str, bool)],
    returns: &'static [(&'static str, &'static str, bool)],
    doc: &'static str,
) -> Builtin {
    Builtin {
        name,
        args,
        returns,
        doc,
        protected: false,
    }
}

const fn protected(
    name: &'static str,
    args: &'static [(&'static str, &'static str, bool)],
    doc: &'static str,
) -> Builtin {
    Builtin {
        name,
        args,
        returns: &[],
        doc,
        protected: true,
    }
}

const S: &str = "string";
const N: &str = "number";
const A: &str = "any";
const T: &str = "table";
const B: &str = "boolean";
const FN: &str = "function";

const BUILTINS: &[Builtin] = &[
    f(
        "CreateFrame",
        &[
            ("frameType", S, false),
            ("name", S, true),
            ("parent", A, true),
            ("template", S, true),
            ("id", N, true),
        ],
        &[("frame", "Frame", false)],
        "Creates a widget of the given native type, optionally named, parented and inheriting comma-separated XML templates.",
    ),
    f(
        "CreateFont",
        &[("name", S, false)],
        &[("font", "Font", false)],
        "Creates a named Font object.",
    ),
    f(
        "PlaySoundFile",
        &[("sound", "FileAsset", false), ("channel", S, true)],
        &[("willPlay", B, false), ("soundHandle", N, true)],
        "Queues a sound file on the selected channel and returns a handle when it plays.",
    ),
    f(
        "PlayMusic",
        &[("sound", "FileAsset", false)],
        &[("willPlay", B, false)],
        "Plays a music file.",
    ),
    f("StopMusic", &[], &[], "Stops music playback."),
    f(
        "StopSound",
        &[("soundHandle", N, false), ("fadeoutTime", N, true)],
        &[],
        "Stops a sound handle, optionally fading out in milliseconds.",
    ),
    f(
        "MuteSoundFile",
        &[("sound", "FileAsset", false)],
        &[],
        "Mutes playback of a sound file.",
    ),
    f(
        "UnmuteSoundFile",
        &[("sound", "FileAsset", false)],
        &[],
        "Restores playback of a muted sound file.",
    ),
    f(
        "hooksecurefunc",
        &[
            ("tableOrName", A, false),
            ("name", A, false),
            ("hook", FN, true),
        ],
        &[],
        "Runs a post-hook after a global or table function without tainting the original.",
    ),
    f(
        "InCombatLockdown",
        &[],
        &[("inLockdown", B, false)],
        "Returns true while protected frames and functions are locked because the player is in combat.",
    ),
    f(
        "securecall",
        &[("func", A, false)],
        &[("result", A, true)],
        "Calls a function securely, preserving taint isolation.",
    ),
    f(
        "securecallfunction",
        &[("func", FN, false)],
        &[("result", A, true)],
        "Calls a function securely.",
    ),
    f(
        "secureexecuterange",
        &[("tbl", T, false), ("func", FN, false)],
        &[],
        "Calls a function securely for each table entry.",
    ),
    f(
        "issecure",
        &[],
        &[("secure", B, false)],
        "Returns true if the current execution path is secure.",
    ),
    f(
        "issecurevariable",
        &[("tableOrName", A, false), ("name", S, true)],
        &[("secure", B, false), ("taint", S, true)],
        "Returns whether a variable is secure and which addon tainted it.",
    ),
    f(
        "forceinsecure",
        &[],
        &[],
        "Taints the current execution path.",
    ),
    f(
        "geterrorhandler",
        &[],
        &[("handler", FN, false)],
        "Returns the current error handler.",
    ),
    f(
        "seterrorhandler",
        &[("handler", FN, false)],
        &[],
        "Replaces the error handler.",
    ),
    f(
        "issecretvalue",
        &[("value", A, true)],
        &[("isSecret", B, false)],
        "Returns true if the value is a secret value.",
    ),
    f(
        "issecrettable",
        &[("value", A, true)],
        &[("isSecret", B, false)],
        "Returns true if the table is a secret table.",
    ),
    f(
        "canaccessvalue",
        &[("value", A, true)],
        &[("canAccess", B, false)],
        "Returns true if the caller can inspect the value.",
    ),
    f(
        "canaccesstable",
        &[("value", A, true)],
        &[("canAccess", B, false)],
        "Returns true if the caller can inspect the table.",
    ),
    f(
        "canaccessallvalues",
        &[],
        &[("canAccess", B, false)],
        "Returns true if the caller can inspect every argument.",
    ),
    f(
        "hasanysecretvalues",
        &[],
        &[("hasSecret", B, false)],
        "Returns true if any argument is a secret value.",
    ),
    f(
        "scrubsecretvalues",
        &[],
        &[("scrubbed", A, true)],
        "Replaces any secret arguments with nil.",
    ),
    f(
        "secretwrap",
        &[],
        &[("wrapped", A, true)],
        "Wraps values as secret values for testing.",
    ),
    f(
        "CreateFromMixins",
        &[],
        &[("object", T, false)],
        "Creates a new table copying fields from each mixin in order.",
    ),
    f(
        "Mixin",
        &[("object", T, false)],
        &[("object", T, false)],
        "Copies fields from each mixin into object and returns it.",
    ),
    f(
        "CopyTable",
        &[("settings", T, false), ("shallow", B, true)],
        &[("copy", T, false)],
        "Returns a deep or shallow copy of a table.",
    ),
    f(
        "MergeTable",
        &[("destination", T, false), ("source", T, false)],
        &[],
        "Appends entries from source into destination.",
    ),
    f(
        "tContains",
        &[("tbl", T, false), ("item", A, false)],
        &[("contains", B, false)],
        "Returns true if tbl contains item.",
    ),
    f(
        "tIndexOf",
        &[("tbl", T, false), ("item", A, false)],
        &[("index", N, true)],
        "Returns the array index of item in tbl, or nil.",
    ),
    f(
        "tInvert",
        &[("tbl", T, false)],
        &[("inverted", T, false)],
        "Returns a table mapping values of tbl to their keys.",
    ),
    f(
        "tDeleteItem",
        &[("tbl", T, false), ("item", A, false)],
        &[],
        "Removes occurrences of item from an array table.",
    ),
    f(
        "tFilter",
        &[
            ("tbl", T, false),
            ("pred", FN, false),
            ("isIndexTable", B, true),
        ],
        &[("filtered", T, false)],
        "Returns a new table containing entries matching pred.",
    ),
    f(
        "tAppendAll",
        &[("tbl", T, false), ("addedArray", T, false)],
        &[],
        "Appends all array elements of addedArray to tbl.",
    ),
    f(
        "unpack",
        &[("list", T, false), ("i", N, true), ("j", N, true)],
        &[("value", A, true)],
        "Returns elements from the given table (Lua 5.1).",
    ),
    f(
        "loadstring",
        &[("chunk", S, false), ("chunkname", S, true)],
        &[("fn", FN, true), ("err", S, true)],
        "Compiles a Lua chunk from a string (Lua 5.1).",
    ),
    f(
        "getfenv",
        &[("f", A, true)],
        &[("env", T, false)],
        "Returns the current environment table (Lua 5.1).",
    ),
    f(
        "setfenv",
        &[("f", A, false), ("table", T, false)],
        &[("fn", FN, true)],
        "Sets the environment table for a function (Lua 5.1).",
    ),
    f(
        "newproxy",
        &[("boolOrProxy", A, true)],
        &[("proxy", A, false)],
        "Creates a blank userdata proxy (Lua 5.1).",
    ),
    f(
        "debugstack",
        &[("start", N, true), ("top", N, true), ("bottom", N, true)],
        &[("stack", S, false)],
        "Returns the current call stack.",
    ),
    f(
        "debuglocals",
        &[("level", N, true)],
        &[("locals", S, false)],
        "Returns local variables of a stack level.",
    ),
    f(
        "RunScript",
        &[("script", S, false)],
        &[],
        "Runs a string of Lua code.",
    ),
    f(
        "strtrim",
        &[("str", S, false), ("chars", S, true)],
        &[("trimmed", S, false)],
        "Removes leading and trailing whitespace or the given characters.",
    ),
    f(
        "strsplit",
        &[
            ("delimiter", S, false),
            ("str", S, false),
            ("pieces", N, true),
        ],
        &[("piece", S, false)],
        "Splits a string on any of the delimiter characters.",
    ),
    f(
        "strsplittable",
        &[
            ("delimiter", S, false),
            ("str", S, false),
            ("pieces", N, true),
        ],
        &[("pieces", T, false)],
        "Splits a string into a table.",
    ),
    f(
        "strjoin",
        &[("delimiter", S, false)],
        &[("joined", S, false)],
        "Joins strings with a delimiter.",
    ),
    f(
        "strconcat",
        &[],
        &[("joined", S, false)],
        "Concatenates strings.",
    ),
    f(
        "strlenutf8",
        &[("str", S, false)],
        &[("length", N, false)],
        "Returns the number of UTF-8 characters.",
    ),
    f(
        "strcmputf8i",
        &[("a", S, false), ("b", S, false)],
        &[("order", N, false)],
        "Case-insensitive UTF-8 comparison.",
    ),
    f(
        "tostringall",
        &[],
        &[("str", S, false)],
        "Converts all arguments to strings.",
    ),
    f(
        "strlower",
        &[("str", S, false)],
        &[("lower", S, false)],
        "Alias of string.lower.",
    ),
    f(
        "strupper",
        &[("str", S, false)],
        &[("upper", S, false)],
        "Alias of string.upper.",
    ),
    f(
        "strlen",
        &[("str", S, false)],
        &[("length", N, false)],
        "Alias of string.len.",
    ),
    f(
        "strsub",
        &[("str", S, false), ("first", N, false), ("last", N, true)],
        &[("sub", S, false)],
        "Alias of string.sub.",
    ),
    f(
        "strfind",
        &[
            ("str", S, false),
            ("pattern", S, false),
            ("init", N, true),
            ("plain", B, true),
        ],
        &[("first", N, true), ("last", N, true)],
        "Alias of string.find.",
    ),
    f(
        "strmatch",
        &[("str", S, false), ("pattern", S, false), ("init", N, true)],
        &[("match", A, true)],
        "Alias of string.match.",
    ),
    f(
        "strrev",
        &[("str", S, false)],
        &[("reversed", S, false)],
        "Alias of string.reverse.",
    ),
    f(
        "strbyte",
        &[("str", S, false), ("first", N, true), ("last", N, true)],
        &[("byte", N, true)],
        "Alias of string.byte.",
    ),
    f(
        "strchar",
        &[],
        &[("str", S, false)],
        "Alias of string.char.",
    ),
    f(
        "strrep",
        &[("str", S, false), ("count", N, false)],
        &[("repeated", S, false)],
        "Alias of string.rep.",
    ),
    f(
        "format",
        &[("format", S, false)],
        &[("formatted", S, false)],
        "Alias of string.format.",
    ),
    f(
        "gsub",
        &[
            ("str", S, false),
            ("pattern", S, false),
            ("replacement", A, false),
            ("count", N, true),
        ],
        &[("result", S, false), ("matches", N, false)],
        "Alias of string.gsub.",
    ),
    f(
        "gmatch",
        &[("str", S, false), ("pattern", S, false)],
        &[("iterator", FN, false)],
        "Alias of string.gmatch.",
    ),
    f(
        "wipe",
        &[("tbl", T, false)],
        &[("tbl", T, false)],
        "Removes every key from a table and returns it.",
    ),
    f(
        "tinsert",
        &[
            ("tbl", T, false),
            ("posOrValue", A, false),
            ("value", A, true),
        ],
        &[],
        "Alias of table.insert.",
    ),
    f(
        "tremove",
        &[("tbl", T, false), ("pos", N, true)],
        &[("removed", A, true)],
        "Alias of table.remove.",
    ),
    f(
        "sort",
        &[("tbl", T, false), ("comparator", FN, true)],
        &[],
        "Alias of table.sort.",
    ),
    f(
        "getn",
        &[("tbl", T, false)],
        &[("length", N, false)],
        "Returns the length of a table.",
    ),
    f(
        "foreach",
        &[("tbl", T, false), ("func", FN, false)],
        &[],
        "Calls a function for each table entry.",
    ),
    f(
        "foreachi",
        &[("tbl", T, false), ("func", FN, false)],
        &[],
        "Calls a function for each array entry.",
    ),
    f(
        "time",
        &[("date", T, true)],
        &[("time", N, false)],
        "Returns the current Unix time or the time of a date table.",
    ),
    f(
        "date",
        &[("format", S, true), ("time", N, true)],
        &[("date", A, false)],
        "Formats a date.",
    ),
    f(
        "difftime",
        &[("a", N, false), ("b", N, false)],
        &[("seconds", N, false)],
        "Returns the difference between two times.",
    ),
    f(
        "abs",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.abs.",
    ),
    f(
        "ceil",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.ceil.",
    ),
    f(
        "floor",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.floor.",
    ),
    f(
        "max",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.max.",
    ),
    f(
        "min",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.min.",
    ),
    f(
        "mod",
        &[("x", N, false), ("y", N, false)],
        &[("result", N, false)],
        "Alias of math.fmod.",
    ),
    f(
        "sqrt",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.sqrt.",
    ),
    f(
        "exp",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.exp.",
    ),
    f(
        "log",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.log.",
    ),
    f(
        "log10",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.log10.",
    ),
    f(
        "frexp",
        &[("x", N, false)],
        &[("m", N, false), ("e", N, false)],
        "Alias of math.frexp.",
    ),
    f(
        "ldexp",
        &[("m", N, false), ("e", N, false)],
        &[("result", N, false)],
        "Alias of math.ldexp.",
    ),
    f(
        "random",
        &[("m", N, true), ("n", N, true)],
        &[("result", N, false)],
        "Alias of math.random.",
    ),
    f(
        "fastrandom",
        &[("m", N, true), ("n", N, true)],
        &[("result", N, false)],
        "Fast pseudo-random number.",
    ),
    f(
        "deg",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.deg.",
    ),
    f(
        "rad",
        &[("x", N, false)],
        &[("result", N, false)],
        "Alias of math.rad.",
    ),
    f(
        "sin",
        &[("degrees", N, false)],
        &[("result", N, false)],
        "Sine of an angle in degrees.",
    ),
    f(
        "cos",
        &[("degrees", N, false)],
        &[("result", N, false)],
        "Cosine of an angle in degrees.",
    ),
    f(
        "tan",
        &[("degrees", N, false)],
        &[("result", N, false)],
        "Tangent of an angle in degrees.",
    ),
    f(
        "asin",
        &[("x", N, false)],
        &[("degrees", N, false)],
        "Arcsine in degrees.",
    ),
    f(
        "acos",
        &[("x", N, false)],
        &[("degrees", N, false)],
        "Arccosine in degrees.",
    ),
    f(
        "atan",
        &[("x", N, false)],
        &[("degrees", N, false)],
        "Arctangent in degrees.",
    ),
    f(
        "atan2",
        &[("y", N, false), ("x", N, false)],
        &[("degrees", N, false)],
        "Arctangent of y/x in degrees.",
    ),
    protected(
        "SetBinding",
        &[("key", S, false), ("command", S, true)],
        "Binds a key to a command; protected during combat.",
    ),
    protected(
        "SetBindingClick",
        &[("key", S, false), ("button", S, false)],
        "Binds a key to a button click; protected during combat.",
    ),
    protected(
        "SetBindingSpell",
        &[("key", S, false), ("spell", S, false)],
        "Binds a key to a spell; protected during combat.",
    ),
    protected(
        "SetBindingItem",
        &[("key", S, false), ("item", S, false)],
        "Binds a key to an item; protected during combat.",
    ),
    protected(
        "SetBindingMacro",
        &[("key", S, false), ("macro", A, false)],
        "Binds a key to a macro; protected during combat.",
    ),
    protected(
        "SetOverrideBinding",
        &[
            ("owner", A, false),
            ("isPriority", B, false),
            ("key", S, false),
            ("command", S, true),
        ],
        "Sets an override binding; protected during combat.",
    ),
    protected(
        "SetOverrideBindingClick",
        &[
            ("owner", A, false),
            ("isPriority", B, false),
            ("key", S, false),
            ("button", S, false),
            ("mouseClick", S, true),
        ],
        "Sets an override click binding; protected during combat.",
    ),
    protected(
        "SetOverrideBindingSpell",
        &[
            ("owner", A, false),
            ("isPriority", B, false),
            ("key", S, false),
            ("spell", S, false),
        ],
        "Sets an override spell binding; protected during combat.",
    ),
    protected(
        "SetOverrideBindingItem",
        &[
            ("owner", A, false),
            ("isPriority", B, false),
            ("key", S, false),
            ("item", S, false),
        ],
        "Sets an override item binding; protected during combat.",
    ),
    protected(
        "SetOverrideBindingMacro",
        &[
            ("owner", A, false),
            ("isPriority", B, false),
            ("key", S, false),
            ("macro", A, false),
        ],
        "Sets an override macro binding; protected during combat.",
    ),
    protected(
        "ClearOverrideBindings",
        &[("owner", A, false)],
        "Clears override bindings; protected during combat.",
    ),
];

/// Names of protected secure-environment functions defined in Blizzard Lua.
pub const PROTECTED_LUA_FUNCTIONS: &[&str] = &[
    "RegisterStateDriver",
    "UnregisterStateDriver",
    "RegisterAttributeDriver",
    "UnregisterAttributeDriver",
    "RegisterUnitWatch",
    "UnregisterUnitWatch",
    "SecureHandlerSetFrameRef",
    "SecureHandlerWrapScript",
    "SecureHandlerUnwrapScript",
    "SecureHandlerExecute",
];

/// Frame methods that require an out-of-combat state on protected frames, beyond
/// the methods the generated documentation marks with `IsProtectedFunction`.
pub const PROTECTED_FRAME_METHODS: &[&str] = &[
    "SetAttribute",
    "SetAttributeNoHandler",
    "ClearAttribute",
    "ClearAttributes",
    "SetFrameRef",
    "WrapScript",
    "UnwrapScript",
    "Execute",
    "SetParent",
    "SetPoint",
    "SetAllPoints",
    "ClearAllPoints",
    "SetSize",
    "SetWidth",
    "SetHeight",
    "Show",
    "Hide",
    "SetShown",
    "Enable",
    "Disable",
    "SetEnabled",
    "RegisterForClicks",
    "SetScale",
];

/// Global tables and constants provided by the client outside any documentation.
pub const BUILTIN_GLOBALS: &[&str] = &[
    "bit",
    "PI",
    "_G",
    "Enum",
    "Constants",
    "math",
    "string",
    "table",
    "coroutine",
    "os",
];

/// Typed client globals declared in emitted Lua definitions and validator workspaces.
pub const BUILTIN_TYPED_GLOBALS: &[(&str, &str)] = &[
    ("UIParent", "Frame"),
    ("WorldFrame", "Frame"),
    ("GameTooltip", "GameTooltip"),
    ("ItemRefTooltip", "GameTooltip"),
    ("DEFAULT_CHAT_FRAME", "Frame"),
    (
        "SlashCmdList",
        "table<string, fun(msg: string, editBox?: EditBox)>",
    ),
    ("hash_SlashCmdList", "table<string, string>"),
    ("BACKPACK_CONTAINER", "number"),
    ("NUM_BAG_SLOTS", "number"),
    ("NUM_TOTAL_EQUIPPED_BAG_SLOTS", "number"),
    ("REAGENTBAG_CONTAINER", "number"),
    ("BANK_CONTAINER", "number"),
    ("NUM_BANKBAGSLOTS", "number"),
    ("WOW_PROJECT_ID", "number"),
    ("WOW_PROJECT_MAINLINE", "number"),
    ("WOW_PROJECT_CLASSIC", "number"),
    ("WOW_PROJECT_BURNING_CRUSADE_CLASSIC", "number"),
    ("WOW_PROJECT_WRATH_CLASSIC", "number"),
    ("WOW_PROJECT_CATACLYSM_CLASSIC", "number"),
    ("WOW_PROJECT_MISTS_CLASSIC", "number"),
    ("WOW_PROJECT_CAMELOT", "number"),
    ("LE_EXPANSION_LEVEL_CURRENT", "number"),
    ("PI", "number"),
];

/// Removed legacy global APIs and their modern replacements in Retail / modern clients.
pub const REMOVED_GLOBAL_REPLACEMENTS: &[(&str, &str)] = &[
    ("GetSpellInfo", "C_Spell.GetSpellInfo"),
    ("GetSpellCooldown", "C_Spell.GetSpellCooldown"),
    ("GetSpellCharges", "C_Spell.GetSpellCharges"),
    ("IsUsableSpell", "C_Spell.IsSpellUsable"),
    ("GetSpellTexture", "C_Spell.GetSpellTexture"),
    ("GetSpellDescription", "C_Spell.GetSpellDescription"),
    ("GetSpellLink", "C_Spell.GetSpellLink"),
    ("GetSpellCount", "C_Spell.GetSpellCastCount"),
    ("GetAddOnMetadata", "C_AddOns.GetAddOnMetadata"),
    ("IsAddOnLoaded", "C_AddOns.IsAddOnLoaded"),
    ("LoadAddOn", "C_AddOns.LoadAddOn"),
    ("GetNumAddOns", "C_AddOns.GetNumAddOns"),
    ("GetAddOnInfo", "C_AddOns.GetAddOnInfo"),
    ("EnableAddOn", "C_AddOns.EnableAddOn"),
    ("DisableAddOn", "C_AddOns.DisableAddOn"),
    (
        "UnitBuff",
        "C_UnitAuras.GetBuffDataByIndex or C_UnitAuras.GetAuraDataByIndex",
    ),
    (
        "UnitDebuff",
        "C_UnitAuras.GetDebuffDataByIndex or C_UnitAuras.GetAuraDataByIndex",
    ),
    ("UnitAura", "C_UnitAuras.GetAuraDataByIndex"),
    ("GetContainerNumSlots", "C_Container.GetContainerNumSlots"),
    (
        "GetContainerNumFreeSlots",
        "C_Container.GetContainerNumFreeSlots",
    ),
    ("GetContainerItemInfo", "C_Container.GetContainerItemInfo"),
    ("GetContainerItemLink", "C_Container.GetContainerItemLink"),
    ("GetItemInfo", "C_Item.GetItemInfo"),
    ("GetItemCount", "C_Item.GetItemCount"),
    ("GetItemIcon", "C_Item.GetItemIconByID"),
    ("GetItemCooldown", "C_Item.GetItemCooldown"),
];

/// Suggest a modern replacement for a removed global API, if known.
pub fn removed_global_replacement(name: &str) -> Option<&'static str> {
    REMOVED_GLOBAL_REPLACEMENTS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, replacement)| *replacement)
}

/// Builtin C++ typedef descriptions referenced by generated API signatures.
const BUILTIN_TYPEDEFS: &[(&str, &str, &str)] = &[
    (
        "SpellIdentifier",
        "number|string",
        "Spell ID (number) or spell name (string); spell ID is preferred for locale independence.",
    ),
    (
        "UnitToken",
        "string",
        "Unit identifier string such as 'player', 'target', 'focus', 'mouseover', 'party1', 'raid1', 'boss1', or 'nameplate1'.",
    ),
    (
        "UnitTokenOptional",
        "string?",
        "Optional unit identifier string (UnitToken) or nil.",
    ),
    (
        "UnitTokenVariant",
        "string",
        "Unit identifier string (UnitToken), including compound tokens such as 'targettarget'.",
    ),
    (
        "UnitTokenRestrictedForAddOns",
        "string",
        "Unit identifier string (UnitToken) subject to addon access restrictions in combat or restricted instances.",
    ),
    (
        "AuraData",
        "table",
        "Aura table returned by C_UnitAuras (fields include name, icon, applications, dispelName, duration, expirationTime, sourceUnit, isStealable, spellId, auraInstanceID, isHelpful, isHarmful). Individual fields may be secret values.",
    ),
    (
        "WOWGUID",
        "string",
        "Globally unique entity identifier string (for example 'Player-0000-00000000' or 'Creature-...').",
    ),
    (
        "FrameEvent",
        "string",
        "Client event name string registered via Frame:RegisterEvent or Frame:RegisterUnitEvent.",
    ),
    (
        "FramePoint",
        "string",
        "Anchor point string: 'TOPLEFT', 'TOP', 'TOPRIGHT', 'LEFT', 'CENTER', 'RIGHT', 'BOTTOMLEFT', 'BOTTOM', or 'BOTTOMRIGHT'.",
    ),
    (
        "DrawLayer",
        "string",
        "Region draw layer: 'BACKGROUND', 'BORDER', 'ARTWORK', 'OVERLAY', or 'HIGHLIGHT'.",
    ),
    (
        "FrameStrata",
        "string",
        "Frame strata: 'WORLD', 'BACKGROUND', 'LOW', 'MEDIUM', 'HIGH', 'DIALOG', 'FULLSCREEN', 'FULLSCREEN_DIALOG', or 'TOOLTIP'.",
    ),
    (
        "FileAsset",
        "string|number",
        "Texture/asset path string or numeric FileDataID.",
    ),
    (
        "TextureAsset",
        "string|number",
        "Texture path string, atlas name, or numeric FileDataID.",
    ),
    (
        "TextureAssetDisk",
        "string|number",
        "Texture file path string or numeric FileDataID.",
    ),
    (
        "uiUnit",
        "number",
        "UI coordinate space scalar in virtual pixels.",
    ),
    ("luaIndex", "number", "One-based Lua array index."),
    (
        "normalizedValue",
        "number",
        "Scalar value normalized to the [0, 1] range.",
    ),
];

/// Synthesize a documented typedef record for well-known C++ API type aliases.
pub fn builtin_typedef(name: &str) -> Option<ApiRecord> {
    let (ty_name, lua_type, doc) = BUILTIN_TYPEDEFS.iter().find(|(n, _, _)| *n == name)?;
    let mut attributes = BTreeMap::new();
    attributes.insert("AliasOf".into(), Value::String((*lua_type).into()));
    Some(ApiRecord {
        kind: ApiKind::Structure,
        name: (*ty_name).into(),
        namespace: None,
        system: Some("Builtin".into()),
        path: BUILTIN_PATH.into(),
        line: 0,
        documentation: vec![(*doc).into()],
        arguments: Vec::new(),
        returns: Vec::new(),
        payload: Vec::new(),
        fields: Vec::new(),
        security: BTreeMap::new(),
        attributes,
    })
}

/// Records for undocumented client functions.
pub fn builtin_records() -> Vec<ApiRecord> {
    BUILTINS
        .iter()
        .map(|builtin| {
            let slot = |(name, ty, nilable): &(&str, &str, bool)| ApiSlot {
                name: (*name).into(),
                lua_type: (*ty).into(),
                nilable: *nilable,
                inner_type: None,
                default: None,
                enum_value: None,
                security: BTreeMap::new(),
                documentation: Vec::new(),
            };
            let mut security = BTreeMap::new();
            if builtin.protected {
                security.insert("IsProtectedFunction".into(), Value::Bool(true));
            }
            ApiRecord {
                kind: ApiKind::Function,
                name: builtin.name.into(),
                namespace: None,
                system: Some("Builtin".into()),
                path: BUILTIN_PATH.into(),
                line: 0,
                documentation: vec![builtin.doc.into()],
                arguments: builtin.args.iter().map(slot).collect(),
                returns: builtin.returns.iter().map(slot).collect(),
                payload: Vec::new(),
                fields: Vec::new(),
                security,
                attributes: BTreeMap::new(),
            }
        })
        .collect()
}

/// Append builtin records whose names are not already documented.
pub fn with_builtins(mut api: Vec<ApiRecord>) -> Vec<ApiRecord> {
    let documented: std::collections::BTreeSet<_> =
        api.iter().map(|record| record.name.clone()).collect();
    api.extend(
        builtin_records()
            .into_iter()
            .filter(|record| !documented.contains(&record.name)),
    );
    api
}
