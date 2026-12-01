//! DBD-driven graph traversal shared with the SQL catalog.

use crate::{
    Error, Result,
    db2::{Gap, Table},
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
pub struct Catalog(BTreeMap<String, Slot>);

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

    fn put(
        &mut self,
        name: &str,
        definition: Definition,
        load: Option<Box<Load>>,
        opened: Option<Arc<Table>>,
    ) -> Result<()> {
        definition.validate()?;
        let name = name.to_ascii_lowercase();
        if name.is_empty() || self.0.contains_key(&name) {
            return Err(Error::Invalid("duplicate or empty catalog table"));
        }
        self.0.insert(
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
        self.0
            .iter()
            .map(|(name, slot)| (name.as_str(), &slot.definition))
    }

    /// Load a registered table on demand, or return an explicit missing-data error.
    pub fn table(&self, name: &str) -> Result<Arc<Table>> {
        let slot = self
            .0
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
        self.0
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
        self.expand(table, query, depth, effective, None)
    }

    fn expand(
        &self,
        table: &str,
        query: &EntityQuery,
        depth: u8,
        effective: bool,
        extra: Option<Hop>,
    ) -> Result<Expansion> {
        if !(1..=2).contains(&depth) {
            return Err(Error::Invalid("graph depth"));
        }
        let name = table.to_ascii_lowercase();
        let table = self.table(&name)?;
        let matches = match query {
            EntityQuery::Id(id) => table
                .row(*id, effective)?
                .into_iter()
                .map(|row| (*id, row))
                .collect(),
            EntityQuery::Search(text) => table.search(text, MAX_MATCHES + 1, effective)?,
        };
        let mut truncated = matches.len() > MAX_MATCHES;
        let mut entities = Vec::new();
        let mut budget = MAX_NODES;
        let mut active = BTreeSet::new();
        let mut traversal = Traversal {
            catalog: self,
            effective,
            budget: &mut budget,
            active: &mut active,
            truncated: &mut truncated,
            extra: extra.as_ref().map(|hop| (name.as_str(), hop)),
        };
        for (id, fields) in matches.into_iter().take(MAX_MATCHES) {
            if *traversal.budget == 0 {
                *traversal.truncated = true;
                break;
            }
            entities.push(traversal.node(&name, id, fields, depth, &table.metadata().gaps)?);
        }
        Ok(Expansion {
            entities,
            available_hops: traversal.hops(&name),
            truncated,
            gaps: table.metadata().gaps.clone(),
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
        self.expand(table, query, depth, effective, extra)
    }
}

fn identity_field(definition: &Definition) -> Option<String> {
    Some(definition.fields[definition.identity()?].name.clone())
}

const MAX_MATCHES: usize = 32;
const MAX_NODES: usize = 512;

struct Traversal<'a> {
    catalog: &'a Catalog,
    effective: bool,
    budget: &'a mut usize,
    active: &'a mut BTreeSet<(String, u64)>,
    truncated: &'a mut bool,
    extra: Option<(&'a str, &'a Hop)>,
}

impl Traversal<'_> {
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
    fn node(
        &mut self,
        name: &str,
        id: u64,
        fields: Fields,
        remaining: u8,
        gaps: &[Gap],
    ) -> Result<Entity> {
        *self.budget -= 1;
        let available_hops = self.hops(name);
        let mut links = Vec::new();
        let key = (name.to_owned(), id);
        if remaining > 0 && self.active.insert(key.clone()) {
            for hop in &available_hops {
                if *self.budget == 0 {
                    *self.truncated = true;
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
                    gaps: Vec::new(),
                };
                match self.catalog.table(&hop.table) {
                    Err(Error::Missing(problem)) => linked.unavailable = Some(problem),
                    Err(error) => return Err(error),
                    Ok(target) => {
                        linked.gaps = target.metadata().gaps.clone();
                        let Some(remote_index) = target.definition().column(&hop.remote_field)
                        else {
                            linked.unavailable =
                                Some(format!("missing column {}", hop.remote_field));
                            links.push(linked);
                            continue;
                        };
                        let mut seen = BTreeSet::new();
                        *self.truncated |= values.len() > MAX_MATCHES;
                        for value in values.into_iter().take(MAX_MATCHES) {
                            if value.as_u64() == Some(0) {
                                continue;
                            }
                            let point = Some(remote_index) == target.definition().identity();
                            let rows = if point {
                                if let Some(id) = value.as_u64() {
                                    target
                                        .row(id, self.effective)?
                                        .into_iter()
                                        .map(|row| (id, row))
                                        .collect()
                                } else {
                                    Vec::new()
                                }
                            } else {
                                target.foreign_key(
                                    &hop.remote_field,
                                    value,
                                    MAX_MATCHES + 1,
                                    self.effective,
                                )?
                            };
                            *self.truncated |= rows.len() > MAX_MATCHES;
                            for (id, row) in rows.into_iter().take(MAX_MATCHES) {
                                if *self.budget == 0 {
                                    *self.truncated = true;
                                    break;
                                }
                                if seen.insert(id) {
                                    linked.entities.push(self.node(
                                        &hop.table,
                                        id,
                                        row,
                                        remaining - 1,
                                        &linked.gaps,
                                    )?);
                                }
                            }
                        }
                    }
                }
                links.push(linked);
            }
            self.active.remove(&key);
        }
        Ok(Entity {
            table: name.into(),
            id,
            fields,
            available_hops,
            links,
            gaps: gaps.to_vec(),
        })
    }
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
    pub entities: Vec<Entity>,
    pub unavailable: Option<String>,
    pub gaps: Vec<Gap>,
}

/// One linked row, its outgoing and incoming edges, and coverage.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entity {
    pub table: String,
    pub id: u64,
    pub fields: Fields,
    pub available_hops: Vec<Hop>,
    pub links: Vec<Link>,
    pub gaps: Vec<Gap>,
}

/// Result of one graph traversal.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Expansion {
    pub entities: Vec<Entity>,
    pub available_hops: Vec<Hop>,
    pub truncated: bool,
    pub gaps: Vec<Gap>,
}
