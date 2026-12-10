//! Resolve DD share selections against the exact backup used by the submitted form.
use super::{
    PublishError, SHARE_GROUPS, http, input, matches_game, normalize_share_group,
    normalize_share_wtf, share_form,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Fields = Map<String, Value>;

pub(crate) struct Group {
    pub name: &'static str,
    pub selector: &'static str,
    pub updates: &'static str,
    keys: &'static [&'static str],
}
impl Group {
    const fn new(
        name: &'static str,
        selector: &'static str,
        updates: &'static str,
        keys: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            selector,
            updates,
            keys,
        }
    }
    fn aliases(&self, item: &Value) -> Vec<String> {
        if item.is_object() {
            self.keys.iter().filter_map(|k| key(&item[*k])).collect()
        } else {
            key(item).into_iter().collect()
        }
    }
}
pub(crate) const GROUPS: [Group; 6] = [
    Group::new(
        "known_addon",
        "known_addon_ids",
        "known_addon_update_ids",
        &["addon_id", "detail_sn", "id", "name"],
    ),
    Group::new(
        "unknown_addon",
        "unknown_addon_ids",
        "unknown_addon_update_ids",
        &["name", "id"],
    ),
    Group::new(
        "material",
        "material_names",
        "material_update_names",
        &["name"],
    ),
    Group::new("font", "font_names", "font_update_names", &["name"]),
    Group::new("known_wa", "known_wa_ids", "known_wa_update_ids", &["uid"]),
    Group::new(
        "unknown_wa",
        "unknown_wa_ids",
        "unknown_wa_update_ids",
        &["uid"],
    ),
];
const RETAIL_KEYS: [&str; 4] = [
    "edit_mode_selectors",
    "cool_down_selectors",
    "default_edit_mode_selector",
    "enable_dd_setup_wizard",
];

fn key(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => n.as_u64().map(|v| v.to_string()),
        _ => None,
    }
}

fn key_list(fields: &Fields, field: &str) -> Result<Option<Vec<String>>, PublishError> {
    let Some(v) = fields.get(field) else {
        return Ok(None);
    };
    let invalid = || input(&format!("DD {field} requires unique non-blank selectors"));
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for v in v.as_array().ok_or_else(invalid)? {
        let s = key(v)
            .filter(|_| v.is_string() || field == "known_addon_ids")
            .ok_or_else(invalid)?;
        if !seen.insert(s.clone()) {
            return Err(invalid());
        }
        out.push(s);
    }
    Ok(Some(out))
}

fn retail_selectors(v: &Value) -> bool {
    RETAIL_KEYS.iter().any(|k| v.get(k).is_some())
}

pub(super) fn validate_share_patch(patch: &Fields, game: &str) -> Result<(), PublishError> {
    for g in &GROUPS {
        let selected = key_list(patch, g.selector)?;
        let updates = key_list(patch, g.updates)?;
        if patch.contains_key(g.name) && (selected.is_some() || updates.is_some()) {
            return Err(input(&format!(
                "DD {} cannot mix raw components and selectors",
                g.name
            )));
        }
        if let (Some(selected), Some(updates)) = (&selected, &updates)
            && updates.iter().any(|s| !selected.contains(s))
        {
            return Err(input(&format!(
                "{} must be a subset of {}",
                g.updates, g.selector
            )));
        }
    }
    if key_list(patch, "wtf_role_ids")?.is_some() && patch.contains_key("wtf") {
        return Err(input("DD wtf cannot mix raw components and selectors"));
    }
    if let Some(ui) = patch
        .get("retail_ui_config")
        .filter(|v| retail_selectors(v))
    {
        let obj = ui
            .as_object()
            .ok_or_else(|| input("invalid retail_ui_config"))?;
        // enable_dd_setup_wizard is also a wire field when accompanied by raw layouts.
        if is_raw_layout(ui) {
            if RETAIL_KEYS[..3].iter().any(|k| obj.contains_key(*k)) {
                return Err(input("cannot mix raw retail layouts and selectors"));
            }
            return Ok(());
        }
        if game != "10001" {
            return Err(input("DD retail layout selectors require game_type 10001"));
        }
        if obj.keys().any(|s| !RETAIL_KEYS.contains(&s.as_str()))
            || obj
                .get("enable_dd_setup_wizard")
                .is_some_and(|v| !v.is_boolean())
        {
            return Err(input("invalid retail_ui_config selector fields"));
        }
        let edit = key_list(obj, "edit_mode_selectors")?.unwrap_or_default();
        key_list(obj, "cool_down_selectors")?;
        let default = obj.get("default_edit_mode_selector");
        if edit.len() > 5
            || (edit.is_empty() && default.is_some())
            || (!edit.is_empty()
                && !default
                    .and_then(Value::as_str)
                    .is_some_and(|v| edit.iter().any(|s| s == v)))
        {
            return Err(input(
                "choose up to five edit layouts and exactly one selected default",
            ));
        }
    }
    Ok(())
}

fn is_raw_layout(v: &Value) -> bool {
    v.get("edit_mode").is_some() || v.get("cool_down").is_some()
}
fn is_selector_form(v: &Value) -> bool {
    retail_selectors(v) && !is_raw_layout(v)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ShareFormMode {
    PreserveCurrent,
    RebuildFromBackup,
}
impl ShareFormMode {
    pub(super) fn for_patch(current: Option<&Fields>, patch: &Fields) -> Self {
        let selectors = GROUPS
            .iter()
            .any(|g| patch.contains_key(g.selector) || patch.contains_key(g.updates))
            || patch.contains_key("wtf_role_ids")
            || patch.get("retail_ui_config").is_some_and(is_selector_form);
        let raw = SHARE_GROUPS
            .iter()
            .chain(["wtf", "retail_ui_config"].iter())
            .any(|k| patch.get(*k).is_some_and(Value::is_object));
        if selectors
            || current.is_none() && !raw
            || current.is_some_and(|c| {
                patch
                    .get("backup_sn")
                    .is_some_and(|v| Some(v) != c.get("backup_sn"))
            })
        {
            Self::RebuildFromBackup
        } else {
            Self::PreserveCurrent
        }
    }
}

fn rows<'a>(v: &'a Value, field: &str) -> Result<&'a [Value], PublishError> {
    match v.get(field) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        _ => Err(input(&format!("invalid DD {field} array"))),
    }
}

fn unique_match<T>(
    mut matches: impl Iterator<Item = T>,
    field: &str,
    value: &str,
) -> Result<T, PublishError> {
    let found = matches.next();
    if let Some(found) = found
        && matches.next().is_none()
    {
        return Ok(found);
    }
    Err(input(&format!(
        "DD {field} selection {value:?} is absent or ambiguous in the chosen backup"
    )))
}

struct GroupCatalog<'a> {
    items: &'a [Value],
    aliases: Vec<Vec<String>>,
}
impl<'a> GroupCatalog<'a> {
    fn resolve(&self, g: &Group, selectors: &[String]) -> Result<BTreeSet<usize>, PublishError> {
        let mut result = BTreeSet::new();
        for selector in selectors {
            let idx = unique_match(
                self.aliases
                    .iter()
                    .enumerate()
                    .filter(|(_, keys)| keys.contains(selector))
                    .map(|(i, _)| i),
                g.name,
                selector,
            )?;
            if !result.insert(idx) {
                return Err(input(&format!(
                    "duplicate DD {} selection: {selector}",
                    g.name
                )));
            }
        }
        Ok(result)
    }
}

struct ShareSource<'a> {
    current: &'a Value,
    backup: &'a Value,
    patch: &'a Fields,
    fresh: bool,
}

impl ShareSource<'_> {
    fn group(&self, g: &Group, account: Option<&str>) -> Result<Value, PublishError> {
        let items = rows(&self.backup[g.name], "items")?;
        let aliases = items.iter().map(|v| g.aliases(v)).collect::<Vec<_>>();
        let mut canonical = BTreeSet::new();
        for a in &aliases {
            if !a.first().is_some_and(|k| canonical.insert(k)) {
                return Err(input(&format!(
                    "missing or duplicate DD {} identity",
                    g.name
                )));
            }
        }
        let catalog = GroupCatalog { items, aliases };
        let previous = &self.current[g.name];
        if let Some(raw) = self.patch.get(g.name) {
            let mut form = normalize_share_group(raw)
                .ok_or_else(|| input(&format!("invalid raw DD {}", g.name)))?;
            for aliases in &catalog.aliases {
                let k = &aliases[0];
                let version = super::number(&form["inner_version"][k])
                    .or_else(|| super::number(&previous["inner_version"][k]))
                    .unwrap_or(1)
                    .max(1);
                form["inner_version"][k] = json!(version);
            }
            let mut fields = raw.as_object().cloned().unwrap_or_default();
            fields.insert("items".into(), form["items"].take());
            fields.insert("inner_version".into(), form["inner_version"].take());
            return Ok(Value::Object(fields));
        }
        let is_wa = g.name.ends_with("_wa");
        let wa_map = account
            .and_then(|acc| self.backup["extra"]["wa_account_info"].get(acc))
            .and_then(Value::as_array);
        let wa_id = |uid: &str| -> Result<&Value, PublishError> {
            unique_match(
                wa_map
                    .into_iter()
                    .flatten()
                    .filter(|m| m["uid"].as_str() == Some(uid)),
                g.name,
                uid,
            )
        };
        let selected = if let Some(selected) = key_list(self.patch, g.selector)? {
            catalog.resolve(g, &selected)?
        } else if self.fresh {
            (0..items.len())
                .filter(|&i| {
                    !is_wa
                        || wa_map
                            .into_iter()
                            .flatten()
                            .any(|v| v["uid"] == catalog.aliases[i][0])
                })
                .collect()
        } else if is_wa && account != selected_account(&self.current["wtf"]) {
            BTreeSet::new()
        } else {
            let selectors = rows(previous, "items")?
                .iter()
                .map(|v| {
                    g.aliases(v)
                        .into_iter()
                        .next()
                        .ok_or_else(|| input("missing DD share item identity"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            catalog.resolve(g, &selectors)?
        };
        let updates = catalog.resolve(g, &key_list(self.patch, g.updates)?.unwrap_or_default())?;
        if !updates.is_subset(&selected) {
            return Err(input(&format!(
                "{} must refer to selected items",
                g.updates
            )));
        }
        let mut versions = Fields::new();
        let mut chosen = vec![];
        for (i, item) in catalog.items.iter().enumerate() {
            let k = &catalog.aliases[i][0];
            let version = super::number(&previous["inner_version"][k])
                .unwrap_or(1)
                .max(1)
                .checked_add(u64::from(updates.contains(&i)))
                .ok_or_else(|| input("DD component version overflow"))?;
            versions.insert(k.clone(), json!(version));
            if selected.contains(&i) {
                let mut item = item.clone();
                if is_wa {
                    if account.is_none() {
                        return Err(input("DD WA selection requires one WTF account"));
                    }
                    let mapping = wa_id(k)?;
                    if g.name == "unknown_wa" {
                        let id = mapping
                            .get("id")
                            .filter(|v| key(v).is_some())
                            .ok_or_else(|| input("missing DD account WA id"))?;
                        let obj = item
                            .as_object_mut()
                            .ok_or_else(|| input("invalid DD WA item"))?;
                        obj.insert("id".into(), id.clone());
                    }
                }
                chosen.push(item);
            }
        }
        Ok(json!({"items":chosen,"inner_version":versions}))
    }
}

pub(super) fn selected_account(wtf: &Value) -> Option<&str> {
    let [a] = wtf["accounts"].as_array()?.as_slice() else {
        return None;
    };
    a["name"].as_str().filter(|name| !name.trim().is_empty())
}
fn hash_selector(prefix: &str, parts: &[&str]) -> String {
    let digest = hex::encode(Sha256::digest(parts.join("\0").as_bytes()));
    format!("{prefix}{}", &digest[..20])
}

struct DdRoleEntry<'a> {
    account: &'a str,
    server: &'a str,
    id: String,
    path_selector: String,
    hash_selector: String,
    index: usize,
    value: &'a Value,
}
fn role_entries<'a>(accounts: &'a [Value], sn: &str) -> Result<Vec<DdRoleEntry<'a>>, PublishError> {
    let mut out = vec![];
    for a in accounts {
        let account = a["name"]
            .as_str()
            .ok_or_else(|| input("missing WTF account name"))?;
        for s in rows(a, "servers")? {
            let server = s["name"]
                .as_str()
                .ok_or_else(|| input("missing WTF server name"))?;
            for (index, value) in rows(s, "items")?.iter().enumerate() {
                let id = key(value)
                    .or_else(|| {
                        ["role_id", "id", "name"]
                            .iter()
                            .find_map(|k| key(&value[*k]))
                    })
                    .ok_or_else(|| input("missing WTF role identity"))?;
                out.push(DdRoleEntry {
                    account,
                    server,
                    index,
                    value,
                    path_selector: format!("{account}/{server}/{id}"),
                    hash_selector: hash_selector(
                        "wtf_",
                        &[sn, account, server, &index.to_string(), &id],
                    ),
                    id,
                });
            }
        }
    }
    Ok(out)
}

impl ShareSource<'_> {
    fn wtf(&self, sn: &str) -> Result<Value, PublishError> {
        if let Some(raw) = self.patch.get("wtf") {
            let wtf = normalize_share_wtf(raw).ok_or_else(|| input("invalid raw WTF selection"))?;
            let mut fields = raw.as_object().cloned().unwrap_or_default();
            fields.insert("accounts".into(), wtf["accounts"].clone());
            return Ok(Value::Object(fields));
        }
        let mut accounts = rows(&self.backup["wtf"], "accounts")?;
        if accounts.is_empty() {
            accounts = rows(self.backup, "wtf_accounts")?;
        }
        let current_accounts = rows(&self.current["wtf"], "accounts")?;
        let selectors = key_list(self.patch, "wtf_role_ids")?;
        if self.fresh && selectors.is_none() {
            return Ok(json!({"accounts":accounts}));
        }
        let carry = selectors.is_none();
        let selected = match selectors {
            Some(list) => list,
            None => role_entries(current_accounts, sn)?
                .into_iter()
                .map(|r| r.path_selector)
                .collect(),
        };
        let available = role_entries(accounts, sn)?;
        let mut wanted = BTreeMap::new();
        for sel in selected {
            let role = unique_match(
                available
                    .iter()
                    .filter(|r| r.hash_selector == sel || r.path_selector == sel || r.id == sel),
                "wtf_role_ids",
                &sel,
            )?;
            if wanted
                .insert((role.account, role.server, role.index), role.value)
                .is_some()
            {
                return Err(input("duplicate selected WTF role"));
            }
        }
        let mut out = vec![];
        for a in accounts {
            let mut servers = vec![];
            for s in rows(a, "servers")? {
                let items: Vec<_> = rows(s, "items")?
                    .iter()
                    .enumerate()
                    .filter_map(|(i, _)| wanted.get(&(a["name"].as_str()?, s["name"].as_str()?, i)))
                    .collect();
                if !items.is_empty() {
                    let mut s = s.clone();
                    s["items"] = json!(items);
                    servers.push(s);
                }
            }
            // A selected account can contain only common SavedVariables.
            if !servers.is_empty()
                || carry
                    && current_accounts.iter().any(|old| {
                        old["name"] == a["name"] && rows(old, "servers").is_ok_and(|s| s.is_empty())
                    })
            {
                let mut a = a.clone();
                a["servers"] = json!(servers);
                out.push(a);
            }
        }
        Ok(json!({"accounts":out}))
    }
}

fn retail_form(
    backup: &Value,
    current: &Value,
    selection: &Value,
    sn: &str,
) -> Result<Value, PublishError> {
    let obj = selection
        .as_object()
        .ok_or_else(|| input("invalid retail_ui_config"))?;
    let mut wire = current.as_object().cloned().unwrap_or_default();
    for (source, field, selectors, prefix) in [
        ("editMode", "edit_mode", "edit_mode_selectors", "em_"),
        ("coolDown", "cool_down", "cool_down_selectors", "cd_"),
    ] {
        let Some(selected) = key_list(obj, selectors)? else {
            continue;
        };
        let mut catalog = vec![];
        for (account, layouts) in backup["retail_ui_config"][source]
            .as_object()
            .into_iter()
            .flatten()
        {
            for (i, layout) in layouts
                .as_array()
                .ok_or_else(|| input("invalid retail layout list"))?
                .iter()
                .enumerate()
            {
                let hash = hash_selector(prefix, &[sn, source, account, &i.to_string()]);
                let path = layout["name"].as_str().map(|n| format!("{account}/{n}"));
                catalog.push((hash, path, account, layout));
            }
        }
        let mut chosen: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut specs = BTreeSet::new();
        for selector in selected {
            let (hash, _, account, layout) = unique_match(
                catalog.iter().filter(|(hash, path, _, _)| {
                    *hash == selector || path.as_ref() == Some(&selector)
                }),
                selectors,
                &selector,
            )?;
            if !seen.insert(hash) {
                return Err(input("duplicate retail layout selection"));
            }
            let mut layout = (*layout).clone();
            if !layout.is_object() {
                return Err(input("invalid retail layout item"));
            }
            if field == "edit_mode" {
                layout["is_default"] = json!(selection["default_edit_mode_selector"] == selector);
            } else if !specs
                .insert(key(&layout["spec_tag"]).ok_or_else(|| input("missing cooldown spec_tag"))?)
            {
                return Err(input("select one cooldown layout per spec_tag"));
            }
            chosen.entry(account).or_default().push(layout);
        }
        wire.insert(field.into(), json!(chosen));
    }
    if let Some(v) = obj.get("enable_dd_setup_wizard") {
        wire.insert("enable_dd_setup_wizard".into(), v.clone());
    }
    Ok(Value::Object(wire))
}

pub(super) fn build_share_form(
    current: Option<&Fields>,
    backup: &Value,
    patch: &Fields,
    target_game: u64,
    fields: &mut Fields,
) -> Result<(), PublishError> {
    let game = target_game.to_string();
    if backup["is_owner"] == false {
        return Err(input("DD backup belongs to another author"));
    }
    if !matches_game(backup, &game) {
        return Err(input(&format!(
            "DD backup belongs to another game (expected {target_game})"
        )));
    }
    validate_share_patch(patch, &game)?;
    if ShareFormMode::for_patch(current, patch) == ShareFormMode::RebuildFromBackup {
        let sn = fields
            .get("backup_sn")
            .and_then(Value::as_str)
            .ok_or_else(|| input("missing DD backup_sn"))?
            .to_owned();
        let current = current.map_or(Value::Null, |m| Value::Object(m.clone()));
        let src = ShareSource {
            fresh: current["backup_sn"] != sn,
            current: &current,
            backup,
            patch,
        };
        let wtf = src.wtf(&sn)?;
        let account = selected_account(&wtf);
        for group in &GROUPS {
            fields.insert(group.name.into(), src.group(group, account)?);
        }
        fields.insert("wtf".into(), wtf);
        match patch.get("retail_ui_config") {
            Some(v) if target_game == 10001 && is_selector_form(v) => {
                let existing = if src.fresh {
                    &Value::Null
                } else {
                    &current["retail_ui_config"]
                };
                fields.insert(
                    "retail_ui_config".into(),
                    retail_form(backup, existing, v, &sn)?,
                );
            }
            None if src.fresh => {
                fields.remove("retail_ui_config");
            }
            _ => {}
        }
        if rows(&fields["wtf"], "accounts")?.is_empty()
            && GROUPS[..4]
                .iter()
                .all(|g| rows(&fields[g.name], "items").is_ok_and(|items| items.is_empty()))
        {
            return Err(input("DD share has no selected backup components"));
        }
    }
    if target_game != 10001 {
        fields.remove("retail_ui_config");
    }
    strip_helpers(fields);
    share_form(fields)
}

pub(super) fn strip_helpers(fields: &mut Fields) {
    for g in &GROUPS {
        fields.remove(g.selector);
        fields.remove(g.updates);
    }
    fields.remove("wtf_role_ids");
}
// A plan can record the operator's selectors without reading the network. At submission,
// bind them to the resolved wire identities and versions before issuing the first write.
// In particular, a backup-index hash cannot be reconstructed from a pruned share tree.
pub(super) fn take_selector_evidence(fields: &mut Fields) -> Fields {
    let mut expectations = Fields::new();
    for name in GROUPS
        .iter()
        .flat_map(|g| [g.selector, g.updates])
        .chain(["wtf_role_ids"])
    {
        if let Some(values) = fields.remove(name) {
            let mut ids: Vec<_> = values
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(key)
                .collect();
            ids.sort();
            expectations.insert(name.into(), json!(ids));
        }
    }
    if fields
        .get("retail_ui_config")
        .is_some_and(|v| is_selector_form(v) || v.is_null())
        && let Some(mut ui) = fields.remove("retail_ui_config")
    {
        for k in ["edit_mode_selectors", "cool_down_selectors"] {
            if let Some(a) = ui.get_mut(k).and_then(Value::as_array_mut) {
                a.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            }
        }
        expectations.insert("retail_ui_config".into(), ui);
    }
    expectations
}

fn selection_projection(group: &str, fields: &Value) -> Option<Value> {
    let v = &fields[group];
    if let Some(g) = GROUPS.iter().find(|g| g.name == group) {
        let norm = normalize_share_group(v)?;
        let mut keys = vec![];
        for item in norm["items"].as_array()? {
            let identity = g.aliases(item).into_iter().next()?;
            keys.push(if group == "unknown_wa" {
                json!([identity, item["id"]])
            } else {
                json!(identity)
            });
        }
        keys.sort_by_cached_key(ToString::to_string);
        return Some(json!({"items":keys,"inner_version":norm["inner_version"]}));
    }
    if group == "wtf" {
        let wtf = normalize_share_wtf(v)?;
        let accounts = wtf["accounts"].as_array()?;
        let mut names = accounts
            .iter()
            .map(|a| a["name"].as_str())
            .collect::<Option<Vec<_>>>()?;
        names.sort_unstable();
        let mut paths: Vec<_> = role_entries(accounts, "")
            .ok()?
            .into_iter()
            .map(|r| r.path_selector)
            .collect();
        paths.sort();
        return Some(json!({"accounts":names,"roles":paths}));
    }
    if group == "retail_ui_config" {
        let mut ui = v.clone();
        for kind in ["edit_mode", "cool_down"] {
            if let Some(layouts) = ui.get_mut(kind).and_then(Value::as_object_mut) {
                for list in layouts.values_mut() {
                    let mut fingerprints = list
                        .as_array()?
                        .iter()
                        .map(http::fingerprint)
                        .collect::<Vec<_>>();
                    fingerprints.sort();
                    *list = json!(fingerprints);
                }
            }
        }
        return Some(ui);
    }
    None
}

pub(super) fn literal_value(key: &str, value: &Value) -> Option<Value> {
    match key {
        "need_buy" => super::share_price_flag(value).ok().map(Value::from),
        "wtf" => normalize_share_wtf(value),
        group if SHARE_GROUPS.contains(&group) => normalize_share_group(value),
        _ => Some(value.clone()),
    }
}

pub(super) fn resolved_evidence(
    planned: Option<&str>,
    fields: &Fields,
) -> Result<String, PublishError> {
    let mut saved: Value =
        serde_json::from_str(planned.ok_or_else(|| input("missing DD share evidence"))?)
            .map_err(|_| input("invalid DD share evidence"))?;
    let mut literal = Fields::new();
    for k in saved["fields"]
        .as_array()
        .ok_or_else(|| input("missing DD share literal fields"))?
    {
        let name = k
            .as_str()
            .ok_or_else(|| input("invalid DD share evidence field"))?;
        let value = fields
            .get(name)
            .and_then(|v| literal_value(name, v))
            .ok_or_else(|| input(&format!("missing DD share field {name}")))?;
        literal.insert(name.into(), value);
    }
    super::normalize_text_fields(&mut literal);
    saved["hash"] = json!(http::fingerprint(&Value::Object(literal)));
    let wire = Value::Object(fields.clone());
    let mut selections = Fields::new();
    for group in SHARE_GROUPS.into_iter().chain(["wtf", "retail_ui_config"]) {
        let projection = selection_projection(group, &wire)
            .ok_or_else(|| input(&format!("invalid DD {group} evidence")))?;
        selections.insert(group.into(), projection);
    }
    saved["selections"] = Value::Object(selections);
    Ok(saved.to_string())
}

pub(super) fn selection_diff(saved: &Value, actual: &Value) -> Vec<String> {
    saved
        .get("selections")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(group, expected)| {
            let matches = selection_projection(group, actual).is_some_and(|v| *expected == v);
            (!matches).then(|| group.clone())
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn backup() -> Value {
        json!({"sn":"b","game_type":10001,
            "known_addon":{"items":[{"addon_id":42,"detail_sn":"latest","name":"Raid"},{"id":"other","name":"Other"}]},
            "unknown_addon":{"items":["One",{"name":"Two"}]},"material":{"items":[{"name":"Icons","desc":""}]},"font":{"items":["A.ttf"]},
            "wtf":{"accounts":[{"name":"A","servers":[{"name":"S","items":["First","Twin"]}]},{"name":"B","servers":[{"name":"S","items":[{"name":"Twin"}]}]}]},
            "unknown_wa":{"items":[{"uid":"wa"},{"uid":"extra"}]},"known_wa":{"items":[{"uid":"shared"}]},
            "extra":{"wa_account_info":{"A":[{"uid":"wa","id":"Aura name"},{"uid":"shared","id":"Shared"}]}},
            "retail_ui_config":{"editMode":{"A":[{"name":"Solo"},{"name":"Raid"}]},"coolDown":{"A":[{"name":"M","spec_tag":"Mage"},{"name":"N","spec_tag":"Mage"}]}}
        })
    }
    fn form(current: Option<&Value>, backup: &Value, patch: Value) -> Result<Value, PublishError> {
        let current = current.and_then(Value::as_object);
        let mut fields=json!({"backup_sn":"b","title":"Title","desc":"Body","brief_desc":"Brief","display_imgs":["image"]}).as_object().unwrap().clone();
        if let Some(current) = current {
            fields.extend(current.clone());
        }
        fields.extend(patch.as_object().unwrap().clone());
        build_share_form(
            current,
            backup,
            patch.as_object().unwrap(),
            super::super::number(&backup["game_type"]).unwrap(),
            &mut fields,
        )?;
        Ok(Value::Object(fields))
    }

    #[test]
    fn swap_rebuilds_all_items_and_drops_old_layouts_and_wa() {
        let current = json!({"backup_sn":"old","material":{"items":[{"name":"Old"}],"inner_version":{"Old":4}},
            "known_addon":{"items":[],"inner_version":{"42":3}},"retail_ui_config":{"edit_mode":{"Old":[]}}});
        let out = form(Some(&current), &backup(), json!({"backup_sn":"b"})).unwrap();
        assert_eq!(
            out["material"],
            json!({"items":[{"name":"Icons","desc":""}],"inner_version":{"Icons":1}})
        );
        assert_eq!(
            out["known_addon"]["inner_version"],
            json!({"42":3,"other":1})
        );
        assert_eq!(out["wtf"]["accounts"].as_array().unwrap().len(), 2);
        assert_eq!(
            out["unknown_wa"],
            json!({"items":[],"inner_version":{"wa":1,"extra":1}})
        );
        assert!(out.get("retail_ui_config").is_none());
    }

    #[test]
    fn resolves_aliases_bound_hashes_account_scoped_wa_and_layout_defaults() {
        let b = backup();
        let role = hash_selector("wtf_", &["b", "A", "S", "1", "Twin"]);
        let layout = hash_selector("em_", &["b", "editMode", "A", "1"]);
        let patch = json!({"wtf_role_ids":[role],"known_addon_ids":["latest"],"known_addon_update_ids":["latest"],"unknown_addon_ids":[],
            "retail_ui_config":{"edit_mode_selectors":[layout,"A/Solo"],"default_edit_mode_selector":layout,
            "cool_down_selectors":["A/M"],"enable_dd_setup_wizard":true}});
        let out = form(None, &b, patch.clone()).unwrap();
        assert_eq!(
            out["wtf"]["accounts"],
            json!([{"name":"A","servers":[{"name":"S","items":["Twin"]}]}])
        );
        assert_eq!(
            out["unknown_wa"],
            json!({"items":[{"uid":"wa","id":"Aura name"}],"inner_version":{"wa":1,"extra":1}})
        );
        assert_eq!(out["known_wa"]["items"], json!([{"uid":"shared"}]));
        assert_eq!(
            out["known_addon"]["items"],
            json!([b["known_addon"]["items"][0]])
        );
        assert_eq!(
            out["known_addon"]["inner_version"],
            json!({"42":2,"other":1})
        );
        assert_eq!(out["unknown_addon"]["items"], json!([]));
        assert_eq!(
            out["retail_ui_config"]["edit_mode"]["A"],
            json!([{"name":"Raid","is_default":true},{"name":"Solo","is_default":false}])
        );
        assert_eq!(
            out["retail_ui_config"]["cool_down"]["A"][0]["spec_tag"],
            "Mage"
        );
        assert!(out.get("known_addon_update_ids").is_none());
        assert_eq!(out["scope"], "public");
        assert_eq!(out["with_associate"], false);
        let changed = form(Some(&out), &b, json!({"wtf_role_ids":["B/S/Twin"]})).unwrap();
        assert_eq!(changed["unknown_wa"]["items"], json!([]));
        assert_eq!(changed["unknown_addon"]["items"], json!([]));
        assert_eq!(changed["known_addon"], out["known_addon"]);
        let mut plan = patch.as_object().unwrap().clone();
        let selectors = take_selector_evidence(&mut plan);
        assert!(plan.is_empty());
        assert_eq!(
            selectors["retail_ui_config"]["edit_mode_selectors"][0],
            "A/Solo"
        );
        let evidence =
            resolved_evidence(Some(r#"{"fields":[]}"#), out.as_object().unwrap()).unwrap();
        let saved = serde_json::from_str(&evidence).unwrap();
        assert!(selection_diff(&saved, &out).is_empty());
        let mut wrong = out;
        wrong["known_addon"]["inner_version"]["42"] = json!(1);
        wrong["wtf"]["accounts"] = json!([]);
        wrong["retail_ui_config"] = Value::Null;
        assert_eq!(
            selection_diff(&saved, &wrong),
            ["known_addon", "retail_ui_config", "wtf"]
        );
    }

    #[test]
    fn rejects_ambiguous_missing_empty_or_unavailable_selections() {
        let mut b = backup();
        b["known_addon"]["items"][1]["name"] = json!("Raid");
        for patch in [
            json!({"known_addon_ids":["Raid"]}),
            json!({"known_addon_ids":["latest",42]}),
            json!({"material_names":["Missing"]}),
            json!({"wtf_role_ids":["Twin"]}),
            json!({"wtf_role_ids":["First","A/S/First"]}),
            json!({"unknown_wa_ids":["wa"]}),
            json!({"wtf_role_ids":["B/S/Twin"],"unknown_wa_ids":["wa"]}),
            json!({"retail_ui_config":{"cool_down_selectors":["A/M","A/N"]}}),
            json!({"retail_ui_config":{"edit_mode_selectors":["A/Absent"],"default_edit_mode_selector":"A/Absent"}}),
            json!({"known_addon_ids":[],"unknown_addon_ids":[],"material_names":[],"font_names":[],"wtf_role_ids":[]}),
        ] {
            assert!(form(None, &b, patch.clone()).is_err(), "{patch}");
        }
        let raw = json!({"font":{"items":["Explicit.ttf"]}});
        let out = form(None, &b, raw).unwrap();
        assert_eq!(
            out["font"],
            json!({"items":["Explicit.ttf"],"inner_version":{}})
        );
        assert_eq!(out["material"]["items"], json!([]));
    }

    #[test]
    fn offline_patch_validation_and_retail_game_scope() {
        for patch in [
            json!({"known_addon_ids":[1,"1"]}),
            json!({"unknown_addon_ids":[2]}),
            json!({"font_names":[" "]}),
            json!({"material_names":[],"material_update_names":["Icons"]}),
            json!({"font":{},"font_update_names":[]}),
            json!({"unknown_wa":{},"unknown_wa_ids":[]}),
            json!({"wtf":{},"wtf_role_ids":[]}),
            json!({"retail_ui_config":{"edit_mode_selectors":["1","2","3","4","5","6"],"default_edit_mode_selector":"1"}}),
            json!({"retail_ui_config":{"edit_mode_selectors":["1"]}}),
            json!({"retail_ui_config":{"default_edit_mode_selector":"1"}}),
            json!({"retail_ui_config":{"edit_mode_selectors":["1"],"default_edit_mode_selector":"2"}}),
        ] {
            assert!(
                validate_share_patch(patch.as_object().unwrap(), "10001").is_err(),
                "{patch}"
            );
        }
        let patch = json!({"retail_ui_config":{"cool_down_selectors":[]}});
        assert!(validate_share_patch(patch.as_object().unwrap(), "7").is_err());
        let mut b = backup();
        b["game_type"] = json!(7);
        let current = json!({"backup_sn":"b","retail_ui_config":{"edit_mode":{}}});
        assert!(
            form(Some(&current), &b, json!({"title":"Changed"}))
                .unwrap()
                .get("retail_ui_config")
                .is_none()
        );
    }
}
