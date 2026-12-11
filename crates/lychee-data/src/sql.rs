//! Read-only DataFusion planning and execution over the DB2 catalog.

use crate::{
    Error, Result,
    db2::{Gap, GapSummary, Scan},
    graph::Catalog,
};
use arrow::array::{
    Array, ArrayData, BooleanArray, RecordBatch, RecordBatchOptions, StringArray, UInt64Array,
    make_array,
};
use arrow::buffer::{BooleanBuffer, Buffer, NullBuffer};
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use arrow::util::display::ArrayFormatter;
use bytes::Bytes;
use datafusion_common::{
    DFSchema, DataFusionError, ScalarValue, SchemaError, TableReference, config::ConfigOptions,
    tree_node::TreeNodeRecursion,
};
use datafusion_execution::{
    TaskContext,
    config::SessionConfig,
    disk_manager::{DiskManagerBuilder, DiskManagerMode},
    memory_pool::{MemoryConsumer, MemoryLimit, MemoryPool, MemoryReservation},
    object_store::{DefaultObjectStoreRegistry, ObjectStoreRegistry, ObjectStoreUrl},
    runtime_env::RuntimeEnvBuilder,
};
use datafusion_expr::{
    Accumulator, AggregateUDF, ColumnarValue, Expr, HigherOrderUDF, LogicalPlan, Operator,
    ScalarUDF, Signature, TableProviderFilterPushDown, TableSource, TypeSignature, Volatility,
    WindowUDF,
    expr_fn::{SimpleAggregateUDF, SimpleScalarUDF},
    logical_plan::{FetchType, SkipType},
};
use datafusion_optimizer::{
    Analyzer, Optimizer, OptimizerContext, OptimizerRule, optimize_projections::OptimizeProjections,
};
use datafusion_physical_expr::{
    EquivalenceProperties, LexOrdering, PhysicalExpr, aggregate::AggregateExprBuilder,
    create_physical_expr, create_physical_sort_exprs,
};
use datafusion_physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, Partitioning, PlanProperties,
    SendableRecordBatchStream,
    aggregates::{AggregateExec, AggregateMode, PhysicalGroupBy},
    coalesce_partitions::CoalescePartitionsExec,
    empty::EmptyExec,
    execution_plan::{Boundedness, EmissionType},
    filter::FilterExec,
    joins::{
        HashJoinExec, NestedLoopJoinExec, PartitionMode,
        utils::{ColumnIndex, JoinFilter},
    },
    limit::GlobalLimitExec,
    projection::ProjectionExec,
    sorts::sort::SortExec,
    stream::{RecordBatchReceiverStreamBuilder, RecordBatchStreamAdapter},
    union::UnionExec,
};
use datafusion_sql::{
    parser::{DFParser, Statement},
    planner::{ContextProvider, SqlToRel},
    sqlparser::ast::{self, SetExpr, Visit, Visitor, visit_expressions_mut},
};
use futures::{StreamExt, stream};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
    io::Write,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

mod direct;

type DfResult<T> = datafusion_common::Result<T>;

/// Tracks outstanding reservations and remembers if infallible growth exceeded the query budget.
#[derive(Debug)]
pub struct StrictMemoryPool {
    cap: usize,
    used: AtomicUsize,
    exceeded: AtomicBool,
}

impl StrictMemoryPool {
    /// Set the maximum number of outstanding reservation bytes.
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            used: AtomicUsize::new(0),
            exceeded: AtomicBool::new(false),
        }
    }

    /// Whether any infallible reservation has crossed the cap during this query.
    pub fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::Acquire)
    }
}

impl fmt::Display for StrictMemoryPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} of {} bytes reserved", self.reserved(), self.cap)
    }
}

impl MemoryPool for StrictMemoryPool {
    fn name(&self) -> &str {
        "lychee-strict"
    }

    fn grow(&self, _reservation: &MemoryReservation, additional: usize) {
        let prior = self
            .used
            .update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.saturating_add(additional)
            });
        if additional > self.cap.saturating_sub(prior) {
            self.exceeded.store(true, Ordering::Release);
        }
    }

    fn shrink(&self, _reservation: &MemoryReservation, shrink: usize) {
        self.used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_sub(shrink)
            })
            .expect("DataFusion shrank a reservation below zero");
    }

    fn try_grow(&self, reservation: &MemoryReservation, additional: usize) -> DfResult<()> {
        self.used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                if self.exceeded() {
                    return None;
                }
                used.checked_add(additional)
                    .filter(|&size| size <= self.cap)
            })
            .map(|_| ())
            .map_err(|used| {
                DataFusionError::ResourcesExhausted(format!(
                    "{} requested {additional} bytes with {used}/{} bytes reserved",
                    reservation.consumer().name(),
                    self.cap
                ))
            })
    }

    fn reserved(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }

    fn memory_limit(&self) -> MemoryLimit {
        MemoryLimit::Finite(self.cap)
    }
}

#[derive(Debug, Default)]
struct ScanBuffers(Mutex<HashSet<usize>>);

impl ScanBuffers {
    fn returned_bytes(&self, batch: &RecordBatch) -> usize {
        let live = self
            .0
            .lock()
            .expect("SQL scan buffer registry lock poisoned");
        let scan_bytes: usize = batch
            .columns()
            .iter()
            .map(|array| scan_bytes(&array.to_data(), &live))
            .sum();
        batch.get_array_memory_size().saturating_sub(scan_bytes)
    }
}

fn scan_bytes(data: &ArrayData, live: &HashSet<usize>) -> usize {
    data.buffers()
        .iter()
        .chain(data.nulls().map(NullBuffer::buffer))
        .filter(|buffer| live.contains(&(buffer.data_ptr().as_ptr() as usize)))
        .map(Buffer::capacity)
        .sum::<usize>()
        + data
            .child_data()
            .iter()
            .map(|child| scan_bytes(child, live))
            .sum::<usize>()
}

// DataFusion may share inputs with downstream batches. The reservation follows the
// buffer through the queue, projection, and slicing until its last owner releases it.
struct ReservedScanBuffer {
    registry: Arc<ScanBuffers>,
    buffer: Buffer,
    _reservation: MemoryReservation,
}

impl AsRef<[u8]> for ReservedScanBuffer {
    fn as_ref(&self) -> &[u8] {
        &self.buffer
    }
}

impl Drop for ReservedScanBuffer {
    fn drop(&mut self) {
        self.registry
            .0
            .lock()
            .expect("SQL scan buffer registry lock poisoned")
            .remove(&(self.buffer.as_ptr() as usize));
    }
}

fn reserve_array_buffers(
    data: ArrayData,
    registry: &Arc<ScanBuffers>,
    reservation: &MemoryReservation,
) -> Result<ArrayData> {
    let attach = |buffer: Buffer| -> Result<Buffer> {
        if buffer.capacity() == 0 {
            return Ok(buffer);
        }
        let delta = buffer.capacity().saturating_sub(reservation.size());
        if delta != 0 {
            reservation.try_grow(delta)?;
        }
        let owner = ReservedScanBuffer {
            registry: Arc::clone(registry),
            _reservation: reservation.split(buffer.capacity()),
            buffer,
        };
        owner
            .registry
            .0
            .lock()
            .expect("SQL scan buffer registry lock poisoned")
            .insert(owner.buffer.as_ptr() as usize);
        Ok(Buffer::from(Bytes::from_owner(owner)))
    };
    let (kind, len, nulls, offset, buffers, children) = data.into_parts();
    let nulls = nulls
        .map(|nulls| -> Result<NullBuffer> {
            let (offset, len) = (nulls.offset(), nulls.len());
            Ok(NullBuffer::new(BooleanBuffer::new(
                attach(nulls.into_inner().into_inner())?,
                offset,
                len,
            )))
        })
        .transpose()?;
    Ok(ArrayData::builder(kind)
        .len(len)
        .offset(offset)
        .nulls(nulls)
        .buffers(buffers.into_iter().map(attach).collect::<Result<_>>()?)
        .child_data(
            children
                .into_iter()
                .map(|child| reserve_array_buffers(child, registry, reservation))
                .collect::<Result<_>>()?,
        )
        .build()?)
}

/// SQL text, named parameters (without the dollar sign), and query reservation budget.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Query {
    pub text: String,
    pub parameters: BTreeMap<String, Value>,
    pub memory_bytes: usize,
    pub max_rows: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            text: String::new(),
            parameters: BTreeMap::new(),
            memory_bytes: 128 << 20,
            max_rows: 100_000,
        }
    }
}

/// One actual DB2 scan and its projection, pushdown, and coverage.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScanReport {
    pub table: String,
    pub effective: bool,
    pub scan: Scan,
    /// Inclusive raw record-ID bounds when a range predicate reached the index.
    #[serde(skip)]
    #[schemars(skip)]
    pub id_ranges: Vec<(u64, u64)>,
    pub rows: usize,
    pub cells: usize,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

/// SQL result batches and evidence from the DB2 leaf scans.
#[derive(Debug)]
pub struct Output {
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    pub scans: Vec<ScanReport>,
}

/// Serialization format for bounded streaming SQL results.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StreamFormat {
    Csv,
    Jsonl,
}

/// Coverage for a completed SQL stream.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StreamSummary {
    pub rows: usize,
    pub scans: Vec<ScanReport>,
}

type Reports = Arc<Mutex<Vec<ScanReport>>>;

/// A SQL planner sharing the same static and effective tables as the graph.
#[derive(Debug)]
pub struct Engine {
    last_scan: Mutex<Option<(String, Arc<direct::DirectScan>)>>,
    catalog: Arc<Catalog>,
    default_effective: bool,
}

impl Engine {
    /// Create a read-only engine without loading any table.
    pub fn new(catalog: Arc<Catalog>) -> Self {
        Self {
            catalog,
            default_effective: false,
            last_scan: Mutex::default(),
        }
    }

    /// Configure whether unqualified table names resolve to `effective` instead of `static`.
    pub fn with_default_effective(mut self, default_effective: bool) -> Self {
        self.last_scan = Mutex::default();
        self.default_effective = default_effective;
        self
    }

    /// Parse, validate, optimize and execute one SELECT or EXPLAIN.
    pub async fn query(&self, query: &Query) -> Result<Output> {
        self.run(query, None, false).await.map(|(result, _)| result)
    }

    /// Execute one SELECT or EXPLAIN and include full per-section encrypted gap details in scan reports.
    pub async fn query_with_gaps(&self, query: &Query) -> Result<Output> {
        self.run(query, None, true).await.map(|(result, _)| result)
    }

    /// Execute and write each batch as it arrives. JSONL ends only on success.
    pub async fn stream(
        &self,
        query: &Query,
        format: StreamFormat,
        mut writer: impl Write,
    ) -> Result<StreamSummary> {
        let (result, rows) = self.run(query, Some((format, &mut writer)), false).await?;
        Ok(StreamSummary {
            rows,
            scans: result.scans,
        })
    }

    async fn run(
        &self,
        query: &Query,
        mut delivery: Option<(StreamFormat, &mut dyn Write)>,
        include_gaps: bool,
    ) -> Result<(Output, usize)> {
        if query.text.len() > 256 << 10 || query.memory_bytes == 0 {
            return Err(Error::Limit("SQL query"));
        }
        if delivery.is_none()
            && let Some(output) = self.direct(query, include_gaps).await?
        {
            let rows = output.batches.iter().map(RecordBatch::num_rows).sum();
            return Ok((output, rows));
        }
        let context = Planner {
            catalog: &self.catalog,
            default_effective: self.default_effective,
            options: ConfigOptions::default(),
            flag: make_has_flag(),
            count: make_count(),
        };
        let mut statements = DFParser::parse_sql(&query.text)?;
        let mut statement = statements
            .pop_front()
            .filter(|_| statements.is_empty())
            .ok_or(Error::Invalid("SQL statement count"))?;
        if !read_only(&statement) {
            return Err(Error::Unsupported(
                "SQL other than SELECT or EXPLAIN SELECT",
            ));
        }
        normalize_count(&mut statement);
        let plan = SqlToRel::new(&context).statement_to_plan(statement)?;
        let params = query
            .parameters
            .iter()
            .map(|(key, value)| Ok((key.clone(), parameter(value)?)))
            .collect::<Result<HashMap<_, _>>>()?;
        let plan = plan.with_param_values(params)?;
        let plan = Analyzer::new().execute_and_check(plan, &context.options, |_, _| {})?;
        let mut optimizer_options = context.options.clone();
        optimizer_options.optimizer.filter_null_join_keys = true;
        optimizer_options
            .optimizer
            .enable_physical_uncorrelated_scalar_subquery = false;
        let optimizer_context =
            OptimizerContext::new_with_config_options(Arc::new(optimizer_options));
        // The analyzed SELECT [alias of] COUNT(literal) FROM table needs only
        // column pruning. Keep the full optimizer for expressions and subqueries.
        let plan = if let LogicalPlan::Projection(select) = &plan
            && let [column] = select.expr.as_slice()
            && matches!(without_alias(column), Expr::Column(_))
            && let LogicalPlan::Aggregate(aggregate) = select.input.as_ref()
            && table_count_literal(aggregate).is_some()
        {
            OptimizeProjections::new()
                .rewrite(plan, &optimizer_context)?
                .data
        } else {
            Optimizer::new().optimize(plan, &optimizer_context, |_, _| {})?
        };
        let reports: Reports = Arc::default();
        let builder = Physical {
            catalog: Arc::clone(&self.catalog),
            reports: Arc::clone(&reports),
            include_gaps,
        };
        if let LogicalPlan::Explain(explain) = plan {
            let physical = builder.build(&explain.plan)?;
            let schema = Arc::new(explain.schema.as_arrow().clone());
            let batch = RecordBatch::try_new(
                Arc::clone(&schema),
                vec![
                    Arc::new(StringArray::from(vec!["logical_plan", "physical_plan"])),
                    Arc::new(StringArray::from(vec![
                        explain.plan.display_indent().to_string(),
                        datafusion_physical_plan::displayable(physical.as_ref())
                            .indent(true)
                            .to_string(),
                    ])),
                ],
            )?;
            let rows = batch.num_rows();
            if rows > query.max_rows || batch.get_array_memory_size() > query.memory_bytes {
                return Err(Error::Limit("SQL explanation"));
            }
            let mut batches = Vec::new();
            if let Some((format, writer)) = delivery {
                stream_begin(writer, format, &schema)?;
                stream_batch(writer, format, &batch)?;
                stream_end(writer, format, rows, &[])?;
            } else {
                batches.push(batch);
            }
            return Ok((
                Output {
                    schema,
                    batches,
                    scans: Vec::new(),
                },
                rows,
            ));
        }
        let plan = builder.build(&plan)?;
        let schema = plan.schema();
        let stores = Arc::new(DefaultObjectStoreRegistry::new());
        stores.deregister_store(ObjectStoreUrl::local_filesystem().as_ref())?;
        let pool = Arc::new(StrictMemoryPool::new(query.memory_bytes));
        let runtime = RuntimeEnvBuilder::new()
            .with_object_store_registry(stores)
            .with_memory_pool(pool.clone())
            .with_disk_manager_builder(
                DiskManagerBuilder::default().with_mode(DiskManagerMode::Disabled),
            )
            .build_arc()?;
        let scan_buffers = Arc::new(ScanBuffers::default());
        let task = Arc::new(TaskContext::new(
            None,
            "lychee-data".into(),
            SessionConfig::new()
                .with_target_partitions(1)
                .with_batch_size(1024)
                .with_extension(Arc::clone(&scan_buffers)),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            runtime,
        ));
        let retain = MemoryConsumer::new("SQL returned batches").register(task.memory_pool());
        let mut output = datafusion_physical_plan::execute_stream(plan, task)?;
        let mut batches = Vec::new();
        let mut rows = 0;
        if let Some((format, writer)) = &mut delivery {
            stream_begin(*writer, *format, &schema)?;
        }
        while let Some(batch) = output.next().await {
            if pool.exceeded() {
                return Err(Error::Limit("SQL reservations"));
            }
            let batch = batch?;
            if batch.num_rows() > query.max_rows - rows {
                return Err(Error::Limit("SQL result rows"));
            }
            rows += batch.num_rows();
            let bytes = scan_buffers.returned_bytes(&batch);
            retain.try_grow(bytes)?;
            if let Some((format, writer)) = &mut delivery {
                stream_batch(*writer, *format, &batch)?;
                drop(batch);
                retain.shrink(bytes);
            } else {
                batches.push(batch);
            }
        }
        let mut scans = reports
            .lock()
            .map_err(|_| Error::Invalid("SQL scan report lock"))?
            .clone();
        scans.sort_by(|a, b| {
            (
                &a.table,
                a.effective,
                &a.scan.ids,
                &a.id_ranges,
                &a.scan.projection,
                a.scan.limit,
            )
                .cmp(&(
                    &b.table,
                    b.effective,
                    &b.scan.ids,
                    &b.id_ranges,
                    &b.scan.projection,
                    b.scan.limit,
                ))
        });
        if pool.exceeded() {
            return Err(Error::Limit("SQL reservations"));
        }
        if let Some((format, writer)) = delivery {
            stream_end(writer, format, rows, &scans)?;
        }
        Ok((
            Output {
                schema,
                batches,
                scans,
            },
            rows,
        ))
    }
}

impl Output {
    /// Write RFC 4180 CSV outside the supplied game roots.
    pub fn export_csv(&self, path: &Path, game_roots: &[PathBuf]) -> Result<PathBuf> {
        let path = lychee_core::safe_output_path(path, game_roots)?;
        lychee_core::replace_output(&path, |writer| -> Result<()> {
            csv_row(
                writer,
                self.schema.fields().iter().map(|f| f.name().as_str()),
            )?;
            for batch in &self.batches {
                stream_batch(writer, StreamFormat::Csv, batch)?;
            }
            Ok(())
        })?;
        Ok(path)
    }
}

fn stream_begin(writer: &mut dyn Write, format: StreamFormat, schema: &Schema) -> Result<()> {
    match format {
        StreamFormat::Csv => csv_row(writer, schema.fields().iter().map(|f| f.name().as_str())),
        StreamFormat::Jsonl => {
            let columns: Vec<_> = schema.fields().iter().map(|f| f.name()).collect();
            let mut seen = BTreeSet::new();
            if let Some(name) = columns.iter().find(|name| !seen.insert(**name)) {
                return Err(Error::Sql {
                    message: format!(
                        "duplicate SQL output column {name:?}. Assign distinct aliases with AS."
                    ),
                    hints: Vec::new(),
                });
            }
            json_frame(
                writer,
                &serde_json::json!({"type":"begin","schema":"lycheedev.result.v2","columns":columns}),
            )
        }
    }
}

fn stream_batch(writer: &mut dyn Write, format: StreamFormat, batch: &RecordBatch) -> Result<()> {
    if matches!(format, StreamFormat::Jsonl) {
        let mut json = Vec::new();
        let mut rows = arrow::json::WriterBuilder::new()
            .with_explicit_nulls(true)
            .build::<_, arrow::json::writer::LineDelimited>(&mut json);
        rows.write(batch)?;
        rows.finish()?;
        for record in json
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            writer.write_all(b"{\"type\":\"record\",\"result\":")?;
            writer.write_all(record)?;
            writer.write_all(b"}\n")?;
        }
    } else {
        let options = arrow::util::display::FormatOptions::default();
        let formats = batch
            .columns()
            .iter()
            .map(|a| ArrayFormatter::try_new(a.as_ref(), &options))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for i in 0..batch.num_rows() {
            let values: Vec<_> = formats.iter().map(|f| f.value(i).to_string()).collect();
            csv_row(writer, values.iter().map(String::as_str))?;
        }
    }
    Ok(())
}

fn stream_end(
    writer: &mut dyn Write,
    format: StreamFormat,
    rows: usize,
    scans: &[ScanReport],
) -> Result<()> {
    if matches!(format, StreamFormat::Jsonl) {
        let end = lychee_core::Envelope::success(
            "data sql",
            serde_json::json!({"rows": rows, "scans": scans}),
        );
        json_frame(writer, &serde_json::json!({"type":"end","envelope":end}))?;
    }
    writer.flush()?;
    Ok(())
}

fn json_frame(writer: &mut dyn Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    Ok(())
}

fn csv_row<'a>(
    writer: &mut (impl Write + ?Sized),
    iter: impl Iterator<Item = &'a str>,
) -> Result<()> {
    for (i, field) in iter.enumerate() {
        if i != 0 {
            writer.write_all(b",")?;
        }
        if field.contains([',', '"', '\r', '\n']) {
            write!(writer, "\"{}\"", field.replace('"', "\"\""))?;
        } else {
            writer.write_all(field.as_bytes())?;
        }
    }
    writer.write_all(b"\r\n")?;
    Ok(())
}

fn parameter(value: &Value) -> Result<ScalarValue> {
    Ok(match value {
        Value::Null => ScalarValue::Null,
        Value::Bool(v) => ScalarValue::Boolean(Some(*v)),
        Value::String(v) => ScalarValue::Utf8(Some(v.clone())),
        Value::Number(n) if n.is_i64() => ScalarValue::Int64(n.as_i64()),
        Value::Number(n) if n.is_u64() => ScalarValue::UInt64(n.as_u64()),
        Value::Number(n) => ScalarValue::Float64(n.as_f64()),
        _ => return Err(Error::Invalid("SQL parameter type")),
    })
}

impl From<DataFusionError> for Error {
    fn from(err: DataFusionError) -> Self {
        let root = err.find_root();
        if matches!(root, DataFusionError::ResourcesExhausted(_)) {
            return Error::Limit("SQL reservations");
        }
        if let DataFusionError::External(e) = root
            && let Some(error) = e.downcast_ref::<Error>()
        {
            match error {
                Error::Limit(what) => return Error::Limit(what),
                Error::Sql { message, hints } => {
                    return Error::Sql {
                        message: message.clone(),
                        hints: hints.clone(),
                    };
                }
                _ => {}
            }
        }
        let hints = if let DataFusionError::SchemaError(problem, _) = root
            && let SchemaError::FieldNotFound {
                field,
                valid_fields,
            } = problem.as_ref()
        {
            let choices: Vec<_> = valid_fields.iter().map(|col| col.name()).collect();
            lychee_core::fuzzy_suggest(field.name(), &choices, 3)
        } else {
            Vec::new()
        };
        Error::Sql {
            message: err.to_string(),
            hints,
        }
    }
}

fn read_only(statement: &Statement) -> bool {
    struct Check;
    impl Visitor for Check {
        type Break = ();
        fn pre_visit_statement(&mut self, statement: &ast::Statement) -> ControlFlow<()> {
            match statement {
                ast::Statement::Query(_) | ast::Statement::Explain { analyze: false, .. } => {
                    ControlFlow::Continue(())
                }
                _ => ControlFlow::Break(()),
            }
        }
        fn pre_visit_query(&mut self, query: &ast::Query) -> ControlFlow<()> {
            fn select_only(set: &SetExpr) -> bool {
                match set {
                    SetExpr::Select(s) => s.into.is_none(),
                    SetExpr::Query(_) => true,
                    SetExpr::SetOperation { left, right, .. } => {
                        select_only(left) && select_only(right)
                    }
                    _ => false,
                }
            }
            if query.locks.is_empty() && query.pipe_operators.is_empty() && select_only(&query.body)
            {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        }
    }
    match statement {
        Statement::Statement(statement) => statement.visit(&mut Check).is_continue(),
        Statement::Explain(explain) if !explain.options.analyze => read_only(&explain.statement),
        _ => false,
    }
}

fn external(error: Error) -> DataFusionError {
    DataFusionError::External(Box::new(error))
}

fn make_has_flag() -> Arc<ScalarUDF> {
    let variants = [DataType::Int64, DataType::UInt64]
        .into_iter()
        .flat_map(|a| {
            [DataType::Int64, DataType::UInt64]
                .into_iter()
                .map(move |b| TypeSignature::Exact(vec![a.clone(), b]))
        })
        .collect();
    Arc::new(ScalarUDF::from(SimpleScalarUDF::new_with_signature(
        "has_flag",
        Signature::one_of(variants, Volatility::Immutable),
        DataType::Boolean,
        Arc::new(|args: &[ColumnarValue]| {
            let arrays = ColumnarValue::values_to_arrays(args)?;
            let a = integer_bits(arrays[0].as_ref())?;
            let b = integer_bits(arrays[1].as_ref())?;
            Ok(ColumnarValue::Array(Arc::new(BooleanArray::from_iter(
                a.zip(b)
                    .map(|(x, y)| x.zip(y).map(|(flags, mask)| flags & mask == mask)),
            ))))
        }),
    )))
}

fn integer_bits(array: &dyn Array) -> DfResult<Box<dyn Iterator<Item = Option<u64>> + '_>> {
    if let Some(values) = array.as_any().downcast_ref::<UInt64Array>() {
        return Ok(Box::new(values.iter()));
    }
    if let Some(values) = array.as_any().downcast_ref::<arrow::array::Int64Array>() {
        return Ok(Box::new(
            values.iter().map(|value| value.map(|value| value as u64)),
        ));
    }
    Err(DataFusionError::Execution(
        "has_flag expects integers".into(),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Namespace {
    Static,
    Effective,
    Meta,
}

#[derive(Debug)]
struct Source {
    table: String,
    space: Namespace,
    schema: SchemaRef,
    identity: Option<crate::dbd::Field>,
}

impl TableSource for Source {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }

    fn supports_filters_pushdown(
        &self,
        filters: &[&Expr],
    ) -> DfResult<Vec<TableProviderFilterPushDown>> {
        Ok(filters
            .iter()
            .map(|filter| {
                if self
                    .identity
                    .as_ref()
                    .and_then(|field| id_filter(filter, field, self.space))
                    .is_some()
                {
                    TableProviderFilterPushDown::Exact
                } else {
                    TableProviderFilterPushDown::Unsupported
                }
            })
            .collect())
    }
}

struct Planner<'a> {
    catalog: &'a Catalog,
    default_effective: bool,
    options: ConfigOptions,
    flag: Arc<ScalarUDF>,
    count: Arc<AggregateUDF>,
}

impl ContextProvider for Planner<'_> {
    fn get_table_source(&self, name: TableReference) -> DfResult<Arc<dyn TableSource>> {
        let table = name.table().to_ascii_lowercase();
        let choices: Vec<_> = if name.schema() == Some("meta") {
            META_TABLES.to_vec()
        } else {
            self.catalog.definitions().map(|(name, _)| name).collect()
        };
        let missing = || {
            external(Error::Sql {
                message: format!("unknown SQL table {name}"),
                hints: lychee_core::fuzzy_suggest(&table, &choices, 3),
            })
        };
        let default_space = if self.default_effective {
            "effective"
        } else {
            "static"
        };
        let space = match name.schema().unwrap_or(default_space) {
            "static" => Namespace::Static,
            "effective" => Namespace::Effective,
            "meta" => Namespace::Meta,
            _ => return Err(missing()),
        };
        if name.catalog().is_some() {
            return Err(missing());
        }
        let (schema, identity) = if space == Namespace::Meta {
            (meta_schema(&table).ok_or_else(missing)?, None)
        } else {
            let definition = self.catalog.definition(&table).ok_or_else(missing)?;
            let schema = definition.arrow_schema(None).map_err(external)?;
            let schema = Schema::new(
                schema
                    .fields()
                    .iter()
                    .map(|f| f.as_ref().clone().with_name(f.name().to_ascii_lowercase()))
                    .collect::<Vec<_>>(),
            );
            (
                schema,
                definition.identity().map(|i| definition.fields[i].clone()),
            )
        };
        Ok(Arc::new(Source {
            table,
            space,
            schema: Arc::new(schema),
            identity,
        }))
    }

    fn get_function_meta(&self, name: &str) -> Option<Arc<ScalarUDF>> {
        (name == "has_flag").then(|| Arc::clone(&self.flag))
    }
    fn get_higher_order_meta(&self, _: &str) -> Option<Arc<HigherOrderUDF>> {
        None
    }
    fn get_aggregate_meta(&self, name: &str) -> Option<Arc<AggregateUDF>> {
        (name == "count").then(|| Arc::clone(&self.count))
    }
    fn get_window_meta(&self, _: &str) -> Option<Arc<WindowUDF>> {
        None
    }
    fn get_variable_type(&self, _: &[String]) -> Option<DataType> {
        None
    }
    fn options(&self) -> &ConfigOptions {
        &self.options
    }
    fn udf_names(&self) -> Vec<String> {
        vec!["has_flag".into()]
    }
    fn higher_order_function_names(&self) -> Vec<String> {
        Vec::new()
    }
    fn udaf_names(&self) -> Vec<String> {
        vec!["count".into()]
    }
    fn udwf_names(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Sorted, disjoint, inclusive ranges in the raw record index's order.
#[derive(Default)]
struct IdRanges(Vec<(u64, u64)>);

impl IdRanges {
    fn union(mut self, other: Self) -> Self {
        self.0.extend(other.0);
        self.0.sort_unstable();
        self.0.dedup_by(|next, previous| {
            if next.0 <= previous.1 {
                previous.1 = previous.1.max(next.1);
                true
            } else {
                false
            }
        });
        self
    }

    fn intersect(&self, other: &Self) -> Self {
        let mut result = Vec::new();
        let mut right = other.0.iter().copied().peekable();
        for &(lo, hi) in &self.0 {
            while let Some(&(start, end)) = right.peek() {
                if start > hi {
                    break;
                }
                if end >= lo {
                    result.push((start.max(lo), end.min(hi)));
                }
                if end > hi {
                    break;
                }
                right.next();
            }
        }
        Self(result)
    }

    fn between(id: &crate::dbd::Field, lo: i128, hi: i128) -> Self {
        let mut ranges = Vec::new();
        let mut segment = |min: i128, max: i128, offset: i128| {
            let start = lo.max(min);
            let end = hi.min(max);
            if start <= end {
                ranges.push(((start + offset) as u64, (end + offset) as u64));
            }
        };
        if id.kind == crate::dbd::Kind::Int {
            // Within the DBD width the upper half encodes negative IDs. External
            // IDs above that width keep their positive value (Field::signed_id).
            let width = 1_i128 << id.bits;
            segment(0, width / 2 - 1, 0);
            segment(-width / 2, -1, width);
            segment(width, i128::from(i64::MAX), 0);
        } else {
            segment(0, i128::from(u64::MAX), 0);
        }
        Self(ranges)
    }
}

fn id_filter(expr: &Expr, id: &crate::dbd::Field, space: Namespace) -> Option<IdRanges> {
    let is_id = |expr: &Expr| {
        let inner = match expr {
            Expr::Cast(cast)
                if cast.field.data_type() == &id.scalar_type()
                    || (space == Namespace::Static
                        && cast.field.data_type() == &DataType::Int64)
                    || matches!(cast.field.data_type(), DataType::Decimal128(20..=38, 0)) =>
            {
                cast.expr.as_ref()
            }
            expr => expr,
        };
        matches!(inner, Expr::Column(col) if col.name.eq_ignore_ascii_case(&id.name))
    };
    let literal = |expr: &Expr| {
        let Expr::Literal(value, _) = expr else {
            return None;
        };
        Some(match value {
            value if value.is_null() => None,
            ScalarValue::UInt8(n) => n.map(i128::from),
            ScalarValue::UInt16(n) => n.map(i128::from),
            ScalarValue::UInt32(n) => n.map(i128::from),
            ScalarValue::UInt64(n) => n.map(i128::from),
            ScalarValue::Int8(n) => n.map(i128::from),
            ScalarValue::Int16(n) => n.map(i128::from),
            ScalarValue::Int32(n) => n.map(i128::from),
            ScalarValue::Int64(n) => n.map(i128::from),
            ScalarValue::Decimal128(n, _, 0) => *n,
            _ => return None,
        })
    };
    match expr {
        Expr::BinaryExpr(e) if matches!(e.op, Operator::And | Operator::Or) => {
            let left = id_filter(&e.left, id, space)?;
            let right = id_filter(&e.right, id, space)?;
            Some(if e.op == Operator::And {
                left.intersect(&right)
            } else {
                left.union(right)
            })
        }
        Expr::BinaryExpr(e) => {
            let (op, value) = if is_id(&e.left) {
                (e.op, &e.right)
            } else if is_id(&e.right) {
                (e.op.swap()?, &e.left)
            } else {
                return None;
            };
            let value = literal(value)?;
            let bounds = match op {
                Operator::Eq => value.map(|n| (n, n)),
                Operator::Lt => value.map(|n| (i128::MIN, n.saturating_sub(1))),
                Operator::LtEq => value.map(|n| (i128::MIN, n)),
                Operator::Gt => value.map(|n| (n.saturating_add(1), i128::MAX)),
                Operator::GtEq => value.map(|n| (n, i128::MAX)),
                _ => return None,
            };
            Some(bounds.map_or_else(IdRanges::default, |(lo, hi)| IdRanges::between(id, lo, hi)))
        }
        Expr::Between(e) if !e.negated && is_id(&e.expr) => {
            Some(match (literal(&e.low)?, literal(&e.high)?) {
                (Some(lo), Some(hi)) => IdRanges::between(id, lo, hi),
                _ => IdRanges::default(),
            })
        }
        Expr::InList(e) if !e.negated && is_id(&e.expr) => {
            let mut points = BTreeSet::new();
            for item in &e.list {
                if let Some(raw) = literal(item)?.and_then(|n| id.record_id(n)) {
                    points.insert((raw, raw));
                }
            }
            Some(IdRanges(points.into_iter().collect()))
        }
        _ => None,
    }
}

const META_TABLES: [&str; 3] = ["tables", "columns", "gaps"];

fn meta_schema(name: &str) -> Option<Schema> {
    let fields = match name {
        "tables" => vec![("table_name", DataType::Utf8)],
        "columns" => vec![
            ("table_name", DataType::Utf8),
            ("column_name", DataType::Utf8),
            ("data_type", DataType::Utf8),
            ("foreign_table", DataType::Utf8),
            ("foreign_column", DataType::Utf8),
        ],
        "gaps" => vec![
            ("table_name", DataType::Utf8),
            ("section", DataType::UInt64),
            ("key", DataType::Utf8),
            ("rows", DataType::UInt64),
        ],
        _ => return None,
    };
    Some(Schema::new(
        fields
            .into_iter()
            .map(|(name, ty)| Field::new(name, ty, true))
            .collect::<Vec<_>>(),
    ))
}

fn meta_batch(catalog: &Catalog, name: &str) -> Result<RecordBatch> {
    let schema = Arc::new(meta_schema(name).ok_or(Error::Invalid("SQL meta table"))?);
    let batch = match name {
        "tables" => RecordBatch::try_new(
            schema,
            vec![Arc::new(
                catalog
                    .table_names()
                    .into_iter()
                    .map(Some)
                    .collect::<StringArray>(),
            )],
        )?,
        "columns" => {
            let mut tables = Vec::new();
            let mut names = Vec::new();
            let mut kinds = Vec::new();
            let mut foreign_tables = Vec::new();
            let mut foreign_columns = Vec::new();
            for (table, def) in catalog.definitions() {
                for field in &def.fields {
                    tables.push(table);
                    names.push(field.name.as_str());
                    kinds.push(field.arrow().data_type().to_string());
                    foreign_tables.push(field.foreign_key.as_ref().map(|f| f.table.as_str()));
                    foreign_columns.push(field.foreign_key.as_ref().map(|f| f.column.as_str()));
                }
            }
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(StringArray::from(tables)),
                    Arc::new(StringArray::from(names)),
                    Arc::new(StringArray::from(kinds)),
                    Arc::new(StringArray::from(foreign_tables)),
                    Arc::new(StringArray::from(foreign_columns)),
                ],
            )?
        }
        _ => {
            let mut tables = Vec::new();
            let mut sections = Vec::new();
            let mut keys = Vec::new();
            let mut rows = Vec::new();
            for (name, _) in catalog.definitions() {
                let table = match catalog.table(name) {
                    Ok(table) => table,
                    Err(Error::Missing(_)) => continue,
                    Err(error) => return Err(error),
                };
                for gap in &table.metadata().gaps {
                    tables.push(name);
                    sections.push(gap.section as u64);
                    keys.push(format!("{:016x}", gap.key));
                    rows.push(gap.rows as u64);
                }
            }
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(StringArray::from(tables)),
                    Arc::new(UInt64Array::from(sections)),
                    Arc::new(StringArray::from(keys)),
                    Arc::new(UInt64Array::from(rows)),
                ],
            )?
        }
    };
    Ok(batch)
}

struct Physical {
    catalog: Arc<Catalog>,
    reports: Reports,
    include_gaps: bool,
}

fn without_alias(mut expr: &Expr) -> &Expr {
    while let Expr::Alias(alias) = expr {
        expr = &alias.expr;
    }
    expr
}

fn table_count_literal(plan: &datafusion_expr::logical_plan::Aggregate) -> Option<&ScalarValue> {
    let LogicalPlan::TableScan(scan) = plan.input.as_ref() else {
        return None;
    };
    let [expr] = plan.aggr_expr.as_slice() else {
        return None;
    };
    let Expr::AggregateFunction(function) = without_alias(expr) else {
        return None;
    };
    let params = &function.params;
    let [Expr::Literal(value, _)] = params.args.as_slice() else {
        return None;
    };
    (plan.group_expr.is_empty()
        && scan.filters.is_empty()
        && scan.source.downcast_ref::<Source>()?.space != Namespace::Meta
        && function.func.name() == "count"
        && !params.distinct
        && params.order_by.is_empty()
        && params.filter.is_none()
        && params.null_treatment.is_none()
        && !value.is_null())
    .then_some(value)
}

fn phys(expr: &Expr, input: &DFSchema) -> DfResult<Arc<dyn PhysicalExpr>> {
    create_physical_expr(
        without_alias(expr),
        input,
        &Default::default(),
        &Default::default(),
    )
}

impl Physical {
    fn build(&self, logical: &LogicalPlan) -> DfResult<Arc<dyn ExecutionPlan>> {
        Ok(match logical {
            LogicalPlan::TableScan(scan) => {
                let source = scan
                    .source
                    .downcast_ref::<Source>()
                    .ok_or_else(|| DataFusionError::Internal("unexpected SQL source".into()))?;
                let mut ranges: Option<IdRanges> = None;
                for expr in &scan.filters {
                    let set = source
                        .identity
                        .as_ref()
                        .and_then(|field| id_filter(expr, field, source.space))
                        .ok_or_else(|| {
                            DataFusionError::Internal("unrecognized pushed filter".into())
                        })?;
                    ranges = Some(match ranges {
                        None => set,
                        Some(previous) => previous.intersect(&set),
                    });
                }
                let (ids, id_ranges) = match ranges {
                    Some(IdRanges(ranges)) if ranges.iter().all(|(lo, hi)| lo == hi) => {
                        (Some(ranges.into_iter().map(|(lo, _)| lo).collect()), vec![])
                    }
                    Some(IdRanges(ranges)) => (None, ranges),
                    None => (None, vec![]),
                };
                let schema = Arc::new(scan.projected_schema.as_arrow().clone());
                let plan = ScanExec {
                    catalog: Arc::clone(&self.catalog),
                    report: Arc::clone(&self.reports),
                    table: source.table.clone(),
                    space: source.space,
                    scan: Scan {
                        projection: scan.projection.clone(),
                        ids,
                        limit: scan.fetch,
                    },
                    id_ranges,
                    count_rows: false,
                    include_gaps: self.include_gaps,
                    properties: Arc::new(PlanProperties::new(
                        EquivalenceProperties::new(schema),
                        Partitioning::UnknownPartitioning(1),
                        EmissionType::Incremental,
                        Boundedness::Bounded,
                    )),
                };
                Arc::new(plan)
            }
            LogicalPlan::Projection(plan) => {
                let projected = plan
                    .expr
                    .iter()
                    .zip(plan.schema.fields())
                    .map(|(expr, field)| {
                        Ok((phys(expr, plan.input.schema())?, field.name().clone()))
                    })
                    .collect::<DfResult<Vec<_>>>()?;
                Arc::new(ProjectionExec::try_new(
                    projected,
                    self.build(&plan.input)?,
                )?)
            }
            LogicalPlan::Filter(plan) => Arc::new(FilterExec::try_new(
                phys(&plan.predicate, plan.input.schema())?,
                self.build(&plan.input)?,
            )?),
            LogicalPlan::Limit(plan) => {
                let SkipType::Literal(skip) = plan.get_skip_type()? else {
                    return Err(unsupported_plan("OFFSET expression"));
                };
                let FetchType::Literal(fetch) = plan.get_fetch_type()? else {
                    return Err(unsupported_plan("LIMIT expression"));
                };
                Arc::new(GlobalLimitExec::new(
                    single_partition(self.build(&plan.input)?),
                    skip,
                    fetch,
                ))
            }
            LogicalPlan::Sort(plan) => {
                let input = self.build(&plan.input)?;
                let ordering = create_physical_sort_exprs(
                    &plan.expr,
                    plan.input.schema(),
                    &Default::default(),
                    &Default::default(),
                )?;
                if let Some(ordering) = LexOrdering::new(ordering) {
                    Arc::new(
                        SortExec::new(ordering, single_partition(input)).with_fetch(plan.fetch),
                    )
                } else {
                    input
                }
            }
            LogicalPlan::SubqueryAlias(alias) => self.build(&alias.input)?,
            LogicalPlan::EmptyRelation(empty) if empty.produce_one_row => Arc::new(
                datafusion_physical_plan::placeholder_row::PlaceholderRowExec::new(Arc::new(
                    empty.schema.as_arrow().clone(),
                )),
            ),
            LogicalPlan::EmptyRelation(empty) => {
                Arc::new(EmptyExec::new(Arc::new(empty.schema.as_arrow().clone())))
            }
            LogicalPlan::Union(union) => UnionExec::try_new(
                union
                    .inputs
                    .iter()
                    .map(|plan| self.build(plan))
                    .collect::<DfResult<_>>()?,
            )?,
            LogicalPlan::Aggregate(plan) => {
                let mut input = single_partition(self.build(&plan.input)?);
                let logical_schema = plan.input.schema();
                let group = plan
                    .group_expr
                    .iter()
                    .zip(plan.schema.fields())
                    .map(|(expr, field)| Ok((phys(expr, logical_schema)?, field.name().clone())))
                    .collect::<DfResult<Vec<_>>>()?;
                let mut aggr = Vec::with_capacity(plan.aggr_expr.len());
                let mut filters = Vec::with_capacity(plan.aggr_expr.len());
                for (expr, field) in plan
                    .aggr_expr
                    .iter()
                    .zip(plan.schema.fields().iter().skip(group.len()))
                {
                    let Expr::AggregateFunction(function) = without_alias(expr) else {
                        return Err(unsupported_plan("aggregate expression"));
                    };
                    if function.params.distinct
                        || !function.params.order_by.is_empty()
                        || function.params.null_treatment.is_some()
                    {
                        return Err(unsupported_plan("aggregate modifier"));
                    }
                    let mut args = function
                        .params
                        .args
                        .iter()
                        .map(|e| phys(e, logical_schema))
                        .collect::<DfResult<Vec<_>>>()?;
                    if let Some(value) = table_count_literal(plan)
                        && let Some(scan) = input.downcast_ref::<ScanExec>()
                        && scan.scan.projection.as_deref() == Some(&[])
                    {
                        // AggregateExec expands literal arguments to the batch length. One
                        // Arrow run represents all the non-null values without that allocation.
                        args = vec![datafusion_physical_expr::expressions::lit(
                            ScalarValue::RunEndEncoded(
                                Arc::new(Field::new("run_ends", DataType::Int64, false)),
                                Arc::new(Field::new("values", value.data_type(), false)),
                                Box::new(value.clone()),
                            ),
                        )];
                        input = Arc::new(ScanExec {
                            count_rows: true,
                            ..scan.clone()
                        });
                    }
                    let compiled = AggregateExprBuilder::new(Arc::clone(&function.func), args)
                        .alias(field.name())
                        .schema(input.schema())
                        .build()?;
                    aggr.push(Arc::new(compiled));
                    filters.push(
                        function
                            .params
                            .filter
                            .as_deref()
                            .map(|e| phys(e, logical_schema))
                            .transpose()?,
                    );
                }
                let schema = input.schema();
                Arc::new(AggregateExec::try_new(
                    AggregateMode::Single,
                    PhysicalGroupBy::new_single(group),
                    aggr,
                    filters,
                    input,
                    schema,
                )?)
            }
            LogicalPlan::Join(join) => {
                let left = single_partition(self.build(&join.left)?);
                let right = single_partition(self.build(&join.right)?);
                let on = join
                    .on
                    .iter()
                    .map(|(l, r)| Ok((phys(l, join.left.schema())?, phys(r, join.right.schema())?)))
                    .collect::<DfResult<Vec<_>>>()?;
                let filter = join
                    .filter
                    .as_ref()
                    .map(|predicate| {
                        let schema = join.left.schema().join(join.right.schema())?;
                        let indices = [
                            (join.left.schema(), datafusion_common::JoinSide::Left),
                            (join.right.schema(), datafusion_common::JoinSide::Right),
                        ]
                        .into_iter()
                        .flat_map(|(schema, side)| {
                            (0..schema.fields().len()).map(move |index| ColumnIndex { index, side })
                        })
                        .collect();
                        Ok::<_, DataFusionError>(JoinFilter::new(
                            phys(predicate, &schema)?,
                            indices,
                            Arc::new(schema.as_arrow().clone()),
                        ))
                    })
                    .transpose()?;
                if on.is_empty() {
                    Arc::new(NestedLoopJoinExec::try_new(
                        left,
                        right,
                        filter,
                        &join.join_type,
                        None,
                    )?)
                } else {
                    Arc::new(HashJoinExec::try_new(
                        left,
                        right,
                        on,
                        filter,
                        &join.join_type,
                        None,
                        PartitionMode::CollectLeft,
                        join.null_equality,
                        join.null_aware,
                    )?)
                }
            }
            other => return Err(unsupported_plan(&other.display().to_string())),
        })
    }
}

fn unsupported_plan(name: &str) -> DataFusionError {
    DataFusionError::NotImplemented(format!("read-only SQL plan {name}"))
}

#[derive(Debug, Clone)]
struct ScanExec {
    catalog: Arc<Catalog>,
    report: Reports,
    table: String,
    space: Namespace,
    scan: Scan,
    id_ranges: Vec<(u64, u64)>,
    count_rows: bool,
    include_gaps: bool,
    properties: Arc<PlanProperties>,
}

impl DisplayAs for ScanExec {
    fn fmt_as(&self, _: DisplayFormatType, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Db2Scan {:?}.{} {:?}", self.space, self.table, self.scan)?;
        if !self.id_ranges.is_empty() {
            write!(f, " id_ranges={:?}", self.id_ranges)?;
        }
        if self.count_rows {
            write!(f, " count_rows")?;
        }
        Ok(())
    }
}

impl ExecutionPlan for ScanExec {
    fn name(&self) -> &str {
        "Db2Scan"
    }
    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }
    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        Vec::new()
    }
    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> DfResult<Arc<dyn ExecutionPlan>> {
        if children.is_empty() {
            Ok(self)
        } else {
            Err(unsupported_plan("DB2 scan children"))
        }
    }
    fn apply_expressions(
        &self,
        _: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> DfResult<TreeNodeRecursion>,
    ) -> DfResult<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> DfResult<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal("invalid DB2 partition".into()));
        }
        let schema = self.properties.eq_properties.schema().clone();
        if self.space == Namespace::Meta {
            let catalog = Arc::clone(&self.catalog);
            let name = self.table.clone();
            let projection = self.scan.projection.clone();
            let limit = self.scan.limit;
            let work = async move {
                let batch = meta_batch(&catalog, &name).map_err(external)?;
                let batch = if let Some(p) = projection {
                    batch.project(&p)?
                } else {
                    batch
                };
                Ok(if let Some(limit) = limit {
                    batch.slice(0, limit.min(batch.num_rows()))
                } else {
                    batch
                })
            };
            return Ok(Box::pin(RecordBatchStreamAdapter::new(
                schema,
                stream::once(work),
            )));
        }
        let scan = self.scan.clone();
        let id_ranges = self.id_ranges.clone();
        let count_rows = self.count_rows;
        let table = self.table.clone();
        let catalog = Arc::clone(&self.catalog);
        let report = Arc::clone(&self.report);
        let effective = self.space == Namespace::Effective;
        let include_gaps = self.include_gaps;
        let mut builder = RecordBatchReceiverStreamBuilder::new(Arc::clone(&schema), 1);
        let sender = builder.tx();
        let batches = context.session_config().batch_size();
        let buffers = context
            .session_config()
            .get_extension::<ScanBuffers>()
            .ok_or_else(|| DataFusionError::Internal("missing SQL scan buffer registry".into()))?;
        let budget = MemoryConsumer::new("DB2 scan buffers").register(context.memory_pool());
        builder.spawn_blocking(move || {
            let db = catalog.table(&table).map_err(external)?;
            let evidence = ScanReport {
                table,
                effective,
                scan: scan.clone(),
                id_ranges: id_ranges.clone(),
                rows: 0,
                cells: 0,
                gap_summary: db.metadata().gap_summary.clone(),
                gaps: if include_gaps {
                    db.metadata().gaps.clone()
                } else {
                    Vec::new()
                },
            };
            let index = {
                let mut reports = report
                    .lock()
                    .map_err(|_| DataFusionError::Internal("SQL scan report lock".into()))?;
                let index = reports.len();
                reports.push(evidence);
                index
            };
            let mut receiver_closed = false;
            let mut emit = |batch: RecordBatch, reservation: MemoryReservation| {
                let (_, columns, rows) = batch.into_parts();
                let columns = columns
                    .into_iter()
                    .map(|column| {
                        let data = column.to_data();
                        drop(column);
                        reserve_array_buffers(data, &buffers, &reservation).map(make_array)
                    })
                    .collect::<Result<_>>()?;
                drop(reservation);
                let batch = RecordBatch::try_new_with_options(
                    Arc::clone(&schema),
                    columns,
                    &RecordBatchOptions::new().with_row_count(Some(rows)),
                )?;
                {
                    let mut reports = report
                        .lock()
                        .map_err(|_| Error::Invalid("SQL scan report lock"))?;
                    let evidence = &mut reports[index];
                    evidence.rows += batch.num_rows();
                    evidence.cells += batch.num_rows() * batch.num_columns();
                }
                receiver_closed = sender.blocking_send(Ok(batch)).is_err();
                if receiver_closed {
                    return Err(Error::Invalid("closed SQL stream"));
                }
                Ok(())
            };
            let result = if count_rows {
                let rows = db
                    .unfiltered_row_count(effective)
                    .min(scan.limit.unwrap_or(usize::MAX));
                if rows == 0 {
                    Ok(())
                } else {
                    let batch = RecordBatch::try_new_with_options(
                        Arc::clone(&schema),
                        vec![],
                        &RecordBatchOptions::new().with_row_count(Some(rows)),
                    )?;
                    emit(batch, budget.new_empty())
                }
            } else {
                db.batches(&scan, &id_ranges, effective, batches, &budget, emit)
            };
            if receiver_closed {
                Ok(())
            } else {
                result.map_err(external)
            }
        });
        Ok(builder.build())
    }
}

fn single_partition(plan: Arc<dyn ExecutionPlan>) -> Arc<dyn ExecutionPlan> {
    if plan.properties().partitioning.partition_count() <= 1 {
        plan
    } else {
        Arc::new(CoalescePartitionsExec::new(plan))
    }
}

fn normalize_count(statement: &mut Statement) {
    match statement {
        Statement::Explain(explain) => normalize_count(&mut explain.statement),
        Statement::Statement(statement) => {
            let _ = visit_expressions_mut(statement, |expression| {
                if let ast::Expr::Function(function) = expression
                    && function.name.to_string().eq_ignore_ascii_case("count")
                    && let ast::FunctionArguments::List(args) = &mut function.args
                    && let [arg @ ast::FunctionArg::Unnamed(ast::FunctionArgExpr::Wildcard)] =
                        args.args.as_mut_slice()
                {
                    *arg = ast::FunctionArg::Unnamed(ast::FunctionArgExpr::Expr(ast::Expr::Value(
                        ast::Value::Number("1".into(), false).into(),
                    )));
                }
                ControlFlow::<()>::Continue(())
            });
        }
        _ => {}
    }
}

#[derive(Debug, Default)]
struct Count(i64);

impl Accumulator for Count {
    fn update_batch(&mut self, args: &[arrow::array::ArrayRef]) -> DfResult<()> {
        let array = &args[0];
        self.add((array.len() - array.logical_null_count()) as i64)
    }

    fn evaluate(&mut self) -> DfResult<ScalarValue> {
        Ok(ScalarValue::Int64(Some(self.0)))
    }

    fn size(&self) -> usize {
        std::mem::size_of::<Self>()
    }

    fn state(&mut self) -> DfResult<Vec<ScalarValue>> {
        Ok(vec![self.evaluate()?])
    }

    fn merge_batch(&mut self, states: &[arrow::array::ArrayRef]) -> DfResult<()> {
        let counts = states[0]
            .as_any()
            .downcast_ref::<arrow::array::Int64Array>()
            .ok_or_else(|| DataFusionError::Internal("invalid count accumulator state".into()))?;
        for value in counts.iter().flatten() {
            self.add(value)?;
        }
        Ok(())
    }
}

impl Count {
    fn add(&mut self, count: i64) -> DfResult<()> {
        self.0 = self
            .0
            .checked_add(count)
            .ok_or_else(|| DataFusionError::Execution("count overflow".into()))?;
        Ok(())
    }
}

fn make_count() -> Arc<AggregateUDF> {
    Arc::new(AggregateUDF::from(SimpleAggregateUDF::new_with_signature(
        "count",
        Signature::any(1, Volatility::Immutable),
        DataType::Int64,
        Arc::new(|_| Ok(Box::new(Count::default()))),
        vec![Arc::new(Field::new("count", DataType::Int64, false))],
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreserved_scan_buffer_charges_exact_capacity_or_returns_limit() {
        let data = arrow::array::Int64Array::from(vec![1]).to_data();
        let capacity = data.buffers()[0].capacity();
        for cap in [capacity - 1, capacity] {
            let pool: Arc<dyn MemoryPool> = Arc::new(StrictMemoryPool::new(cap));
            let reserve = MemoryConsumer::new("scan").register(&pool);
            reserve.try_grow(1).unwrap();
            let result = reserve_array_buffers(data.clone(), &Arc::default(), &reserve);
            if cap == capacity {
                assert_eq!(reserve.size(), 0);
                assert_eq!(pool.reserved(), capacity);
                drop(result.unwrap());
            } else {
                assert!(matches!(result, Err(Error::Limit(_))));
            }
            drop(reserve);
            assert_eq!(pool.reserved(), 0);
        }
    }
}
