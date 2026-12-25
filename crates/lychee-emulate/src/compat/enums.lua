-- Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (enum_data, GPL-3.0-only).
Enum.HouseSettingFlags=Enum.HouseSettingFlags or {None=0,HouseAccessAnyone=1,HouseAccessNeighbors=2,HouseAccessGuild=4,HouseAccessFriends=8,HouseAccessParty=16,PlotAccessAnyone=32,PlotAccessNeighbors=64,PlotAccessGuild=128,PlotAccessFriends=256,PlotAccessParty=512,BlueprintExportAnyone=1024,BlueprintExportNeighbors=2048,BlueprintExportGuild=4096,BlueprintExportFriends=8192,BlueprintExportParty=16384}
Enum.OnUpdateMode=Enum.OnUpdateMode or {Disabled=0,RunWhenVisible=1,RunWhenVisibleOnce=2,RunOnce=3,RunAlways=4}
Enum.UnitAuraSoundTrigger=Enum.UnitAuraSoundTrigger or {Added=0,ApplicationsIncreased=1,Removed=2}
Enum.SecretCapability=Enum.SecretCapability or {Scalar=2,Index=4,Format=8,Toggle=16,Color=32,Asset=64}
Enum.InvalidPlotScreenshotReason = Enum.InvalidPlotScreenshotReason or {None=0,OutOfBounds=1,Facing=2,NoNeighborhoodFound=3,NoActivePlayer=4}
Enum.NeighborhoodOwnerType = Enum.NeighborhoodOwnerType or {None=0,Guild=1,Charter=2}
Enum.GameMode = Enum.GameMode or {Standard=1, Plunderstorm=2, WoWHack=3}
Enum.InputDeviceInterfaceType = Enum.InputDeviceInterfaceType or {Mkb=0,Gamepad=1}
if not Enum.StoreError then
  Enum.StoreError = {
    AlreadyOwned = 7,
    BattlepayDisabled = 4,
    ClientRestricted = 13,
    ConsumableTokenOwned = 10,
    InsufficientBalance = 5,
    InvalidPaymentMethod = 1,
    ItemUnavailable = 12,
    Other = 6,
    ParentalControlsNoPurchase = 8,
    PaymentFailed = 2,
    PurchaseDenied = 9,
    Success = 0,
    TooManyTokens = 11,
    WrongCurrency = 3,
  }
end
Enum.AccountStoreCategoryType = Enum.AccountStoreCategoryType or {Creature=1,TransmogSet=2,Mount=3,Icon=4}
Constants.AccountStoreConsts = Constants.AccountStoreConsts or {PlunderstormStoreFrontID=1, WowhackStoreFrontID=3, KegLegRenownCurrencyID=2814, PlunderstormPlunderCurrencyID=3139}
if not Enum.VasServiceType then
  Enum.VasServiceType = {
    AppearanceChange = 2,
    CharacterTransfer = 4,
    FactionChange = 1,
    FactionTransfer = 5,
    GuildFactionChange = 7,
    GuildFactionTransfer = 9,
    GuildNameChange = 6,
    GuildTransfer = 8,
    NameChange = 0,
    RaceChange = 3,
  }
end
if WOW_PROJECT_ID ~= WOW_PROJECT_MAINLINE and WOW_PROJECT_ID ~= WOW_PROJECT_CAMELOT then
    for name, value in pairs(Enum.ItemQuality or {}) do
        _G["LE_ITEM_QUALITY_" .. name:upper()] = value
    end
    if Enum.ItemQuality then
        LE_ITEM_QUALITY_WOW_TOKEN = Enum.ItemQuality.WoWToken
        LE_ITEM_QUALITY_COMMON = Enum.ItemQuality.Standard
        LE_ITEM_QUALITY_UNCOMMON = Enum.ItemQuality.Good
    end
    NUM_LE_ITEM_QUALITYS = Enum.ItemQualityMeta and Enum.ItemQualityMeta.NumValues
    if LE_QUEST_TAG_TYPE_DUNGEON == nil then LE_QUEST_TAG_TYPE_DUNGEON = 6 end
    if LE_QUEST_TAG_TYPE_RAID == nil then LE_QUEST_TAG_TYPE_RAID = 8 end
end
LE_PARTY_CATEGORY_HOME, LE_PARTY_CATEGORY_INSTANCE = 1, 2
if LE_LFG_CATEGORY_BATTLEFIELD == nil then LE_LFG_CATEGORY_BATTLEFIELD = 7 end
if LE_LFG_CATEGORY_FLEXRAID == nil then LE_LFG_CATEGORY_FLEXRAID = 5 end
if LE_LFG_CATEGORY_LFD == nil then LE_LFG_CATEGORY_LFD = 1 end
if LE_LFG_CATEGORY_LFR == nil then LE_LFG_CATEGORY_LFR = 2 end
if LE_LFG_CATEGORY_RF == nil then LE_LFG_CATEGORY_RF = 3 end
if LE_LFG_CATEGORY_SCENARIO == nil then LE_LFG_CATEGORY_SCENARIO = 4 end
if LE_LFG_CATEGORY_WORLDPVP == nil then LE_LFG_CATEGORY_WORLDPVP = 6 end
LE_LFG_CATEGORY_LAIR = 8
if WOW_PROJECT_ID == WOW_PROJECT_MAINLINE or WOW_PROJECT_ID == WOW_PROJECT_CAMELOT then
    Constants.QuestLogConsts = Constants.QuestLogConsts or
        (WOW_PROJECT_ID == WOW_PROJECT_CAMELOT and Constants.QuestLogConstsMainlineCamelot or Constants.QuestLogConstsMainlineRetail)
end
do
    if LE_EXPANSION_BATTLE_FOR_AZEROTH == nil then LE_EXPANSION_BATTLE_FOR_AZEROTH = 7 end
    if LE_EXPANSION_BURNING_CRUSADE == nil then LE_EXPANSION_BURNING_CRUSADE = 1 end
    if LE_EXPANSION_CATACLYSM == nil then LE_EXPANSION_CATACLYSM = 3 end
    if LE_EXPANSION_CLASSIC == nil then LE_EXPANSION_CLASSIC = 0 end
    if LE_EXPANSION_DRAGONFLIGHT == nil then LE_EXPANSION_DRAGONFLIGHT = 9 end
    if LE_EXPANSION_LEGION == nil then LE_EXPANSION_LEGION = 6 end
    if LE_EXPANSION_MIDNIGHT == nil then LE_EXPANSION_MIDNIGHT = 11 end
    if LE_EXPANSION_MISTS_OF_PANDARIA == nil then LE_EXPANSION_MISTS_OF_PANDARIA = 4 end
    if LE_EXPANSION_SHADOWLANDS == nil then LE_EXPANSION_SHADOWLANDS = 8 end
    if LE_EXPANSION_WARLORDS_OF_DRAENOR == nil then LE_EXPANSION_WARLORDS_OF_DRAENOR = 5 end
    if LE_EXPANSION_WAR_WITHIN == nil then LE_EXPANSION_WAR_WITHIN = 10 end
    if LE_EXPANSION_WRATH_OF_THE_LICH_KING == nil then LE_EXPANSION_WRATH_OF_THE_LICH_KING = 2 end
    LE_EXPANSION_9_0, LE_EXPANSION_10_0, LE_EXPANSION_11_0 = 8, 9, 10
end
LE_WORLD_QUEST_QUALITY_COMMON, LE_WORLD_QUEST_QUALITY_RARE, LE_WORLD_QUEST_QUALITY_EPIC = 0, 1, 2
if LE_GAME_ERR_SYSTEM == nil then LE_GAME_ERR_SYSTEM = 1 end
LE_GAME_ERR_SPELL_FAILED_TOTEMS = 270
LE_GAME_ERR_SPELL_FAILED_REAGENTS = 271
LE_GAME_ERR_SPELL_FAILED_REAGENTS_GENERIC = 272
LE_GAME_ERR_SPELL_FAILED_EQUIPPED_ITEM = 275
LE_GAME_ERR_SPELL_FAILED_EQUIPPED_ITEM_CLASS_S = 276
LE_GAME_ERR_SPELL_FAILED_SHAPESHIFT_FORM_S = 277
LE_GAME_ERR_SPELL_FAILED_ANOTHER_IN_PROGRESS = 278
LE_GAME_ERR_SPELL_FAILED_S = 57
LE_GAME_ERR_SPELL_ALREADY_KNOWN_S = 63
LE_GAME_ERR_SPELL_FAILED_ALREADY_AT_FULL_MANA = 533
LE_GAME_ERR_OUT_OF_MANA = 355
LE_GAME_ERR_OUT_OF_RAGE = 356
LE_GAME_ERR_OUT_OF_FOCUS = 357
LE_GAME_ERR_OUT_OF_ENERGY = 358
LE_GAME_ERR_OUT_OF_CHI = 359
LE_GAME_ERR_OUT_OF_HEALTH = 360
LE_GAME_ERR_OUT_OF_RUNES = 361
LE_GAME_ERR_OUT_OF_RUNIC_POWER = 362
LE_GAME_ERR_OUT_OF_SOUL_SHARDS = 363
LE_GAME_ERR_OUT_OF_LUNAR_POWER = 364
LE_GAME_ERR_OUT_OF_HOLY_POWER = 365
LE_GAME_ERR_OUT_OF_MAELSTROM = 366
LE_GAME_ERR_OUT_OF_COMBO_POINTS = 367
LE_GAME_ERR_OUT_OF_INSANITY = 368
LE_GAME_ERR_OUT_OF_ESSENCE = 369
LE_GAME_ERR_OUT_OF_ARCANE_CHARGES = 370
LE_GAME_ERR_OUT_OF_FURY = 371
LE_GAME_ERR_OUT_OF_PAIN = 372
LE_GAME_ERR_OUT_OF_POWER_DISPLAY = 373
LE_GAME_ERR_SPELL_OUT_OF_RANGE = 399
LE_GAME_ERR_SPELL_UNLEARNED_S = 430
LE_GAME_ERR_SPELL_FAILED_ALREADY_AT_FULL_HEALTH = 532
LE_GAME_ERR_SPELL_FAILED_ALREADY_AT_FULL_POWER_S = 534
LE_GAME_ERR_SPELL_FAILED_EQUIPPED_SPECIFIC_ITEM = 347
LE_GAME_ERR_SPELL_FAILED_CANT_FLY_HERE = 1078
LE_GAME_ERR_SPELL_FAILED_NOTUNSHEATHED = 415
LE_GAME_ERR_GENERIC_NO_VALID_TARGETS = 726
LE_GAME_ERR_ITEM_COOLDOWN = 58
LE_GAME_ERR_CANT_USE_ITEM = 208
LE_GAME_ERR_ABILITY_COOLDOWN = 62
LE_GAME_ERR_SPELL_COOLDOWN = 61
LE_GAME_ERR_OUT_OF_RANGE = 171

if not Enum.GameRule then
  Enum.GameRule = {
    AchievementsPanelDisabled = 40,
    ActionButtonTypeOverlayStrategy = 165,
    ActionCombatTargetLockEnabled = 87,
    ActionbarIconIntroDisabled = 60,
    AfterDeathSpectatingUI = 49,
    AllPlayersAreFastMovers = 53,
    AlwaysAllowAlliedRaces = 59,
    AutoAttacksDisabled = 103,
    BagSpaceOverride = 172,
    BagsUIDisabled = 64,
    BlockWhileSheathedAllowed = 88,
    CharNameReservationEnabled = 2,
    CharReservationsPerRealmReopenThreshold = 8,
    CharacterCreateUseFixedBackgroundModel = 55,
    CharacterPanelDisabled = 37,
    CharacterlessLogin = 14,
    ChatLinkLevelToastsDisabled = 63,
    ClearMailOnRealmTransfer = 92,
    CollectionsPanelDisabled = 36,
    CommunitiesPanelDisabled = 41,
    CompactRaidFrameManagerDisabled = 81,
    CustomActionbarOverlayHeightOffset = 33,
    DeleteItemConfirmationDisabled = 62,
    DisableCampsites = 114,
    DisableHonorDecay = 23,
    DisablePct = 9,
    DisableQuickJoin = 162,
    DisableRaidGroups = 163,
    DisableRealmSelection = 113,
    DisableVas = 119,
    DoesNotCountTowardAccountCharacterMax = 142,
    EditModeDisabled = 82,
    EjDungeonsDisabled = 149,
    EjItemSetsDisabled = 151,
    EjJourneysDisabled = 156,
    EjRaidsDisabled = 150,
    EjSuggestedContentDisabled = 148,
    EncounterJournalDisabled = 42,
    EtaRealmLaunchTime = 5,
    ExperienceBarDisabled = 159,
    FastAreaTriggerTick = 52,
    FinderPanelDisabled = 43,
    ForceAlteredFormsOn = 56,
    ForcedChatLanguage = 34,
    ForcedMultiActionBarSetting = 133,
    ForcedPartyFrameScale = 32,
    FrontEndChat = 50,
    FullCharacterCreateDisabled = 84,
    GameMode = 13,
    GdapiCharacterProfileDisabled = 153,
    GroupFinderCapabilities = 98,
    GuildsDisabled = 46,
    HardcoreRuleset = 10,
    HelpPanelDisabled = 45,
    HideAllMultiActionBars = 135,
    HideFaction = 116,
    HideTransmogZeroCost = 161,
    HideUnavailableTransmogSlots = 160,
    HousingDashboardDisabled = 102,
    HousingEnabled = 154,
    IgnoreChrclassDisabledFlag = 54,
    IngameCalendarDisabled = 75,
    IngameFriendsListDisabled = 79,
    IngameMailNotificationDisabled = 74,
    IngameTrackingDisabled = 76,
    IngameWhoListDisabled = 77,
    InstanceDifficultyBannerDisabled = 83,
    LandingPageFactionID = 35,
    LootMethodStyle = 157,
    MacrosDisabled = 80,
    MailGameRule = 132,
    MapPlunderstormCircle = 48,
    MaxAccountCharReservationsPerContentset = 4,
    MaxCharReservationsPerRealm = 3,
    MaxCharactersPerContentSet = 139,
    MaxLootDropLevel = 25,
    MaxNameplateDistance = 28,
    MaxUnitNameDistance = 27,
    MaximizeWorldMapDisabled = 67,
    MerchantFilterDisabled = 101,
    MicrobarScale = 26,
    MinUndeleteLevelRequired = 140,
    MinimapDisabled = 146,
    NameplateCastBarDisabled = 107,
    NoDebuffLimit = 1,
    NoMultiboxing = 15,
    NonPlayerNameplateScale = 31,
    ObjectiveTrackerDisabled = 104,
    PerksProgramActivityTrackingDisabled = 66,
    PersonalResourceDisplayDisabled = 129,
    PetBattlesDisabled = 65,
    PlayerCastBarDisabled = 105,
    PlayerFrameDisabled = 131,
    PlayerNameplateAlternateHealthColor = 58,
    PlayerNameplateDifficultyIcon = 57,
    PlunderstormAreaSelection = 94,
    PremadeGroupFinderStyle = 93,
    PvPInitialRatingOverride = 190,
    QuestLogMicrobuttonDisabled = 47,
    QuestLogPanelDisabled = 71,
    QuestLogSuperTrackingDisabled = 72,
    RaceAlteredFormsDisabled = 78,
    RecommendLeastPopulatedRealm = 169,
    ReleaseSpiritGhostDisabled = 61,
    RepairArmorDisabled = 147,
    ReplaceAbsentGmSeconds = 11,
    ReplaceGmRankLastOnlineSeconds = 12,
    RestrictedAchievementCategoryID = 155,
    Runecarving = 17,
    SelfFoundAllowed = 22,
    SpellbookPanelDisabled = 38,
    StoreDisabled = 44,
    SummoningStones = 108,
    TalentRespecCostMax = 19,
    TalentRespecCostMin = 18,
    TalentRespecCostStep = 20,
    TalentsPanelDisabled = 39,
    TargetCastBarDisabled = 106,
    TargetFrameBuffsDisabled = 85,
    TargetFrameDisabled = 130,
    TimerunningAllowed = 137,
    TransmogEnabled = 109,
    TrivialGroupXPPercent = 7,
    TutorialFrameDisabled = 73,
    UnflaggedPlayersCanAttackPvPFlaggedPlayers = 173,
    UnitFramePvPContextualDisabled = 86,
    UniversalNameplateOcclusion = 51,
    UseGameTableVariation = 164,
    UseSimpleCharacterSelectList = 115,
    UserAddonsDisabled = 29,
    UserScriptsDisabled = 30,
    VanillaAccountMailInstant = 91,
    VanillaNpcKnockback = 16,
    VanillaRageGenerationModifier = 21,
    WorldMapDisabled = 145,
    WorldMapFrameStrata = 100,
    WorldMapHelpPlateDisabled = 70,
    WorldMapLegendDisabled = 99,
    WorldMapTrackingOptionsDisabled = 68,
    WorldMapTrackingPinDisabled = 69,
  }
end

-- Values exported by the inventory subsystem across product families.
Constants.InventoryConstants = Constants.InventoryConstants or {}
local inventory = Constants.InventoryConstants
for key,value in pairs({NumBagSlots=4,NumBankBagSlots=7,NumGenericBankSlots=28}) do
    if inventory[key] == nil then inventory[key] = value end
end
if WOW_PROJECT_ID == WOW_PROJECT_MAINLINE or WOW_PROJECT_ID == WOW_PROJECT_CAMELOT then
    for key,value in pairs({NumReagentBagSlots=1,NumCharacterBankSlots=6,NumAccountBankSlots=5}) do
        if inventory[key] == nil then inventory[key] = value end
    end
end

if LE_LOOT_FILTER_ALL == nil then LE_LOOT_FILTER_ALL = 1 end
if LE_LOOT_FILTER_BOE == nil then LE_LOOT_FILTER_BOE = 7 end
if LE_LOOT_FILTER_CLASS == nil then LE_LOOT_FILTER_CLASS = 2 end
if LE_LOOT_FILTER_SPEC1 == nil then LE_LOOT_FILTER_SPEC1 = 3 end
if LE_LOOT_FILTER_SPEC2 == nil then LE_LOOT_FILTER_SPEC2 = 4 end
if LE_LOOT_FILTER_SPEC3 == nil then LE_LOOT_FILTER_SPEC3 = 5 end
if LE_LOOT_FILTER_SPEC4 == nil then LE_LOOT_FILTER_SPEC4 = 6 end

local pets = Constants.PetConsts
if pets and pets.NUM_PET_SLOTS_THAT_NEED_LEARNED_SPELL and pets.MAX_STABLE_SLOTS then
    pets.MAX_SUMMONABLE_HUNTER_PETS = pets.MAX_SUMMONABLE_HUNTER_PETS or pets.NUM_PET_SLOTS_THAT_NEED_LEARNED_SPELL
    pets.EXTRA_PET_STABLE_SLOT = pets.EXTRA_PET_STABLE_SLOT or pets.MAX_SUMMONABLE_HUNTER_PETS
    pets.STABLED_PETS_FIRST_SLOT_INDEX = pets.STABLED_PETS_FIRST_SLOT_INDEX or pets.EXTRA_PET_STABLE_SLOT
    pets.NUM_PET_SLOTS_HUNTER = pets.NUM_PET_SLOTS_HUNTER or (pets.MAX_STABLE_SLOTS + pets.NUM_PET_SLOTS_THAT_NEED_LEARNED_SPELL)
    pets.MAX_NUM_PET_SLOTS = pets.MAX_NUM_PET_SLOTS or pets.NUM_PET_SLOTS_HUNTER
end

local pad=Constants.GamepadActionBarConstants
if pad and pad.NUM_GROUPS_PER_GAMEPAD_ACTION_BAR and pad.NUM_SLOTS_PER_GAMEPAD_ACTION_BAR_GROUP then
    pad.NUM_SLOTS_PER_GAMEPAD_ACTION_BAR=pad.NUM_GROUPS_PER_GAMEPAD_ACTION_BAR*pad.NUM_SLOTS_PER_GAMEPAD_ACTION_BAR_GROUP
    pad.NUM_PAGEABLE_SLOTS_PER_GAMEPAD_ACTION_BAR_PAGE_UNIT_STANDARD_PAGE=pad.NUM_PAGEABLE_BARS_IN_GAMEPAD_ACTION_BAR_PAGE_UNIT*pad.NUM_SLOTS_PER_GAMEPAD_ACTION_BAR
    pad.NUM_PAGEABLE_SLOTS_PER_GAMEPAD_ACTION_BAR_PAGE_UNIT=pad.NUM_PAGEABLE_SLOTS_PER_GAMEPAD_ACTION_BAR_PAGE_UNIT_STANDARD_PAGE*pad.NUM_STANDARD_PAGES_PER_GAMEPAD_ACTION_BAR_PAGE_UNIT
end
