#[path = "support/wdc.rs"]
mod wdc;
use wdc::put;

use bytes::Bytes;
use lychee_data::{
    db2,
    dbd::{Definition, Field, Kind},
    emulate_proj::*,
    hotfix,
};
use serde_json::{Value, json};

// Uncompressed WDC4 with inline ID, optional strings, arrays, and a copy table.
// Rows are deliberately written in caller order, including non-monotonic IDs.
fn fixture(columns: &str, rows: &[Value], copies: &[(u32, u32)]) -> (Vec<u8>, Definition) {
    let fields: Vec<_> = columns
        .split_whitespace()
        .map(|word| {
            let (name, ty) = word.split_once(':').unwrap_or((word, "int"));
            let kind = match ty {
                "str" => Kind::String,
                "float" => Kind::Float,
                _ => Kind::Int,
            };
            Field {
                name: name.into(),
                kind,
                foreign_key: None,
                verified: true,
                bits: 32,
                elements: ty.parse().ok(),
                identity: name == "ID",
                inline: true,
                relation: false,
            }
        })
        .collect();
    assert!(fields[0].identity);
    let widths: Vec<_> = fields.iter().map(|f| 4 * f.elements.unwrap_or(1)).collect();
    let stride = widths.iter().sum::<usize>();
    let mut raw = wdc::header(b"WDC4", &widths, rows.len(), copies.len());
    put(&mut raw, 20, 7);
    let start = raw.len();
    raw.resize(start + stride * rows.len(), 0);
    let mut strings = Vec::new();
    let mut offset = 0;
    for (col, field) in fields.iter().enumerate() {
        for (row, values) in rows.iter().enumerate() {
            let at = start + stride * row + offset;
            let value = &values[col];
            if field.kind == Kind::String {
                let ptr = stride * (rows.len() - row) - offset + strings.len();
                put(&mut raw, at, ptr as u32);
                strings.extend(value.as_str().unwrap().bytes());
                strings.push(0);
            } else if field.kind == Kind::Float {
                put(&mut raw, at, (value.as_f64().unwrap() as f32).to_bits());
            } else if let Some(n) = field.elements {
                let arr = value.as_array().unwrap();
                assert_eq!(arr.len(), n);
                for (i, num) in arr.iter().enumerate() {
                    put(&mut raw, at + 4 * i, num.as_i64().unwrap() as u32);
                }
            } else {
                put(&mut raw, at, value.as_i64().unwrap() as u32);
            }
        }
        offset += widths[col];
    }
    put(&mut raw, 88, strings.len() as u32);
    raw.extend(strings);
    for &(to, from) in copies {
        raw.extend(to.to_le_bytes());
        raw.extend(from.to_le_bytes());
    }
    (raw, Definition { fields })
}

fn install(db: &mut ProjectionDb, name: &str, columns: &str, rows: &[Value]) {
    let (raw, def) = fixture(columns, rows, &[]);
    db.bind(name, db2::parse(raw.into()).unwrap(), def, None)
        .unwrap();
}

#[test]
fn emulate_proj_global_colors_copy_order_case_and_packed_bits() {
    let mut db = ProjectionDb::default();
    let (raw, def) = fixture(
        "ID LuaConstantName:str Color",
        &[
            json!([40, "same", 8]),
            json!([30, "same", 7]),
            json!([20, "Same", 3]),
            json!([10, "é", 2]),
            json!([11, "", 1]),
            json!([1, "NORMAL_FONT_COLOR", -11776]),
            json!([2, "WHITE_FONT_COLOR", -1]),
            json!([4, "RED_FONT_COLOR", -57312]),
        ],
        &[(3, 40), (7, 10)],
    );
    db.bind("GlobalColor", db2::parse(raw.into()).unwrap(), def, None)
        .unwrap();
    let rows = project_global_colors(&db, false).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.id, r.base_tag.as_str()))
            .collect::<Vec<_>>(),
        [
            (11, ""),
            (1, "NORMAL_FONT_COLOR"),
            (4, "RED_FONT_COLOR"),
            (20, "Same"),
            (2, "WHITE_FONT_COLOR"),
            (30, "same"),
            (10, "é")
        ]
    );
    assert_eq!(rows[5].packed_color, 7);
    let mut sample: Vec<_> = rows
        .iter()
        .filter(|r| [1, 2, 4].contains(&r.id))
        .map(|r| (r.id, r.packed_color))
        .collect();
    sample.sort();
    assert_eq!(sample, [(1, 0xffffd200), (2, 0xffffffff), (4, 0xffff2020)]);
    println!("GLOBAL_COLOR_SAMPLE={}", json!(sample));
}

#[test]
fn emulate_proj_global_strings_effective_valid_removed_not_public() {
    let mut db = ProjectionDb::default();
    let (raw, def) = fixture(
        "ID BaseTag:str TagText_lang:str",
        &[
            json!([1, "A", "旧"]),
            json!([2, "B", "二"]),
            json!([3, "C", "三"]),
            json!([4, "", "空"]),
        ],
        &[],
    );
    let entry = |id, status, payload: Vec<u8>| hotfix::Entry {
        push: 1,
        table_hash: 7,
        record_id: id,
        region: None,
        unique: None,
        status,
        payload: payload.into(),
    };
    let mut patch = 1u32.to_le_bytes().to_vec();
    patch.extend("A\0新\0".as_bytes());
    let cache = hotfix::Cache {
        version: 9,
        layout: 9,
        build: 71319,
        entries: vec![
            entry(1, hotfix::Status::Valid, patch),
            entry(2, hotfix::Status::Removed, vec![]),
            entry(3, hotfix::Status::NotPublic, vec![]),
        ]
        .into(),
    };
    db.bind(
        "GlobalStrings",
        db2::parse(raw.into()).unwrap(),
        def,
        Some(&cache),
    )
    .unwrap();
    let base = project_global_strings(&db, false).unwrap();
    assert_eq!((&*base["A"], base.len()), ("旧", 3));
    let effective = project_global_strings(&db, true).unwrap();
    assert_eq!(
        effective.into_iter().collect::<Vec<_>>(),
        [("A".into(), "新".into()), ("C".into(), "三".into())]
    );
}

fn encrypted_gems(db: &mut ProjectionDb, patch: Option<hotfix::Patch<hotfix::Fields>>) {
    let (mut raw, def) = fixture("ID Type", &[json!([0, 0])], &[]);
    let start = u32::from_le_bytes(raw[80..84].try_into().unwrap()) as usize;
    raw.splice(
        start..start,
        [1u32.to_le_bytes(), 77u32.to_le_bytes()].concat(),
    );
    put(&mut raw, 72, 0x1234);
    put(&mut raw, 80, (start + 8) as u32);
    let mut table = db2::parse(Bytes::from(raw)).unwrap().bind(def).unwrap();
    if let Some(patch) = patch {
        let mut overlay = hotfix::Overlay::default();
        overlay.apply(77, patch);
        table.set_overlay(overlay);
    }
    db.insert("GemProperties", table);
}

#[test]
fn emulate_proj_encrypted_row_reports_original_key_until_patched() {
    let mut db = ProjectionDb::default();
    encrypted_gems(&mut db, Some(hotfix::Patch::Removed));
    assert_eq!(
        db.lookup_row("GemProperties", 77, false),
        DataLookup::EncryptedRow {
            table: "GemProperties".into(),
            row_id: 77,
            key_id: 0x1234
        }
    );
    assert_eq!(
        db.lookup_row("GemProperties", 77, true),
        DataLookup::NotFound
    );
    assert_eq!(
        db.lookup_row("GemProperties", 76, false),
        DataLookup::NotFound
    );
    encrypted_gems(
        &mut db,
        Some(hotfix::Patch::Valid(
            json!({"Type":2}).as_object().unwrap().clone(),
        )),
    );
    assert!(
        matches!(db.lookup_row("GemProperties",77,true),DataLookup::Found{value,provenance:DataProvenance::ClientDb2} if value["Type"]==2)
    );
}

#[test]
fn emulate_proj_item_spec_join_order_flags_and_gem_availability() {
    let mut db = ProjectionDb::default();
    install(
        &mut db,
        "Item",
        "ID ClassID SubclassID InventoryType",
        &[
            json!([12185, 4, 5, 1]),
            json!([25, 2, 7, 21]),
            json!([37, 2, 0, 13]),
        ],
    );
    let stats = [-1; 10];
    let zeros = [0; 10];
    let true_stats = [7, -1, -1, -1, -1, -1, -1, -1, -1, -1];
    install(
        &mut db,
        "ItemSparse",
        "ID AllowableClass Gem_properties StatModifier_bonusStat:10 Bonding Flags:2",
        &[
            json!([12185, -1, 0, true_stats, 1, [134217728, 0]]),
            json!([37, -1, 77, stats, 2, [67108864, 134217728]]),
            json!([25, -1, 0, zeros, 2, [0, 0]]),
            json!([999, -1, 77, zeros, 2, [0, 0]]),
        ],
    );
    install(
        &mut db,
        "ItemSpec",
        "ID MinLevel MaxLevel ItemType PrimaryStat SecondaryStat SpecializationID",
        &[
            json!([9, 1, 123, 1, 40, 40, 62]),
            json!([1, 1, 123, 1, 40, 40, 63]),
        ],
    );
    let (mut raw, mut def) = fixture(
        "ID SpecID",
        &[json!([3, 102]), json!([1, 103]), json!([5, 0])],
        &[],
    );
    // The third override has no record in the WDC relationship block.
    def.fields.push(Field {
        name: "ItemID".into(),
        inline: false,
        relation: true,
        ..def.fields[1].clone()
    });
    put(&mut raw, 100, 28);
    for word in [2u32, 1173, 1173, 1173, 0, 1173, 1] {
        raw.extend(word.to_le_bytes());
    }
    db.bind(
        "ItemSpecOverride",
        db2::parse(raw.into()).unwrap(),
        def,
        None,
    )
    .unwrap();
    install(
        &mut db,
        "ChrSpecialization",
        "ID ClassID OrderIndex",
        &[json!([63, 8, 1]), json!([62, 8, 0])],
    );
    assert!(matches!(
        db.lookup_row("GemProperties", 77, true),
        DataLookup::Unavailable { .. }
    ));
    assert!(
        project_item_spec_inputs(&db, true)
            .unwrap_err()
            .to_string()
            .contains("GemProperties")
    );
    install(&mut db, "GemProperties", "ID Type", &[json!([5, 4])]);
    let out = project_item_spec_inputs(&db, true).unwrap();
    assert_eq!(out.items.len(), 3);
    let items: Vec<_> = out
        .items
        .iter()
        .map(|(&id, found)| {
            let DataLookup::Found {
                value: r,
                provenance: DataProvenance::ClientDerived,
            } = found
            else {
                panic!("missing item {id}")
            };
            json!([
                id,
                r.class_id,
                r.subclass_id,
                r.inventory_type,
                r.allowable_class,
                r.gem_type,
                r.stats,
                r.bonding,
                r.item_flag_27
            ])
        })
        .collect();
    assert_eq!(
        items,
        [
            json!([25, 2, 7, 21, -1, 0, zeros, 2, false]),
            json!([37, 2, 0, 13, -1, 0, stats, 2, false]),
            json!([12185, 4, 5, 1, -1, 0, true_stats, 1, true])
        ]
    );
    assert_eq!(
        out.rules
            .iter()
            .map(|r| r.specialization_id)
            .collect::<Vec<_>>(),
        [62, 63]
    );
    assert_eq!(out.overrides, [(0, 0), (1173, 102), (1173, 103)]);
    assert_eq!(out.spec_classes, [(62, 8, 0), (63, 8, 1)]);
    let rules: Vec<_> = out
        .rules
        .iter()
        .map(|r| {
            (
                r.min_level,
                r.max_level,
                r.item_type,
                r.primary_stat,
                r.secondary_stat,
                r.specialization_id,
            )
        })
        .collect();
    println!(
        "ITEM_SPEC_SAMPLE={}",
        json!({"items":items,"rules":rules,"overrides":out.overrides,"spec_classes":out.spec_classes})
    );
    install(&mut db, "GemProperties", "ID Type", &[json!([77, 8])]);
    assert!(
        matches!(&project_item_spec_inputs(&db,true).unwrap().items[&37],DataLookup::Found{value,..} if value.gem_type==8)
    );
    encrypted_gems(&mut db, None);
    assert_eq!(
        project_item_spec_inputs(&db, true).unwrap().items[&37],
        DataLookup::EncryptedRow {
            table: "GemProperties".into(),
            row_id: 77,
            key_id: 0x1234
        }
    );
}

#[test]
fn emulate_proj_quest_ui_map_preserves_first_usable_objective() {
    let mut db = ProjectionDb::default();
    install(
        &mut db,
        "QuestPOIBlob",
        "ID QuestID UiMapID ObjectiveIndex",
        &[
            json!([5, 1, 0, -1]),
            json!([6, 1, 17, 1]),
            json!([9, 1, 23, -1]),
            json!([2, 1, 5, -1]),
            json!([7, 2, 9, 2]),
            json!([3, 2, 11, 1]),
            json!([4, 3, 0, -1]),
        ],
    );
    assert_eq!(
        project_quest_ui_map(&db, true)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [(1, 23), (2, 9)]
    );
}

#[test]
fn emulate_proj_spell_core_filters_and_preserves_both_aura_flags() {
    let mut db = ProjectionDb::default();
    install(
        &mut db,
        "SpellName",
        "ID Name_lang:str",
        &[json!([42, "测试"])],
    );
    let misc = "ID SpellID DifficultyID SpellIconFileDataID SchoolMask Attributes:16";
    let mut both = [0; 16];
    both[9] = i32::MIN;
    both[15] = 0x0600_0080;
    let mut other = both;
    other[15] = 0x0200_0000;
    install(
        &mut db,
        "SpellMisc",
        misc,
        &[
            json!([1, 42, 1, 0, 0, other]),
            json!([9, 42, 0, 11, 2, both]),
            json!([3, 42, 0, 99, 4, both]),
        ],
    );
    install(
        &mut db,
        "SpellEffect",
        "ID SpellID DifficultyID EffectIndex Effect ImplicitTarget:2",
        &[
            json!([1, 42, 1, 0, 3, [1, 0]]),
            json!([2, 42, 0, 1, 4, [2, 0]]),
            json!([9, 42, 0, 0, 8, [3, 4]]),
            json!([4, 42, 0, 0, 19, [3, 4]]),
        ],
    );
    install(
        &mut db,
        "SpellPower",
        "ID SpellID OrderIndex PowerType ManaCost PowerCostPct:float PowerCostMaxPct:float ManaPerSecond RequiredAuraSpellID OptionalCost",
        &[
            json!([1, 42, 2, -2, 5, 0.5, 2.0, 7, 8, 9]),
            json!([9, 42, 0, 1, 12, 1.0, 0.0, 1, 2, 3]),
            json!([3, 42, 0, 0, 18, 0.0, 0.0, 0, 0, 0]),
            json!([6, 8, 1, 1, 2, 0.0, 0.0, 1, 1, 1]),
        ],
    );
    let out = project_spell_core(&db, true).unwrap();
    assert_eq!(out.names[&42], "测试");
    assert_eq!(
        out.misc[&42],
        SpellMisc {
            icon_file_data_id: 11,
            school_mask: 2,
            attributes_9: 0x8000_0000,
            spell_aura_secrecy: 0x0600_0000
        }
    );
    assert_eq!(
        out.effect_0[&42],
        SpellEffect {
            effect: 8,
            implicit_target: 3
        }
    );
    assert_eq!(
        out.power[&42]
            .iter()
            .map(|r| r.mana_cost)
            .collect::<Vec<_>>(),
        [12, 18, 5]
    );
    assert_eq!(
        out.power[&42][2],
        SpellPower {
            order_index: 2,
            power_type: -2,
            mana_cost: 5,
            cost_pct: 0.5,
            cost_max_pct: 2.0,
            cost_per_sec: 7.0,
            required_aura_id: 8,
            optional_cost: 9
        }
    );
    install(
        &mut db,
        "SpellMisc",
        misc,
        &[
            json!([1, 42, 0, 1, 1, both]),
            json!([2, 42, 0, 1, 1, other]),
        ],
    );
    assert!(
        project_spell_core(&db, true)
            .unwrap_err()
            .to_string()
            .contains("conflicting")
    );
}

#[test]
fn emulate_proj_atlas_geometry_slices_and_case_insensitive_names() {
    let mut db = ProjectionDb::default();
    install(
        &mut db,
        "UiTextureAtlas",
        "ID FileDataID AtlasWidth AtlasHeight UiTextureAtlasSetID UiCanvasID",
        &[
            json!([10, 123, 128, 64, 1, 1]),
            json!([11, 3034340, 0, 0, 1, 1]),
        ],
    );
    install(
        &mut db,
        "UiTextureAtlasElement",
        "ID Name:str",
        &[json!([20, "Button"]), json!([21, "OnlyBig"])],
    );
    install(
        &mut db,
        "UiTextureAtlasMember",
        "ID UiTextureAtlasID UiTextureAtlasElementID UiCanvasID CommittedName:str Width Height OverrideWidth OverrideHeight CommittedLeft CommittedRight CommittedTop CommittedBottom CommittedFlags",
        &[
            json!([1, 10, 20, 2, "Art-2x", 64, 32, 0, 0, 0, 64, 0, 32, 2]),
            json!([2, 10, 20, 1, "Art", 32, 16, 24, 0, 32, 64, 16, 32, 4]),
            json!([3, 10, 21, 2, "OnlyBig-2x", 12, 8, 0, 0, 0, 12, 0, 8, 0]),
        ],
    );
    install(
        &mut db,
        "UiTextureAtlasElementSliceData",
        "ID UiTextureAtlasElementID Left Top Right Bottom SliceMode",
        &[json!([1, 20, 2, 3, 4, 5, 1]), json!([2, 99, 1, 2, 3, 4, 0])],
    );
    let out = project_atlas(&db, true).unwrap();
    assert_eq!(out.elements[&20], "button");
    assert_eq!(
        out.lookup("bUtToN").unwrap(),
        AtlasMember {
            file_data_id: 123,
            width: 24,
            height: 16,
            tex_coords: [0.25, 0.5, 0.25, 0.5],
            tiles_horizontally: true,
            tiles_vertically: false,
            size_is_override: true
        }
    );
    assert_eq!(
        out.slice("BUTTON"),
        Some(&AtlasSlice {
            left: 2,
            top: 3,
            right: 4,
            bottom: 5,
            mode: SliceMode::Tile
        })
    );
    assert_eq!(out.lookup("ONLYBIG").unwrap().width, 6);
    assert_eq!(out.lookup("button-2x").unwrap().width, 24);
    assert!(out.lookup("absent").is_none());
}

#[test]
fn emulate_proj_atlas_succeeds_without_element_table() {
    let mut db = ProjectionDb::default();
    install(
        &mut db,
        "UiTextureAtlas",
        "ID FileDataID AtlasWidth AtlasHeight UiTextureAtlasSetID UiCanvasID",
        &[json!([2664, 5413429, 512, 256, 1, 1])],
    );
    install(
        &mut db,
        "UiTextureAtlasMember",
        "ID UiTextureAtlasID UiTextureAtlasElementID UiCanvasID CommittedName:str Width Height OverrideWidth OverrideHeight CommittedLeft CommittedRight CommittedTop CommittedBottom CommittedFlags",
        &[json!([
            1,
            2664,
            999,
            1,
            "spinner_shadow",
            201,
            201,
            0,
            0,
            0,
            201,
            0,
            201,
            0
        ])],
    );
    let out = project_atlas(&db, true).unwrap();
    assert!(out.elements.is_empty());
    let shadow = out.lookup("Spinner_Shadow").unwrap();
    assert_eq!(shadow.file_data_id, 5413429);
    assert_eq!((shadow.width, shadow.height), (201, 201));
}
