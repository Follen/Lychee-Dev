//! DBD-driven graph traversal shared with the SQL catalog.

use crate::{
    Error, Result,
    db2::{Gap, GapSummary, RowKey, Scan, Table},
    dbd::{Definition, Kind},
    hotfix::Fields,
};
use arrow::{
    array::{ArrayRef, AsArray},
    datatypes::{Float64Type, Int64Type, UInt64Type},
};
use datafusion_execution::memory_pool::{MemoryConsumer, MemoryPool, UnboundedMemoryPool};
use rayon::iter::Either;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
struct ColumnIndex {
    used: AtomicBool,
    index: OnceLock<Option<ReverseIndex>>,
}

type Load = dyn Fn() -> Result<Table> + Send + Sync;

struct Slot {
    name: String,
    number: usize,
    definition: Definition,
    load: Option<Box<Load>>,
    opened: OnceLock<Arc<Table>>,
    loading: Mutex<()>,
    reverse_indexes: OnceLock<Vec<[ColumnIndex; 2]>>,
}

#[derive(Clone)]
enum IndexedRow {
    Id(u64),
    Unkeyed(usize, Arc<Fields>),
}

impl IndexedRow {
    fn key(&self) -> RowKey {
        match self {
            Self::Id(id) => RowKey::Id(*id),
            Self::Unkeyed(ordinal, _) => RowKey::Unkeyed(*ordinal),
        }
    }
}

enum ReverseIndex {
    Int(HashMap<i64, Vec<IndexedRow>>),
    Uint(HashMap<u64, Vec<IndexedRow>>),
    Float(HashMap<u64, Vec<IndexedRow>>),
    Str(HashMap<Box<str>, Vec<IndexedRow>>),
}

impl ReverseIndex {
    fn new(kind: Kind) -> Self {
        match kind {
            Kind::Int => Self::Int(HashMap::new()),
            Kind::Uint => Self::Uint(HashMap::new()),
            Kind::Float => Self::Float(HashMap::new()),
            Kind::String | Kind::Locstring => Self::Str(HashMap::new()),
        }
    }

    fn build(table: &Table, column: usize, effective: bool) -> Result<Self> {
        let definition = table.definition();
        let identity = definition.identity();
        let field = &definition.fields[column];
        let scan = Scan {
            projection: Some(std::iter::once(column).chain(identity).collect()),
            ..Default::default()
        };
        // The zero group comes first. Its unkeyed rows are addressable only by physical ordinal.
        let mut zero_rows =
            table
                .rows_by_id(0, usize::MAX, effective)?
                .into_iter()
                .map(|(key, row)| match key {
                    RowKey::Id(id) => IndexedRow::Id(id),
                    RowKey::Unkeyed(ordinal) => IndexedRow::Unkeyed(ordinal, Arc::new(row)),
                });
        let mut implicit_ids = None;
        let mut index = Self::new(field.kind);
        let pool: Arc<dyn MemoryPool> = Arc::new(UnboundedMemoryPool::default());
        let budget = MemoryConsumer::new("graph foreign keys").register(&pool);
        // Bound temporary Arrow buffers even for wide array columns.
        let batch_size = (8192 / field.elements.unwrap_or(1)).max(1);
        table.batches(&scan, &[], effective, batch_size, &budget, |batch, _| {
            let mut rows: Vec<_> = zero_rows.by_ref().take(batch.num_rows()).collect();
            let start = rows.len();
            if start < batch.num_rows() {
                match identity.map(|i| &definition.fields[i]) {
                    Some(id) if id.kind == Kind::Uint => {
                        let ids = batch.column(1).as_primitive::<UInt64Type>().values();
                        rows.extend(ids[start..].iter().copied().map(IndexedRow::Id));
                    }
                    Some(id) => {
                        let ids = batch.column(1).as_primitive::<Int64Type>().values();
                        for &value in &ids[start..] {
                            let raw = id
                                .record_id(i128::from(value))
                                .ok_or(Error::Invalid("signed DB2 ID"))?;
                            rows.push(IndexedRow::Id(raw));
                        }
                    }
                    None => {
                        let ids = implicit_ids
                            .get_or_insert_with(|| table.nonzero_record_ids(effective).into_iter());
                        rows.extend(
                            ids.by_ref()
                                .take(batch.num_rows() - start)
                                .map(IndexedRow::Id),
                        );
                    }
                }
            }
            let values = batch.column(0);
            if field.elements.is_some() {
                let lists = values.as_list::<i32>();
                let elements =
                    rows.iter()
                        .zip(lists.value_offsets().windows(2))
                        .flat_map(|(row, offsets)| {
                            std::iter::repeat_n(row, (offsets[1] - offsets[0]) as usize)
                        });
                index.add_values(elements, lists.values());
            } else {
                index.add_values(rows.iter(), values);
            }
            Ok(())
        })?;
        Ok(index)
    }

    fn push_row(matches: &mut Vec<IndexedRow>, row: &IndexedRow) {
        if matches.len() <= MAX_MATCHES && matches.last().is_none_or(|last| last.key() != row.key())
        {
            matches.push(row.clone());
        }
    }

    fn normalize_float_bits(v: f64) -> Option<u64> {
        if !v.is_finite() {
            return None;
        }
        Some(if v == 0.0 {
            0.0f64.to_bits()
        } else {
            v.to_bits()
        })
    }

    fn add_values<'a>(&mut self, rows: impl Iterator<Item = &'a IndexedRow>, values: &ArrayRef) {
        fn add<'a, K: Eq + std::hash::Hash>(
            map: &mut HashMap<K, Vec<IndexedRow>>,
            rows: impl Iterator<Item = &'a IndexedRow>,
            keys: impl Iterator<Item = Option<K>>,
        ) {
            for (row, key) in rows.zip(keys) {
                if let Some(key) = key {
                    ReverseIndex::push_row(map.entry(key).or_default(), row);
                }
            }
        }
        match self {
            Self::Int(map) => add(map, rows, values.as_primitive::<Int64Type>().iter()),
            Self::Uint(map) => add(map, rows, values.as_primitive::<UInt64Type>().iter()),
            Self::Float(map) => add(
                map,
                rows,
                values
                    .as_primitive::<Float64Type>()
                    .iter()
                    .map(|v| v.and_then(Self::normalize_float_bits)),
            ),
            Self::Str(map) => {
                for (row, val) in rows.zip(values.as_string::<i32>().iter()) {
                    if let Some(s) = val {
                        if let Some(matches) = map.get_mut(s) {
                            Self::push_row(matches, row);
                        } else {
                            map.insert(Box::from(s), vec![row.clone()]);
                        }
                    }
                }
            }
        }
    }

    fn rows(
        &self,
        table: &Table,
        value: &Value,
        effective: bool,
        cache: &RowCache,
        slot: &Slot,
    ) -> Result<GraphRows> {
        let slice = match self {
            Self::Int(map) => value.as_i64().and_then(|v| map.get(&v)),
            Self::Uint(map) => value.as_u64().and_then(|v| map.get(&v)),
            Self::Float(map) => value
                .as_f64()
                .and_then(Self::normalize_float_bits)
                .and_then(|bits| map.get(&bits)),
            Self::Str(map) => value.as_str().and_then(|s| map.get(s)),
        };
        let matches = slice.map(Vec::as_slice).unwrap_or_default();
        let mut rows = Vec::with_capacity(matches.len());
        for row in matches {
            let fields = match row {
                IndexedRow::Id(id) => cache
                    .read(slot, table, *id, effective)?
                    .ok_or(Error::Invalid("indexed DB2 row"))?,
                IndexedRow::Unkeyed(_, fields) => {
                    EntityRow::new(&slot.name, 0, fields.as_ref().clone())
                }
            };
            rows.push((row.key(), fields));
        }
        Ok(rows)
    }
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
    slots: BTreeMap<String, Arc<Slot>>,
    table_names: BTreeSet<String>,
    hops_by_source: HashMap<String, Vec<PlannedHop>>,
    rows: RowCache,
}

type GraphRows = Vec<(RowKey, Arc<EntityRow>)>;

#[derive(Debug, Default)]
struct RowCache(Mutex<Vec<Option<CachedRow>>>);

#[derive(Debug)]
struct CachedRow {
    slot: usize,
    effective: bool,
    row: Arc<EntityRow>,
}

impl RowCache {
    fn read(
        &self,
        slot: &Slot,
        table: &Table,
        id: u64,
        effective: bool,
    ) -> Result<Option<Arc<EntityRow>>> {
        const SLOTS: usize = 256;
        let bucket = ((id ^ (id >> 32)) as usize)
            .wrapping_add(slot.number.wrapping_mul(97))
            .wrapping_add(usize::from(effective) * 53)
            % SLOTS;
        let cached = self
            .0
            .lock()
            .map_err(|_| Error::Invalid("graph row cache"))?;
        if let Some(Some(hit)) = cached.get(bucket)
            && hit.slot == slot.number
            && hit.effective == effective
            && hit.row.id == id
        {
            return Ok(Some(Arc::clone(&hit.row)));
        }
        drop(cached);
        let Some(fields) = table.row(id, effective)? else {
            return Ok(None);
        };
        // Restrict admission to small scalar rows so wide arrays and long text
        // cannot pin arbitrarily large decoded payloads in the catalog.
        let small = fields.len() <= 32
            && fields.iter().all(|(key, value)| {
                key.len() <= 128
                    && match value {
                        Value::String(s) => s.len() <= 256,
                        Value::Array(_) | Value::Object(_) => false,
                        _ => true,
                    }
            });
        let row = EntityRow::new(&slot.name, id, fields);
        if small {
            let mut cached = self
                .0
                .lock()
                .map_err(|_| Error::Invalid("graph row cache"))?;
            if cached.is_empty() {
                cached.resize_with(SLOTS, || None);
            }
            cached[bucket] = Some(CachedRow {
                slot: slot.number,
                effective,
                row: Arc::clone(&row),
            });
        }
        Ok(Some(row))
    }

    fn by_id(&self, slot: &Slot, table: &Table, id: u64, effective: bool) -> Result<GraphRows> {
        if id == 0 {
            return Ok(slot.wrap_rows(table.rows_by_id(id, MAX_MATCHES + 1, effective)?));
        }
        Ok(self
            .read(slot, table, id, effective)?
            .into_iter()
            .map(|row| (RowKey::Id(id), row))
            .collect())
    }
}

impl Slot {
    fn wrap_rows(&self, rows: Vec<(RowKey, Fields)>) -> GraphRows {
        rows.into_iter()
            .map(|(key, fields)| (key, EntityRow::new(&self.name, u64::from(key), fields)))
            .collect()
    }
}

#[derive(Debug)]
struct PlannedHop {
    hop: Arc<Hop>,
    target: OnceLock<(Arc<Slot>, Option<usize>)>,
    source_identity: bool,
}

impl PlannedHop {
    fn resolve(&self, catalog: &Catalog) -> Result<(&Slot, Option<usize>)> {
        let resolved = if let Some(resolved) = self.target.get() {
            resolved
        } else {
            let slot = catalog
                .slots
                .get(&self.hop.table)
                .ok_or_else(|| Error::Missing(format!("table {}", self.hop.table)))?;
            self.target.get_or_init(|| {
                (
                    Arc::clone(slot),
                    slot.definition.column(&self.hop.remote_field),
                )
            })
        };
        Ok((&resolved.0, resolved.1))
    }

    fn insert(edges: &mut Vec<Self>, source: &str, hop: Hop, source_identity: bool) {
        // Definitions can arrive in any order. Preserve the catalog's ordering
        // by originating definition, then by declaration order within it.
        let origin_name = if hop.direction == Direction::Outgoing {
            source
        } else {
            &hop.table
        };
        let at = edges.partition_point(|e| {
            let name = if e.hop.direction == Direction::Outgoing {
                source
            } else {
                &e.hop.table
            };
            name <= origin_name
        });
        edges.insert(
            at,
            Self {
                hop: Arc::new(hop),
                source_identity,
                target: OnceLock::new(),
            },
        );
    }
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
            name.clone(),
            Arc::new(Slot {
                name: name.clone(),
                number: self.slots.len(),
                definition,
                load,
                opened: opened.map_or_else(OnceLock::new, OnceLock::from),
                loading: Mutex::new(()),
                reverse_indexes: OnceLock::new(),
            }),
        );
        let definition = &self.slots[&name].definition;
        // Incoming edges can be registered before their destination's column spelling is known.
        if let Some(sources) = self.hops_by_source.get_mut(&name) {
            for edge in sources {
                if let Some(i) = definition.column(&edge.hop.field) {
                    Arc::make_mut(&mut edge.hop)
                        .field
                        .clone_from(&definition.fields[i].name);
                    edge.source_identity = definition.fields[i].identity;
                }
            }
        }
        for field in &definition.fields {
            let Some(key) = &field.foreign_key else {
                continue;
            };
            let target = key.table.to_ascii_lowercase();
            PlannedHop::insert(
                self.hops_by_source.entry(name.clone()).or_default(),
                &name,
                Hop {
                    direction: Direction::Outgoing,
                    table: target.clone(),
                    field: field.name.clone(),
                    remote_field: key.column.clone(),
                },
                field.identity,
            );
            let target_field = self.slots.get(&target).and_then(|slot| {
                let def = &slot.definition;
                def.column(&key.column).map(|i| &def.fields[i])
            });
            PlannedHop::insert(
                self.hops_by_source.entry(target.clone()).or_default(),
                &target,
                Hop {
                    direction: Direction::Incoming,
                    table: name.clone(),
                    field: target_field.map_or(&key.column, |f| &f.name).clone(),
                    remote_field: field.name.clone(),
                },
                target_field.is_some_and(|f| f.identity),
            );
        }
        Ok(())
    }

    /// List registered tables and definitions, including metadata-only tables.
    pub fn definitions(&self) -> impl Iterator<Item = (&str, &Definition)> {
        self.slots
            .iter()
            .map(|(name, slot)| (name.as_str(), &slot.definition))
    }

    pub(crate) fn opened(&self, normalized: &str) -> Option<Arc<Table>> {
        self.slots.get(normalized)?.opened.get().cloned()
    }

    /// Load a registered table on demand, or return an explicit missing-data error.
    pub fn table(&self, name: &str) -> Result<Arc<Table>> {
        let slot = self
            .slot(name)
            .ok_or_else(|| Error::Missing(format!("table {name}")))?;
        Self::open(slot, name).cloned()
    }

    fn slot(&self, name: &str) -> Option<&Arc<Slot>> {
        let mut buf = [0; 64];
        if let Some(bytes) = buf.get_mut(..name.len()) {
            bytes.copy_from_slice(name.as_bytes());
            bytes.make_ascii_lowercase();
            return self.slots.get(std::str::from_utf8(bytes).ok()?);
        }
        self.slots.get(&name.to_ascii_lowercase())
    }

    fn open<'a>(slot: &'a Slot, name: &str) -> Result<&'a Arc<Table>> {
        if let Some(table) = slot.opened.get() {
            return Ok(table);
        }
        let _loading = slot
            .loading
            .lock()
            .map_err(|_| Error::Invalid("catalog table lock"))?;
        if let Some(table) = slot.opened.get() {
            return Ok(table);
        }
        let load = slot
            .load
            .as_ref()
            .ok_or_else(|| Error::Missing(format!("data for table {name}")))?;
        let table = load()?;
        if table.definition() != &slot.definition {
            return Err(Error::Invalid("registered DBD changed during load"));
        }
        Ok(slot.opened.get_or_init(|| Arc::new(table)))
    }

    /// Resolve a schema without loading its binary data.
    pub fn definition(&self, name: &str) -> Option<&Definition> {
        self.slot(name).map(|slot| &slot.definition)
    }

    fn foreign_key_rows(
        &self,
        slot: &Slot,
        table: &Table,
        column: usize,
        value: &Value,
        effective: bool,
    ) -> Result<GraphRows> {
        // Defer building a full-table inverted index until a second lookup targets the same
        // (column, effective) pair, so single-parent bounded lookups stop at MAX_MATCHES + 1
        // without scanning the entire target table.
        let field = &table.definition().fields[column];
        let indexes = slot.reverse_indexes.get_or_init(|| {
            (0..slot.definition.fields.len())
                .map(|_| Default::default())
                .collect()
        });
        let state = &indexes[column][usize::from(effective)];
        let index = state
            .index
            .get()
            .or_else(|| {
                state.used.swap(true, Ordering::Relaxed).then(|| {
                    state
                        .index
                        .get_or_init(|| ReverseIndex::build(table, column, effective).ok())
                })
            })
            .and_then(Option::as_ref);
        match index {
            Some(index) => index.rows(table, value, effective, &self.rows, slot),
            // A projected scan can encounter a bad cell beyond the bounded lookup's last match.
            None => Ok(slot.wrap_rows(table.foreign_key_rows(
                &field.name,
                value,
                MAX_MATCHES + 1,
                effective,
            )?)),
        }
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
        extra: Option<PlannedHop>,
        options: &ExpandOptions,
    ) -> Result<Expansion> {
        if !(1..=3).contains(&depth) {
            return Err(Error::Invalid("graph depth"));
        }
        let slot = self
            .slot(table)
            .ok_or_else(|| Error::Missing(format!("table {table}")))?;
        let name = &slot.name;
        let table = Self::open(slot, name)?;
        let matches = match query {
            EntityQuery::Id(id) if *id != 0 => Either::Left(
                self.rows
                    .read(slot, table, *id, effective)?
                    .map(|row| (RowKey::Id(*id), row))
                    .into_iter(),
            ),
            EntityQuery::Id(id) => {
                Either::Right(self.rows.by_id(slot, table, *id, effective)?.into_iter())
            }
            EntityQuery::Search(text) => Either::Right(
                slot.wrap_rows(table.search_rows(text, MAX_MATCHES + 1, effective)?)
                    .into_iter(),
            ),
        };
        let mut entities = Vec::with_capacity(matches.len().min(MAX_MATCHES));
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
            budget: MAX_NODES,
            ancestors: [None; 3],
            path_len: 0,
            expanded_depth: Some(BTreeMap::new()),
            reported_unavailable: BTreeSet::new(),
            truncated_reasons: BTreeSet::new(),
            extra: extra.as_ref().map(|hop| (name.as_str(), hop)),
            include_tables: include_tables.as_ref(),
            columns,
            direction: options.direction.clone(),
            include_gaps: options.include_gaps,
        };
        let available_hops: Vec<_> = traversal
            .hops(name)
            .filter(|edge| traversal.allows_hop(&edge.hop))
            .map(|edge| Arc::clone(&edge.hop))
            .collect();
        // Within one edge, array values deduplicate their own children.
        if depth == 1 && matches.len() == 1 && available_hops.len() <= 1 {
            traversal.expanded_depth = None;
        }
        let root_gaps = if options.include_gaps {
            table.metadata().gaps.clone()
        } else {
            Vec::new()
        };
        if matches.len() > MAX_MATCHES {
            traversal
                .truncated_reasons
                .insert(format!("root match limit {MAX_MATCHES} reached"));
        }
        for (id, fields) in matches.take(MAX_MATCHES) {
            if traversal.budget_exhausted() {
                break;
            }
            entities.push(traversal.node(name, id, fields, depth, &root_gaps)?);
        }
        let unmatched_columns = traversal
            .columns
            .into_iter()
            .flatten()
            .filter(|c| !c.matched)
            .map(|c| c.raw.to_owned())
            .collect();
        let truncated_reasons = traversal.truncated_reasons;
        let truncated_reason = (!truncated_reasons.is_empty())
            .then(|| truncated_reasons.into_iter().collect::<Vec<_>>().join("; "));
        Ok(Expansion {
            unmatched_columns,
            entities,
            available_hops,
            truncated: truncated_reason.is_some(),
            truncated_reason,
            gap_summary: table.metadata().gap_summary.clone(),
            gaps: root_gaps,
        })
    }

    /// All outgoing and incoming relations known for one table.
    pub fn hops(&self, table: &str) -> Vec<Hop> {
        self.hops_by_source
            .get(&table.to_ascii_lowercase())
            .into_iter()
            .flat_map(|edges| edges.iter().map(|e| (*e.hop).clone()))
            .collect()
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
            Some(PlannedHop {
                source_identity: true,
                target: OnceLock::new(),
                hop: Arc::new(Hop {
                    direction: Direction::Outgoing,
                    table: sibling.to_ascii_lowercase(),
                    field: identity_field(self.definition(table)?)?,
                    remote_field: identity_field(self.definition(sibling)?)?,
                }),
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
    budget: usize,
    ancestors: [Option<(&'a str, RowKey)>; 3],
    path_len: usize,
    expanded_depth: Option<BTreeMap<(&'a str, RowKey), u8>>,
    reported_unavailable: BTreeSet<(String, String)>,
    truncated_reasons: BTreeSet<String>,
    extra: Option<(&'a str, &'a PlannedHop)>,
    include_tables: Option<&'a BTreeSet<String>>,
    columns: Option<Vec<ColumnSpec<'a>>>,
    direction: Option<Direction>,
    include_gaps: bool,
}

impl<'a> Traversal<'a> {
    fn budget_exhausted(&mut self) -> bool {
        if self.budget > 0 {
            return false;
        }
        self.truncated_reasons
            .insert(format!("node budget limit {MAX_NODES} reached"));
        true
    }

    fn mark_link_limit(&mut self) {
        self.truncated_reasons
            .insert(format!("max links per hop ({MAX_MATCHES}) reached"));
    }

    fn hops(&self, name: &str) -> impl Iterator<Item = &'a PlannedHop> + use<'a> {
        let registered = self.catalog.hops_by_source.get(name).into_iter().flatten();
        let extra = self.extra.and_then(|(table, hop)| {
            (name == table && !registered.clone().any(|h| h.hop == hop.hop)).then_some(hop)
        });
        registered.chain(extra)
    }

    fn allows_hop(&self, hop: &Hop) -> bool {
        self.direction.as_ref().is_none_or(|d| d == &hop.direction)
            && self
                .include_tables
                .is_none_or(|tables| tables.contains(&hop.table))
    }

    fn project_fields(&mut self, table: &str, row: &mut Arc<EntityRow>) {
        let Some(columns) = self.columns.as_deref_mut() else {
            return;
        };
        Arc::make_mut(row).fields.retain(|name, _| {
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
        });
    }

    fn node(
        &mut self,
        name: &'a str,
        key: RowKey,
        mut row: Arc<EntityRow>,
        remaining: u8,
        gaps: &[Gap],
    ) -> Result<Entity> {
        self.budget -= 1;
        let id = u64::from(key);
        let node_key = (name, key);
        // A ref-only entity carries only the public ID, which cannot identify an unkeyed row.
        if let RowKey::Id(_) = key
            && let Some(visited) = &mut self.expanded_depth
        {
            if visited
                .get(&node_key)
                .is_some_and(|&depth| depth >= remaining)
            {
                return Ok(Entity {
                    row: EntityRow::new(name, id, Fields::new()),
                    available_hops: Vec::new(),
                    links: Vec::new(),
                    ref_only: true,
                    gap_summary: GapSummary::default(),
                    gaps: Vec::new(),
                });
            }
            visited.insert(node_key, remaining);
        }
        let mut links = Vec::new();
        if remaining > 0 {
            let hops = self.hops(name);
            self.ancestors[self.path_len] = Some(node_key);
            self.path_len += 1;
            for edge in hops {
                let hop = &edge.hop;
                if !self.allows_hop(hop) {
                    continue;
                }
                if self.budget_exhausted() {
                    break;
                }
                let Some(value) = row.fields.get(&hop.field).filter(|v| !v.is_null()) else {
                    continue;
                };
                let values = value
                    .as_array()
                    .map_or(std::slice::from_ref(value), Vec::as_slice);
                let mut linked = Link {
                    hop: hop.clone(),
                    entities: Vec::new(),
                    unavailable: None,
                    gap_summary: GapSummary::default(),
                    gaps: Vec::new(),
                };
                let target = edge.resolve(self.catalog).and_then(|(slot, column)| {
                    Ok((slot, column, Catalog::open(slot, &hop.table)?))
                });
                match target {
                    Err(Error::Missing(problem)) => {
                        if self
                            .reported_unavailable
                            .insert((hop.table.clone(), problem.clone()))
                        {
                            linked.unavailable = Some(problem);
                        }
                    }
                    Err(error) => return Err(error),
                    Ok((slot, remote_index, target)) => {
                        linked.gap_summary = target.metadata().gap_summary.clone();
                        if self.include_gaps {
                            linked.gaps = target.metadata().gaps.clone();
                        }
                        let Some(remote_index) = remote_index else {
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
                        let remote = &target.definition().fields[remote_index];
                        let mut link_seen = BTreeSet::new();
                        if values.len() > MAX_MATCHES {
                            self.mark_link_limit();
                        }
                        'values: for value in values.iter().take(MAX_MATCHES) {
                            let rows = if remote.identity {
                                let number = value
                                    .as_u64()
                                    .map(i128::from)
                                    .or_else(|| value.as_i64().map(i128::from));
                                if let Some(target_id) = number.and_then(|n| remote.record_id(n)) {
                                    self.catalog.rows.by_id(
                                        slot,
                                        target,
                                        target_id,
                                        self.effective,
                                    )?
                                } else {
                                    Vec::new()
                                }
                            } else {
                                if value.as_u64() == Some(0)
                                    && !(hop.direction == Direction::Incoming
                                        && edge.source_identity)
                                {
                                    continue;
                                }
                                self.catalog.foreign_key_rows(
                                    slot,
                                    target,
                                    remote_index,
                                    value,
                                    self.effective,
                                )?
                            };
                            if rows.len() > MAX_MATCHES {
                                self.mark_link_limit();
                            }
                            if values.len() == 1 {
                                linked.entities.reserve_exact(
                                    rows.len()
                                        .min(MAX_MATCHES - linked.entities.len())
                                        .min(self.budget),
                                );
                            }
                            for (child_id, row) in rows {
                                if self.budget_exhausted() {
                                    break 'values;
                                }
                                let child_key = (hop.table.as_str(), child_id);
                                if self.ancestors[..self.path_len].contains(&Some(child_key))
                                    || (values.len() > 1 && !link_seen.insert(child_id))
                                {
                                    continue;
                                }
                                if linked.entities.len() == MAX_MATCHES {
                                    self.mark_link_limit();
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
            self.path_len -= 1;
        }
        self.project_fields(name, &mut row);
        Ok(Entity {
            row,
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
    pub hop: Arc<Hop>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

/// Decoded fields and identity shared by references to an immutable database row.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EntityRow {
    pub table: String,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Fields::is_empty")]
    pub fields: Fields,
}

impl EntityRow {
    fn new(table: &str, id: u64, fields: Fields) -> Arc<Self> {
        Arc::new(Self {
            table: table.to_owned(),
            id,
            fields,
        })
    }
}

impl std::ops::Deref for Entity {
    type Target = EntityRow;
    fn deref(&self) -> &EntityRow {
        &self.row
    }
}

impl std::ops::DerefMut for Entity {
    fn deref_mut(&mut self) -> &mut EntityRow {
        Arc::make_mut(&mut self.row)
    }
}

/// One linked row, its outgoing and incoming edges, and coverage.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entity {
    #[serde(flatten)]
    pub row: Arc<EntityRow>,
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
    pub available_hops: Vec<Arc<Hop>>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_reason: Option<String>,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}
