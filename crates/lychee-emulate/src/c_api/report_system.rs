// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_report_system.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::c_api::set_table_array;
use crate::lua_api::methods::{create_string_static, create_table};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Default)]
pub struct MinorCategoryPolicy {
    pub categories: Vec<u32>,
    pub screenshot: bool,
}

const FRIEND_REPORT: u32 = 8;

const INAPPROPRIATE_COMMUNICATION: u32 = 0;

const INAPPROPRIATE_NAME: u32 = 3;

const MAJOR_CATEGORY_STRINGS: &[&str] = &[
    "REPORTING_MAJOR_CATEGORY_INAPPROPRIATE_COMMUNICATION",
    "REPORTING_MAJOR_CATEGORY_GAMEPLAY_SABOTAGE",
    "REPORTING_MAJOR_CATEGORY_CHEATING",
    "REPORTING_MAJOR_CATEGORY_INAPPROPRIATE_NAME",
    "REPORTING_MAJOR_CATEGORY_INAPPROPRIATE_DECOR",
    "REPORTING_MAJOR_CATEGORY_INAPPROPRIATE_BLUEPRINT",
];

const MINOR_KEYS: &[&str] = &[
    "REPORTING_MINOR_CATEGORY_TEXT_CHAT",
    "REPORTING_MINOR_CATEGORY_BOOSTING",
    "REPORTING_MINOR_CATEGORY_SPAM",
    "REPORTING_MINOR_CATEGORY_AFK",
    "REPORTING_MINOR_CATEGORY_FEEDING",
    "REPORTING_MINOR_CATEGORY_BLOCKING_PROG",
    "REPORTING_MINOR_CATEGORY_HACKING",
    "REPORTING_MINOR_CATEGORY_BOTTING",
    "REPORTING_MINOR_CATEGORY_ADVERTISEMENT",
    "REPORTING_MINOR_CATEGORY_BTAG",
    "REPORTING_MINOR_CATEGORY_GROUP_NAME",
    "REPORTING_MINOR_CATEGORY_CHARACTER_NAME",
    "REPORTING_MINOR_CATEGORY_GUILD_NAME",
    "REPORTING_MINOR_CATEGORY_DESCRIPTION",
    "REPORTING_MINOR_CATEGORY_NAME",
    "REPORTING_MINOR_CATEGORY_HARMFUL_TO_MINORS",
    "REPORTING_MINOR_CATEGORY_DISRUPTION",
    "REPORTING_MINOR_CATEGORY_TVEC",
    "REPORTING_MINOR_CATEGORY_CSEA",
    "REPORTING_MINOR_CATEGORY_NEIGHBORHOOD_NAME",
    "REPORTING_MINOR_CATEGORY_HOUSING_BLUEPRINT",
];

fn baseline_categories(report_type: u32) -> &'static [u32] {
    if report_type == FRIEND_REPORT {
        &[INAPPROPRIATE_NAME, INAPPROPRIATE_COMMUNICATION]
    } else {
        &[]
    }
}

fn major_categories(state: &mut LuaState) -> LuaResult<u32> {
    let report_type = u32::from_stack(state, 1)?;
    let categories = sim(state)?
        .gameplay
        .report_major_categories
        .get(&report_type)
        .cloned()
        .unwrap_or_else(|| baseline_categories(report_type).to_vec());
    let list = create_table(state);
    for (index, category) in categories.into_iter().enumerate() {
        set_table_array(state, list, index as i64 + 1, Val::Num(category.into()));
    }
    state.push(list);
    Ok(1)
}

fn category_string(category: u32) -> LuaResult<&'static str> {
    MAJOR_CATEGORY_STRINGS
        .get(category as usize)
        .copied()
        .ok_or_else(|| lychee_lua_vm::runtime_error("expected a valid ReportMajorCategory"))
}

fn major_category_string(state: &mut LuaState) -> LuaResult<u32> {
    let category = u32::from_stack(state, 1)?;
    let key = create_string_static(state, category_string(category)?);
    state.push(key);
    Ok(1)
}

fn can_report_player(state: &mut LuaState) -> LuaResult<u32> {
    if !matches!(crate::bridge::stack_val(state, 1), Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "playerLocation requires a PlayerLocation table",
        ));
    }
    let eligible = sim(state)?.gameplay.report_player_eligible;
    state.push(Val::Bool(eligible));
    Ok(1)
}

fn minor_categories(state: &mut LuaState) -> LuaResult<u32> {
    let key = (u32::from_stack(state, 1)?, u32::from_stack(state, 2)?);
    let categories = sim(state)?
        .gameplay
        .report_minor_categories
        .get(&key)
        .map(|policy| policy.categories.clone())
        .unwrap_or_default();
    let list = create_table(state);
    for (index, category) in categories.into_iter().enumerate() {
        set_table_array(state, list, index as i64 + 1, Val::Num(category.into()));
    }
    state.push(list);
    Ok(1)
}

fn requires_screenshot(state: &mut LuaState) -> LuaResult<u32> {
    let key = (u32::from_stack(state, 1)?, u32::from_stack(state, 2)?);
    let required = sim(state)?
        .gameplay
        .report_minor_categories
        .get(&key)
        .is_some_and(|policy| policy.screenshot);
    state.push(Val::Bool(required));
    Ok(1)
}

fn minor_category_string(state: &mut LuaState) -> LuaResult<u32> {
    let key = minor_key(u32::from_stack(state, 1)?)?;
    let value = create_string_static(state, key);
    state.push(value);
    Ok(1)
}

fn minor_key(category: u32) -> LuaResult<&'static str> {
    if !category.is_power_of_two() {
        return Err(lychee_lua_vm::runtime_error(
            "expected a valid ReportMinorCategory",
        ));
    }
    MINOR_KEYS
        .get(category.trailing_zeros() as usize)
        .copied()
        .ok_or_else(|| lychee_lua_vm::runtime_error("expected a valid ReportMinorCategory"))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ReportSystem",
        &[
            ("InitiateReportPlayer", |s| {
                let kind = String::from_stack(s, 1)?;
                let mut host = crate::lua_api::sim_mut(s)?;
                host.gameplay.last_report_token += 1;
                let token = host.gameplay.last_report_token;
                host.gameplay.pending_reports.insert(token, kind);
                drop(host);
                s.push(Val::Num(token as f64));
                Ok(1)
            }),
            ("SendReportPlayer", |s| {
                let token = i64::from_stack(s, 1)?;
                let _comment = Option::<String>::from_stack(s, 2)?;
                let mut h = crate::lua_api::sim_mut(s)?;
                if let Some(kind) = h.gameplay.pending_reports.remove(&token) {
                    h.events.push(crate::event::Event {
                        name: "REPORT_PLAYER_RESULT".into(),
                        args: vec![
                            crate::event::EventArg::Number(0.),
                            crate::event::EventArg::String(kind),
                        ],
                    });
                }
                Ok(0)
            }),
        ],
    )?;
    if !sim(state)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_ReportSystem",
        &[
            ("SendReport", send_report),
            ("CanReportPlayer", can_report_player),
            ("GetMajorCategoriesForReportType", major_categories),
            ("GetMajorCategoryString", major_category_string),
            (
                "GetMinorCategoriesForReportTypeAndMajorCategory",
                minor_categories,
            ),
            ("GetMinorCategoryString", minor_category_string),
            ("RequiresScreenshotForReportType", requires_screenshot),
        ],
    )
}

#[derive(Debug)]
pub struct SubmittedReport {
    pub report_type: u32,
    pub major_category: u32,
    pub minor_flags: u32,
    pub comment: String,
    pub target_guid: Option<String>,
    pub battle_net_id: Option<u32>,
    pub crafting_order_id: Option<String>,
}
fn read_report_number(state: &mut LuaState, table: Val, key: &str) -> LuaResult<u32> {
    let value = crate::lua_api::methods::table_get(state, table, key);
    match value {
        Val::Num(number)
            if number.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&number) =>
        {
            Ok(number as u32)
        }
        _ => Err(lychee_lua_vm::runtime_error(format!(
            "invalid report field {key}"
        ))),
    }
}
fn read_report_string(state: &mut LuaState, table: Val, key: &str) -> Option<String> {
    let value = crate::lua_api::methods::table_get(state, table, key);
    crate::lua_api::methods::val_to_string(state, value)
}
fn read_report(state: &mut LuaState) -> LuaResult<SubmittedReport> {
    let info = crate::bridge::stack_val(state, 1);
    let location = crate::bridge::stack_val(state, 2);
    if !matches!(info, Val::Table(_)) || !matches!(location, Val::Table(_) | Val::Nil) {
        return Err(lychee_lua_vm::runtime_error(
            "expected report and optional player location tables",
        ));
    }
    Ok(SubmittedReport {
        report_type: read_report_number(state, info, "reportType")?,
        major_category: read_report_number(state, info, "majorCategory")?,
        minor_flags: read_report_number(state, info, "minorCategoryFlags")?,
        comment: read_report_string(state, info, "comment").unwrap_or_default(),
        target_guid: read_report_string(state, location, "guid"),
        battle_net_id: read_report_number(state, location, "battleNetID").ok(),
        crafting_order_id: read_report_string(state, info, "craftingOrderID"),
    })
}
fn send_report(state: &mut LuaState) -> LuaResult<u32> {
    let report = read_report(state)?;
    let report_type = report.report_type;
    crate::lua_api::sim_mut(state)?
        .gameplay
        .submitted_reports
        .push(report);
    // ReportSystemConstantsDocumentation.lua:143, ReportSystemDocumentation.lua:160.
    crate::lua_api::frame::event(
        state,
        "REPORT_PLAYER_RESULT",
        &[Val::Num(0.0), Val::Num(report_type.into())],
    )?;
    Ok(0)
}
