//! Client globals implemented in C but absent from the generated API documentation.
//!
//! The generated documentation omits `CreateFrame`, the WoW string and table helpers
//! and the secure binding functions. These records let validation, flow analysis,
//! query and definitions treat them as known client functions.
use std::{
    collections::{BTreeMap, HashMap},
    sync::OnceLock,
};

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

macro_rules! slot {
    ($name:literal, $ty:expr) => {
        ($name, $ty, false)
    };
    ($name:literal, $ty:expr, optional) => {
        ($name, $ty, true)
    };
}

macro_rules! catalog {
    ($( $name:literal ( $( $arg:literal : $ty:expr $(=> $optional:ident)? ),* )
        -> [ $( $ret:literal : $out:expr $(=> $nullable:ident)? ),* ]
        $( @ $protected:ident )? $doc:literal ; )*) => { &[$(Builtin {
            name: $name,
            args: &[$(slot!($arg, $ty $(, $optional)?)),*],
            returns: &[$(slot!($ret, $out $(, $nullable)?)),*],
            protected: catalog!(@flag $($protected)?),
            doc: $doc,
        }),*] };
    (@flag protected) => { true };
    (@flag) => { false };
}

const S: &str = "string";
const N: &str = "number";
const A: &str = "any";
const T: &str = "table";
const B: &str = "boolean";
const FN: &str = "function";

const BUILTINS: &[Builtin] = catalog! {
    "CreateFrame"("frameType": S, "name": S => optional, "parent": A => optional, "template": S => optional, "id": N => optional) -> ["frame": "Frame"]
        "Creates a widget of the given native type, optionally named, parented and inheriting comma-separated XML templates.";
    "CreateFont"("name": S) -> ["font": "Font"]
        "Creates a named Font object.";
    "PlaySoundFile"("sound": "FileAsset", "channel": S => optional) -> ["willPlay": B, "soundHandle": N => optional]
        "Queues a sound file on the selected channel and returns a handle when it plays.";
    "PlayMusic"("sound": "FileAsset") -> ["willPlay": B]
        "Plays a music file.";
    "StopMusic"() -> []
        "Stops music playback.";
    "StopSound"("soundHandle": N, "fadeoutTime": N => optional) -> []
        "Stops a sound handle, optionally fading out in milliseconds.";
    "MuteSoundFile"("sound": "FileAsset") -> []
        "Mutes playback of a sound file.";
    "UnmuteSoundFile"("sound": "FileAsset") -> []
        "Restores playback of a muted sound file.";
    "hooksecurefunc"("tableOrName": A, "name": A, "hook": FN => optional) -> []
        "Runs a post-hook after a global or table function without tainting the original.";
    "InCombatLockdown"() -> ["inLockdown": B]
        "Returns true while protected frames and functions are locked because the player is in combat.";
    "securecall"("func": A) -> ["result": A => optional]
        "Calls a function securely, preserving taint isolation.";
    "securecallfunction"("func": FN) -> ["result": A => optional]
        "Calls a function securely.";
    "secureexecuterange"("tbl": T, "func": FN) -> []
        "Calls a function securely for each table entry.";
    "issecure"() -> ["secure": B]
        "Returns true if the current execution path is secure.";
    "issecurevariable"("tableOrName": A, "name": S => optional) -> ["secure": B, "taint": S => optional]
        "Returns whether a variable is secure and which addon tainted it.";
    "forceinsecure"() -> []
        "Taints the current execution path.";
    "geterrorhandler"() -> ["handler": FN]
        "Returns the current error handler.";
    "seterrorhandler"("handler": FN) -> []
        "Replaces the error handler.";
    "CreateFromMixins"() -> ["object": T]
        "Creates a new table copying fields from each mixin in order.";
    "Mixin"("object": T) -> ["object": T]
        "Copies fields from each mixin into object and returns it.";
    "CopyTable"("settings": T, "shallow": B => optional) -> ["copy": T]
        "Returns a deep or shallow copy of a table.";
    "MergeTable"("destination": T, "source": T) -> []
        "Appends entries from source into destination.";
    "tContains"("tbl": T, "item": A) -> ["contains": B]
        "Returns true if tbl contains item.";
    "tIndexOf"("tbl": T, "item": A) -> ["index": N => optional]
        "Returns the array index of item in tbl, or nil.";
    "tInvert"("tbl": T) -> ["inverted": T]
        "Returns a table mapping values of tbl to their keys.";
    "tDeleteItem"("tbl": T, "item": A) -> []
        "Removes occurrences of item from an array table.";
    "tFilter"("tbl": T, "pred": FN, "isIndexTable": B => optional) -> ["filtered": T]
        "Returns a new table containing entries matching pred.";
    "tAppendAll"("tbl": T, "addedArray": T) -> []
        "Appends all array elements of addedArray to tbl.";
    "unpack"("list": T, "i": N => optional, "j": N => optional) -> ["value": A => optional]
        "Returns elements from the given table (Lua 5.1).";
    "loadstring"("chunk": S, "chunkname": S => optional) -> ["fn": FN => optional, "err": S => optional]
        "Compiles a Lua chunk from a string (Lua 5.1).";
    "getfenv"("f": A => optional) -> ["env": T]
        "Returns the current environment table (Lua 5.1).";
    "setfenv"("f": A, "table": T) -> ["fn": FN => optional]
        "Sets the environment table for a function (Lua 5.1).";
    "newproxy"("boolOrProxy": A => optional) -> ["proxy": A]
        "Creates a blank userdata proxy (Lua 5.1).";
    "debugstack"("start": N => optional, "top": N => optional, "bottom": N => optional) -> ["stack": S]
        "Returns the current call stack.";
    "debuglocals"("level": N => optional) -> ["locals": S]
        "Returns local variables of a stack level.";
    "RunScript"("script": S) -> []
        "Runs a string of Lua code.";
    "strtrim"("str": S, "chars": S => optional) -> ["trimmed": S]
        "Removes leading and trailing whitespace or the given characters.";
    "strsplit"("delimiter": S, "str": S, "pieces": N => optional) -> ["piece": S]
        "Splits a string on any of the delimiter characters.";
    "strsplittable"("delimiter": S, "str": S, "pieces": N => optional) -> ["pieces": T]
        "Splits a string into a table.";
    "strjoin"("delimiter": S) -> ["joined": S]
        "Joins strings with a delimiter.";
    "strconcat"() -> ["joined": S]
        "Concatenates strings.";
    "strlenutf8"("str": S) -> ["length": N]
        "Returns the number of UTF-8 characters.";
    "strcmputf8i"("a": S, "b": S) -> ["order": N]
        "Case-insensitive UTF-8 comparison.";
    "tostringall"() -> ["str": S]
        "Converts all arguments to strings.";
    "strlower"("str": S) -> ["lower": S]
        "Alias of string.lower.";
    "strupper"("str": S) -> ["upper": S]
        "Alias of string.upper.";
    "strlen"("str": S) -> ["length": N]
        "Alias of string.len.";
    "strsub"("str": S, "first": N, "last": N => optional) -> ["sub": S]
        "Alias of string.sub.";
    "strfind"("str": S, "pattern": S, "init": N => optional, "plain": B => optional) -> ["first": N => optional, "last": N => optional]
        "Alias of string.find.";
    "strmatch"("str": S, "pattern": S, "init": N => optional) -> ["match": A => optional]
        "Alias of string.match.";
    "strrev"("str": S) -> ["reversed": S]
        "Alias of string.reverse.";
    "strbyte"("str": S, "first": N => optional, "last": N => optional) -> ["byte": N => optional]
        "Alias of string.byte.";
    "strchar"() -> ["str": S]
        "Alias of string.char.";
    "strrep"("str": S, "count": N) -> ["repeated": S]
        "Alias of string.rep.";
    "format"("format": S) -> ["formatted": S]
        "Alias of string.format.";
    "gsub"("str": S, "pattern": S, "replacement": A, "count": N => optional) -> ["result": S, "matches": N]
        "Alias of string.gsub.";
    "gmatch"("str": S, "pattern": S) -> ["iterator": FN]
        "Alias of string.gmatch.";
    "wipe"("tbl": T) -> ["tbl": T]
        "Removes every key from a table and returns it.";
    "tinsert"("tbl": T, "posOrValue": A, "value": A => optional) -> []
        "Alias of table.insert.";
    "tremove"("tbl": T, "pos": N => optional) -> ["removed": A => optional]
        "Alias of table.remove.";
    "sort"("tbl": T, "comparator": FN => optional) -> []
        "Alias of table.sort.";
    "getn"("tbl": T) -> ["length": N]
        "Returns the length of a table.";
    "foreach"("tbl": T, "func": FN) -> []
        "Calls a function for each table entry.";
    "foreachi"("tbl": T, "func": FN) -> []
        "Calls a function for each array entry.";
    "time"("date": T => optional) -> ["time": N]
        "Returns the current Unix time or the time of a date table.";
    "date"("format": S => optional, "time": N => optional) -> ["date": A]
        "Formats a date.";
    "difftime"("a": N, "b": N) -> ["seconds": N]
        "Returns the difference between two times.";
    "abs"("x": N) -> ["result": N]
        "Alias of math.abs.";
    "ceil"("x": N) -> ["result": N]
        "Alias of math.ceil.";
    "floor"("x": N) -> ["result": N]
        "Alias of math.floor.";
    "max"("x": N) -> ["result": N]
        "Alias of math.max.";
    "min"("x": N) -> ["result": N]
        "Alias of math.min.";
    "mod"("x": N, "y": N) -> ["result": N]
        "Alias of math.fmod.";
    "sqrt"("x": N) -> ["result": N]
        "Alias of math.sqrt.";
    "exp"("x": N) -> ["result": N]
        "Alias of math.exp.";
    "log"("x": N) -> ["result": N]
        "Alias of math.log.";
    "log10"("x": N) -> ["result": N]
        "Alias of math.log10.";
    "frexp"("x": N) -> ["m": N, "e": N]
        "Alias of math.frexp.";
    "ldexp"("m": N, "e": N) -> ["result": N]
        "Alias of math.ldexp.";
    "random"("m": N => optional, "n": N => optional) -> ["result": N]
        "Alias of math.random.";
    "fastrandom"("m": N => optional, "n": N => optional) -> ["result": N]
        "Fast pseudo-random number.";
    "deg"("x": N) -> ["result": N]
        "Alias of math.deg.";
    "rad"("x": N) -> ["result": N]
        "Alias of math.rad.";
    "sin"("degrees": N) -> ["result": N]
        "Sine of an angle in degrees.";
    "cos"("degrees": N) -> ["result": N]
        "Cosine of an angle in degrees.";
    "tan"("degrees": N) -> ["result": N]
        "Tangent of an angle in degrees.";
    "asin"("x": N) -> ["degrees": N]
        "Arcsine in degrees.";
    "acos"("x": N) -> ["degrees": N]
        "Arccosine in degrees.";
    "atan"("x": N) -> ["degrees": N]
        "Arctangent in degrees.";
    "atan2"("y": N, "x": N) -> ["degrees": N]
        "Arctangent of y/x in degrees.";
    "SetBinding"("key": S, "command": S => optional) -> [] @protected
        "Binds a key to a command; protected during combat.";
    "SetBindingClick"("key": S, "button": S) -> [] @protected
        "Binds a key to a button click; protected during combat.";
    "SetBindingSpell"("key": S, "spell": S) -> [] @protected
        "Binds a key to a spell; protected during combat.";
    "SetBindingItem"("key": S, "item": S) -> [] @protected
        "Binds a key to an item; protected during combat.";
    "SetBindingMacro"("key": S, "macro": A) -> [] @protected
        "Binds a key to a macro; protected during combat.";
    "SetOverrideBinding"("owner": A, "isPriority": B, "key": S, "command": S => optional) -> [] @protected
        "Sets an override binding; protected during combat.";
    "SetOverrideBindingClick"("owner": A, "isPriority": B, "key": S, "button": S, "mouseClick": S => optional) -> [] @protected
        "Sets an override click binding; protected during combat.";
    "SetOverrideBindingSpell"("owner": A, "isPriority": B, "key": S, "spell": S) -> [] @protected
        "Sets an override spell binding; protected during combat.";
    "SetOverrideBindingItem"("owner": A, "isPriority": B, "key": S, "item": S) -> [] @protected
        "Sets an override item binding; protected during combat.";
    "SetOverrideBindingMacro"("owner": A, "isPriority": B, "key": S, "macro": A) -> [] @protected
        "Sets an override macro binding; protected during combat.";
    "ClearOverrideBindings"("owner": A) -> [] @protected
        "Clears override bindings; protected during combat.";
};

const SECRET_BUILTINS: &[Builtin] = catalog! {
    "issecretvalue"("value": A => optional) -> ["isSecret": B]
        "Returns true if the value is a secret value.";
    "issecrettable"("value": A => optional) -> ["isSecret": B]
        "Returns true if the table is a secret table.";
    "canaccessvalue"("value": A => optional) -> ["canAccess": B]
        "Returns true if the caller can inspect the value.";
    "canaccesstable"("value": A => optional) -> ["canAccess": B]
        "Returns true if the caller can inspect the table.";
    "canaccessallvalues"() -> ["canAccess": B]
        "Returns true if the caller can inspect every argument.";
    "hasanysecretvalues"() -> ["hasSecret": B]
        "Returns true if any argument is a secret value.";
    "scrubsecretvalues"() -> ["scrubbed": A => optional]
        "Replaces any secret arguments with nil.";
    "secretwrap"() -> ["wrapped": A => optional]
        "Wraps values as secret values for testing.";
};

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
#[rustfmt::skip]
const BUILTIN_TYPEDEFS: &[(&str, &str, &str)] = &[

    ("SpellIdentifier", "number|string", "Spell ID (number) or spell name (string); spell ID is preferred for locale independence."),
    ("UnitToken", "string", "Unit identifier string such as 'player', 'target', 'focus', 'mouseover', 'party1', 'raid1', 'boss1', or 'nameplate1'."),
    ("UnitTokenOptional", "string?", "Optional unit identifier string (UnitToken) or nil."),
    ("UnitTokenVariant", "string", "Unit identifier string (UnitToken), including compound tokens such as 'targettarget'."),
    ("UnitTokenRestrictedForAddOns", "string", "Unit identifier string (UnitToken) subject to addon access restrictions in combat or restricted instances."),
    ("AuraData", "table", "Aura table returned by C_UnitAuras (fields include name, icon, applications, dispelName, duration, expirationTime, sourceUnit, isStealable, spellId, auraInstanceID, isHelpful, isHarmful). Individual fields may be secret values."),
    ("WOWGUID", "string", "Globally unique entity identifier string (for example 'Player-0000-00000000' or 'Creature-...')."),
    ("FrameEvent", "string", "Client event name string registered via Frame:RegisterEvent or Frame:RegisterUnitEvent."),
    ("FramePoint", "string", "Anchor point string: 'TOPLEFT', 'TOP', 'TOPRIGHT', 'LEFT', 'CENTER', 'RIGHT', 'BOTTOMLEFT', 'BOTTOM', or 'BOTTOMRIGHT'."),
    ("DrawLayer", "string", "Region draw layer: 'BACKGROUND', 'BORDER', 'ARTWORK', 'OVERLAY', or 'HIGHLIGHT'."),
    ("FrameStrata", "string", "Frame strata: 'WORLD', 'BACKGROUND', 'LOW', 'MEDIUM', 'HIGH', 'DIALOG', 'FULLSCREEN', 'FULLSCREEN_DIALOG', or 'TOOLTIP'."),
    ("FileAsset", "string|number", "Texture/asset path string or numeric FileDataID."),
    ("TextureAsset", "string|number", "Texture path string, atlas name, or numeric FileDataID."),
    ("TextureAssetDisk", "string|number", "Texture file path string or numeric FileDataID."),
    ("uiUnit", "number", "UI coordinate space scalar in virtual pixels."),
    ("luaIndex", "number", "One-based Lua array index."),
    ("normalizedValue", "number", "Scalar value normalized to the [0, 1] range."),
];

fn builtin_record(kind: ApiKind, name: &str, doc: &str) -> ApiRecord {
    ApiRecord {
        kind,
        name: name.into(),
        namespace: None,
        system: Some("Builtin".into()),
        path: BUILTIN_PATH.into(),
        line: 0,
        documentation: vec![doc.into()],
        arguments: Vec::new(),
        returns: Vec::new(),
        payload: Vec::new(),
        fields: Vec::new(),
        security: BTreeMap::new(),
        attributes: BTreeMap::new(),
    }
}

fn make_builtin_typedef(name: &str, lua_type: &str, doc: &str) -> ApiRecord {
    let mut record = builtin_record(ApiKind::Structure, name, doc);
    record
        .attributes
        .insert("AliasOf".into(), Value::String(lua_type.into()));
    record
}

/// Synthesize a documented typedef record for well-known C++ API type aliases.
pub fn builtin_typedef(name: &str) -> Option<ApiRecord> {
    static INDEX: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    let map = INDEX.get_or_init(|| {
        BUILTIN_TYPEDEFS
            .iter()
            .enumerate()
            .map(|(i, (n, _, _))| (*n, i))
            .collect()
    });
    let &(ty_name, lua_type, doc) = BUILTIN_TYPEDEFS.get(*map.get(name)?)?;
    Some(make_builtin_typedef(ty_name, lua_type, doc))
}

/// All documented C++ API typedef records synthesized from [`BUILTIN_TYPEDEFS`].
pub fn builtin_typedefs() -> Vec<ApiRecord> {
    BUILTIN_TYPEDEFS
        .iter()
        .map(|(ty_name, lua_type, doc)| make_builtin_typedef(ty_name, lua_type, doc))
        .collect()
}

/// Records for undocumented client functions, including 12.x secret-value builtins.
pub fn builtin_records() -> Vec<ApiRecord> {
    build_builtin_records(true)
}

/// Return built-in client function records for `api`, including 12.x secret-value builtins
/// only when `api` declares `ApiKind::Predicate` records.
pub fn builtin_records_for_api(api: &[ApiRecord]) -> Vec<ApiRecord> {
    build_builtin_records(api.iter().any(|r| r.kind == ApiKind::Predicate))
}

pub(crate) fn shared_builtin_records(api: &[ApiRecord]) -> &'static [ApiRecord] {
    static REGULAR: OnceLock<Vec<ApiRecord>> = OnceLock::new();
    static SECRET: OnceLock<Vec<ApiRecord>> = OnceLock::new();
    if api.iter().any(|r| r.kind == ApiKind::Predicate) {
        SECRET.get_or_init(|| build_builtin_records(true))
    } else {
        REGULAR.get_or_init(|| build_builtin_records(false))
    }
}

fn build_builtin_records(include_secret_builtins: bool) -> Vec<ApiRecord> {
    BUILTINS
        .iter()
        .chain(SECRET_BUILTINS.iter().filter(|_| include_secret_builtins))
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
            let mut record = builtin_record(ApiKind::Function, builtin.name, builtin.doc);
            record.arguments = builtin.args.iter().map(slot).collect();
            record.returns = builtin.returns.iter().map(slot).collect();
            if builtin.protected {
                record
                    .security
                    .insert("IsProtectedFunction".into(), Value::Bool(true));
            }
            record
        })
        .collect()
}

/// Append builtin records whose names are not already documented.
pub fn with_builtins(mut api: Vec<ApiRecord>) -> Vec<ApiRecord> {
    let documented: std::collections::BTreeSet<_> =
        api.iter().map(|record| record.name.clone()).collect();
    api.extend(
        builtin_records_for_api(&api)
            .into_iter()
            .filter(|record| !documented.contains(&record.name)),
    );
    api
}
