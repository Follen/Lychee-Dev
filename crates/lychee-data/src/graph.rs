//! DBD-driven graph traversal shared with the SQL catalog.

use crate::{
    Error, Result,
    db2::{Gap, GapSummary, RowKey, Table},
    dbd::Definition,
    hotfix::Fields,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

type Load = dyn Fn() -> Result<Table> + Send + Sync;

struct Slot {
    definition: Definition,
    load: Option<Box<Load>>,
    opened: Mutex<Option<Arc<Table>>>,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot")
            .field("definition", &self.definition)
            .finish_non_exhaustive()
    }
}

/// Case-insensitive table registry. DBD metadata can be registered before file I/O.
#[derive(Debug, Default)]
pub struct Catalog {
    slots: BTreeMap<String, Slot>,
    table_names: BTreeSet<String>,
}

impl Catalog {
    /// Register already opened immutable data.
    pub fn insert(&mut self, name: &str, table: Table) -> Result<()> {
        let definition = table.definition().clone();
        self.put(name, definition, None, Some(Arc::new(table)))
    }

    /// Register a schema and read its data only when execution asks for the table.
    pub fn register(
        &mut self,
        name: &str,
        definition: Definition,
        load: impl Fn() -> Result<Table> + Send + Sync + 'static,
    ) -> Result<()> {
        self.put(name, definition, Some(Box::new(load)), None)
    }

    /// Register graph metadata for a table with no available data source.
    pub fn register_definition(&mut self, name: &str, definition: Definition) -> Result<()> {
        self.put(name, definition, None, None)
    }

    /// Register a known table name for `meta.tables` discovery without loading its schema or data.
    pub fn register_table_name(&mut self, name: &str) {
        let lower = name.trim().to_ascii_lowercase();
        if !lower.is_empty() {
            self.table_names.insert(lower);
        }
    }

    /// Sorted list of every registered or discovered table name for `meta.tables`.
    pub fn table_names(&self) -> Vec<String> {
        self.slots
            .keys()
            .chain(self.table_names.iter())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn put(
        &mut self,
        name: &str,
        definition: Definition,
        load: Option<Box<Load>>,
        opened: Option<Arc<Table>>,
    ) -> Result<()> {
        definition.validate()?;
        let name = name.to_ascii_lowercase();
        if name.is_empty() || self.slots.contains_key(&name) {
            return Err(Error::Invalid("duplicate or empty catalog table"));
        }
        self.slots.insert(
            name,
            Slot {
                definition,
                load,
                opened: Mutex::new(opened),
            },
        );
        Ok(())
    }

    /// List registered tables and definitions, including metadata-only tables.
    pub fn definitions(&self) -> impl Iterator<Item = (&str, &Definition)> {
        self.slots
            .iter()
            .map(|(name, slot)| (name.as_str(), &slot.definition))
    }

    /// Load a registered table on demand, or return an explicit missing-data error.
    pub fn table(&self, name: &str) -> Result<Arc<Table>> {
        let slot = self
            .slots
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| Error::Missing(format!("table {name}")))?;
        let mut opened = slot
            .opened
            .lock()
            .map_err(|_| Error::Invalid("catalog table lock"))?;
        if let Some(table) = &*opened {
            return Ok(Arc::clone(table));
        }
        let load = slot
            .load
            .as_ref()
            .ok_or_else(|| Error::Missing(format!("data for table {name}")))?;
        let table = load()?;
        if table.definition() != &slot.definition {
            return Err(Error::Invalid("registered DBD changed during load"));
        }
        let table = Arc::new(table);
        *opened = Some(Arc::clone(&table));
        Ok(table)
    }

    /// Resolve a schema without loading its binary data.
    pub fn definition(&self, name: &str) -> Option<&Definition> {
        self.slots
            .get(&name.to_ascii_lowercase())
            .map(|slot| &slot.definition)
    }

    /// Expand matching rows over named DBD edges, with a hard depth and fanout bound.
    pub fn expand_entity(
        &self,
        table: &str,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
    ) -> Result<Expansion> {
        self.expand_entity_with_options(table, query, depth, effective, &ExpandOptions::default())
    }

    /// Expand matching rows over named DBD edges with optional column projection,
    /// target table/direction filters, and opt-in full gap details.
    pub fn expand_entity_with_options(
        &self,
        table: &str,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
        options: &ExpandOptions,
    ) -> Result<Expansion> {
        self.expand(table, query, depth, effective, None, options)
    }

    fn expand(
        &self,
        table: &str,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
        extra: Option<Hop>,
        options: &ExpandOptions,
    ) -> Result<Expansion> {
        if !(1..=3).contains(&depth) {
            return Err(Error::Invalid("graph depth"));
        }
        let name = table.to_ascii_lowercase();
        let table = self.table(&name)?;
        let matches = match query {
            EntityQuery::Id(id) => table.rows_by_id(*id, MAX_MATCHES + 1, effective)?,
            EntityQuery::Search(text) => table.search_rows(text, MAX_MATCHES + 1, effective)?,
        };
        let mut truncated = matches.len() > MAX_MATCHES;
        let mut truncated_reasons = BTreeSet::new();
        if truncated {
            truncated_reasons.insert(format!("root match limit {MAX_MATCHES} reached"));
        }
        let roots: Vec<_> = matches.into_iter().take(MAX_MATCHES).collect();
        let mut entities = Vec::new();
        let mut budget = MAX_NODES;
        let mut ancestors = BTreeSet::new();
        let mut expanded_depth = BTreeMap::new();
        let mut reported_unavailable = BTreeSet::new();
        let include_tables = options.include_tables.as_ref().map(|tables| {
            tables
                .iter()
                .map(|t| t.to_ascii_lowercase())
                .collect::<BTreeSet<_>>()
        });
        let columns = options
            .columns
            .as_ref()
            .map(|cols| cols.iter().map(|s| ColumnSpec::new(s)).collect::<Vec<_>>());
        let mut traversal = Traversal {
            catalog: self,
            effective,
            budget: &mut budget,
            ancestors: &mut ancestors,
            expanded_depth: &mut expanded_depth,
            reported_unavailable: &mut reported_unavailable,
            truncated: &mut truncated,
            truncated_reasons: &mut truncated_reasons,
            extra: extra.as_ref().map(|hop| (name.as_str(), hop)),
            include_tables: include_tables.as_ref(),
            columns,
            direction: options.direction.clone(),
            include_gaps: options.include_gaps,
        };
        let root_gaps = if options.include_gaps {
            table.metadata().gaps.clone()
        } else {
            Vec::new()
        };
        for (id, fields) in roots {
            if *traversal.budget == 0 {
                traversal.mark_truncated(format!("node budget limit {MAX_NODES} reached"));
                break;
            }
            entities.push(traversal.node(&name, id, fields, depth, &root_gaps)?);
        }
        let available_hops = traversal
            .hops(&name)
            .into_iter()
            .filter(|hop| traversal.allows_hop(hop))
            .collect();
        let unmatched_columns = traversal
            .columns
            .into_iter()
            .flatten()
            .filter(|c| !c.matched)
            .map(|c| c.raw.to_owned())
            .collect();
        let truncated_reason = (!truncated_reasons.is_empty())
            .then(|| truncated_reasons.into_iter().collect::<Vec<_>>().join("; "));
        Ok(Expansion {
            unmatched_columns,
            entities,
            available_hops,
            truncated,
            truncated_reason,
            gap_summary: table.metadata().gap_summary.clone(),
            gaps: root_gaps,
        })
    }

    /// All outgoing and incoming relations known for one table.
    pub fn hops(&self, table: &str) -> Vec<Hop> {
        let mut hops = Vec::new();
        let target_definition = self.definition(table);
        for (source, definition) in self.definitions() {
            for field in &definition.fields {
                let Some(key) = &field.foreign_key else {
                    continue;
                };
                if source.eq_ignore_ascii_case(table) {
                    hops.push(Hop {
                        direction: Direction::Outgoing,
                        table: key.table.to_ascii_lowercase(),
                        field: field.name.clone(),
                        remote_field: key.column.clone(),
                    });
                }
                if key.table.eq_ignore_ascii_case(table) {
                    let field_name = target_definition
                        .and_then(|def| def.column(&key.column).map(|i| &def.fields[i].name))
                        .unwrap_or(&key.column);
                    hops.push(Hop {
                        direction: Direction::Incoming,
                        table: source.to_owned(),
                        field: field_name.clone(),
                        remote_field: field.name.clone(),
                    });
                }
            }
        }
        hops
    }

    /// Expand a common WoW entity using the same DBD graph.
    pub fn view(
        &self,
        view: View,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
    ) -> Result<Expansion> {
        self.view_with_options(view, query, depth, effective, &ExpandOptions::default())
    }

    /// Expand a common WoW entity using the same DBD graph with filtering and projection options.
    pub fn view_with_options(
        &self,
        view: View,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
        options: &ExpandOptions,
    ) -> Result<Expansion> {
        let tables: &[&str] = match view {
            View::Spell => &["SpellName", "Spell"],
            View::Item => &["ItemSparse", "Item"],
            View::Creature => &["Creature", "CreatureDisplayInfo"],
            View::Encounter => &["JournalEncounter"],
            View::Decor => &["HouseDecor"],
        };
        let table = tables
            .iter()
            .copied()
            .find(|name| self.definition(name).is_some())
            .unwrap_or(tables[0]);
        // These pairs have shared entity identities across their localized and base tables.
        let sibling = match view {
            View::Spell if table == "SpellName" => Some("Spell"),
            View::Item if table == "ItemSparse" => Some("Item"),
            _ => None,
        };
        let extra = sibling.and_then(|sibling| {
            Some(Hop {
                direction: Direction::Outgoing,
                table: sibling.to_ascii_lowercase(),
                field: identity_field(self.definition(table)?)?,
                remote_field: identity_field(self.definition(sibling)?)?,
            })
        });
        self.expand(table, query, depth, effective, extra, options)
    }
}

fn identity_field(definition: &Definition) -> Option<String> {
    Some(definition.fields[definition.identity()?].name.clone())
}

const MAX_MATCHES: usize = 32;
const MAX_NODES: usize = 512;

struct ColumnSpec<'a> {
    raw: &'a str,
    table: Option<&'a str>,
    column: &'a str,
    matched: bool,
}

impl<'a> ColumnSpec<'a> {
    fn new(raw: &'a str) -> Self {
        let (table, column) = match raw.trim().split_once('.') {
            Some((table, column)) => (Some(table.trim()), column.trim()),
            None => (None, raw.trim()),
        };
        Self {
            raw,
            table,
            column,
            matched: false,
        }
    }
}

struct Traversal<'a> {
    catalog: &'a Catalog,
    effective: bool,
    budget: &'a mut usize,
    ancestors: &'a mut BTreeSet<(String, RowKey)>,
    expanded_depth: &'a mut BTreeMap<(String, RowKey), u8>,
    reported_unavailable: &'a mut BTreeSet<(String, String)>,
    truncated: &'a mut bool,
    truncated_reasons: &'a mut BTreeSet<String>,
    extra: Option<(&'a str, &'a Hop)>,
    include_tables: Option<&'a BTreeSet<String>>,
    columns: Option<Vec<ColumnSpec<'a>>>,
    direction: Option<Direction>,
    include_gaps: bool,
}

impl Traversal<'_> {
    fn mark_truncated(&mut self, reason: String) {
        *self.truncated = true;
        self.truncated_reasons.insert(reason);
    }

    fn hops(&self, name: &str) -> Vec<Hop> {
        let mut hops = self.catalog.hops(name);
        if let Some((table, hop)) = self.extra
            && name == table
            && !hops.contains(hop)
        {
            hops.push(hop.clone());
        }
        hops
    }

    fn allows_hop(&self, hop: &Hop) -> bool {
        if let Some(direction) = &self.direction
            && &hop.direction != direction
        {
            return false;
        }
        if let Some(tables) = self.include_tables
            && !tables.contains(&hop.table)
        {
            return false;
        }
        true
    }

    fn project_fields(&mut self, table: &str, fields: Fields) -> Fields {
        let Some(columns) = self.columns.as_deref_mut() else {
            return fields;
        };
        fields
            .into_iter()
            .filter(|(name, _)| {
                let mut keep = false;
                for spec in columns.iter_mut() {
                    if spec.column.eq_ignore_ascii_case(name)
                        && spec.table.is_none_or(|t| t.eq_ignore_ascii_case(table))
                    {
                        spec.matched = true;
                        keep = true;
                    }
                }
                keep
            })
            .collect()
    }

    fn node(
        &mut self,
        name: &str,
        key: RowKey,
        fields: Fields,
        remaining: u8,
        gaps: &[Gap],
    ) -> Result<Entity> {
        *self.budget -= 1;
        let id = u64::from(key);
        let node_key = (name.to_owned(), key);
        // A ref-only entity carries only the public ID, which cannot identify an unkeyed row.
        if let RowKey::Id(_) = key {
            if self
                .expanded_depth
                .get(&node_key)
                .is_some_and(|&depth| depth >= remaining)
            {
                return Ok(Entity {
                    table: name.into(),
                    id,
                    fields: Fields::new(),
                    available_hops: Vec::new(),
                    links: Vec::new(),
                    ref_only: true,
                    gap_summary: GapSummary::default(),
                    gaps: Vec::new(),
                });
            }
            self.expanded_depth.insert(node_key.clone(), remaining);
        }
        let mut links = Vec::new();
        if remaining > 0 {
            let hops = self.hops(name);
            let source_definition = self.catalog.definition(name);
            let inserted_ancestor = self.ancestors.insert(node_key.clone());
            for hop in &hops {
                if !self.allows_hop(hop) {
                    continue;
                }
                if *self.budget == 0 {
                    self.mark_truncated(format!("node budget limit {MAX_NODES} reached"));
                    break;
                }
                let Some(value) = fields.get(&hop.field).filter(|v| !v.is_null()) else {
                    continue;
                };
                let values: Vec<_> = value
                    .as_array()
                    .map_or_else(|| vec![value], |a| a.iter().collect());
                let mut linked = Link {
                    hop: hop.clone(),
                    entities: Vec::new(),
                    unavailable: None,
                    gap_summary: GapSummary::default(),
                    gaps: Vec::new(),
                };
                match self.catalog.table(&hop.table) {
                    Err(Error::Missing(problem)) => {
                        if self
                            .reported_unavailable
                            .insert((hop.table.clone(), problem.clone()))
                        {
                            linked.unavailable = Some(problem);
                        }
                    }
                    Err(error) => return Err(error),
                    Ok(target) => {
                        linked.gap_summary = target.metadata().gap_summary.clone();
                        if self.include_gaps {
                            linked.gaps = target.metadata().gaps.clone();
                        }
                        let Some(remote_index) = target.definition().column(&hop.remote_field)
                        else {
                            let problem = format!("missing column {}", hop.remote_field);
                            if self
                                .reported_unavailable
                                .insert((hop.table.clone(), problem.clone()))
                            {
                                linked.unavailable = Some(problem);
                            }
                            if linked.unavailable.is_some() || !linked.gap_summary.is_empty() {
                                links.push(linked);
                            }
                            continue;
                        };
                        let source_is_identity = source_definition
                            .is_some_and(|def| def.column(&hop.field) == def.identity());
                        let remote = &target.definition().fields[remote_index];
                        let mut link_seen = BTreeSet::new();
                        if values.len() > MAX_MATCHES {
                            self.mark_truncated(format!(
                                "max links per hop ({MAX_MATCHES}) reached"
                            ));
                        }
                        'values: for value in values.into_iter().take(MAX_MATCHES) {
                            let rows = if remote.identity {
                                let number = value
                                    .as_u64()
                                    .map(i128::from)
                                    .or_else(|| value.as_i64().map(i128::from));
                                if let Some(target_id) = number.and_then(|n| remote.record_id(n)) {
                                    target.rows_by_id(target_id, MAX_MATCHES + 1, self.effective)?
                                } else {
                                    Vec::new()
                                }
                            } else {
                                if value.as_u64() == Some(0)
                                    && !(hop.direction == Direction::Incoming && source_is_identity)
                                {
                                    continue;
                                }
                                target.foreign_key_rows(
                                    &hop.remote_field,
                                    value,
                                    MAX_MATCHES + 1,
                                    self.effective,
                                )?
                            };
                            if rows.len() > MAX_MATCHES {
                                self.mark_truncated(format!(
                                    "max links per hop ({MAX_MATCHES}) reached"
                                ));
                            }
                            for (child_id, row) in rows {
                                if *self.budget == 0 {
                                    self.mark_truncated(format!(
                                        "node budget limit {MAX_NODES} reached"
                                    ));
                                    break 'values;
                                }
                                let child_key = (hop.table.clone(), child_id);
                                if self.ancestors.contains(&child_key)
                                    || !link_seen.insert(child_id)
                                {
                                    continue;
                                }
                                if linked.entities.len() == MAX_MATCHES {
                                    self.mark_truncated(format!(
                                        "max links per hop ({MAX_MATCHES}) reached"
                                    ));
                                    break 'values;
                                }
                                linked.entities.push(self.node(
                                    &hop.table,
                                    child_id,
                                    row,
                                    remaining - 1,
                                    &linked.gaps,
                                )?);
                            }
                        }
                    }
                }
                if !linked.entities.is_empty()
                    || linked.unavailable.is_some()
                    || !linked.gap_summary.is_empty()
                {
                    links.push(linked);
                }
            }
            if inserted_ancestor {
                self.ancestors.remove(&node_key);
            }
        }
        Ok(Entity {
            table: name.into(),
            id,
            fields: self.project_fields(name, fields),
            available_hops: Vec::new(),
            links,
            ref_only: false,
            gap_summary: GapSummary::default(),
            gaps: if self.include_gaps {
                gaps.to_vec()
            } else {
                Vec::new()
            },
        })
    }
}

/// Filtering, column projection, and gap detail options for graph traversal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExpandOptions {
    /// Case-insensitive column names to retain on emitted entities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<String>>,
    /// Optional case-insensitive allowlist of target tables to traverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_tables: Option<Vec<String>>,
    /// Optional hop direction filter (`Outgoing` or `Incoming`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    /// Include full per-section encrypted gap details instead of only compact summaries.
    #[serde(default)]
    pub include_gaps: bool,
}

/// Select an entity by numeric ID or case-insensitive name search.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntityQuery {
    Id(u64),
    Search(String),
}

/// Built-in traversal entry points.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Spell,
    Item,
    Creature,
    Encounter,
    Decor,
}

/// How the foreign key connects the root and related tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Outgoing,
    Incoming,
}

/// One navigable edge in the graph, including both column names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Hop {
    pub direction: Direction,
    pub table: String,
    pub field: String,
    pub remote_field: String,
}

/// Resolved entities or an explicit missing target for a hop.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Link {
    pub hop: Hop,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

/// One linked row, its outgoing and incoming edges, and coverage.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entity {
    pub table: String,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Fields::is_empty")]
    pub fields: Fields,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_hops: Vec<Hop>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ref_only: bool,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

/// Result of one graph traversal.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Expansion {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmatched_columns: Vec<String>,
    pub entities: Vec<Entity>,
    pub available_hops: Vec<Hop>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}
