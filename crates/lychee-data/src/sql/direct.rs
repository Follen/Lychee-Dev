use super::*;
use crate::db2::Table;
use arrow::array::Int64Array;
use datafusion_sql::sqlparser::{
    dialect::GenericDialect,
    keywords::Keyword,
    tokenizer::{Token, Tokenizer},
};

/// Only terminal DB2 scans and metadata counts can execute without an operator pipeline.
#[derive(Debug)]
pub(super) struct DirectScan {
    table: String,
    effective: bool,
    count: bool,
    scan: Scan,
    ranges: Vec<(u64, u64)>,
    schema: SchemaRef,
    count_batch: std::sync::OnceLock<RecordBatch>,
}

struct Tokens<'a>(&'a [Token]);

impl<'a> Tokens<'a> {
    fn take(&mut self, token: &Token) -> bool {
        if self.0.first() != Some(token) {
            return false;
        }
        self.0 = &self.0[1..];
        true
    }

    fn keyword(&mut self, keyword: Keyword) -> bool {
        if !matches!(self.0.first(), Some(Token::Word(w)) if w.keyword == keyword && w.quote_style.is_none())
        {
            return false;
        }
        self.0 = &self.0[1..];
        true
    }

    fn ident(&mut self) -> Option<&'a str> {
        let (Token::Word(w), rest) = self.0.split_first()? else {
            return None;
        };
        if w.quote_style.is_some()
            || !w.value.is_ascii()
            || !matches!(
                w.keyword,
                Keyword::NoKeyword | Keyword::ID | Keyword::NAME | Keyword::VALUE | Keyword::STATIC
            )
        {
            return None;
        }
        self.0 = rest;
        Some(&w.value)
    }

    fn number(&mut self) -> Option<i64> {
        let (Token::Number(value, false), rest) = self.0.split_first()? else {
            return None;
        };
        self.0 = rest;
        value.parse().ok()
    }
}

impl DirectScan {
    fn parse(engine: &Engine, text: &str) -> Option<Self> {
        if text.len() > 8192 || !text.trim_start().get(..6)?.eq_ignore_ascii_case("select") {
            return None;
        }
        let mut items = Tokenizer::new(&GenericDialect {}, text).tokenize().ok()?;
        items.retain(|t| !matches!(t, Token::Whitespace(_)));
        let mut t = Tokens(&items);
        t.keyword(Keyword::SELECT).then_some(())?;
        let count = t.keyword(Keyword::COUNT);
        let mut names = Vec::new();
        let mut count_name = "count(Int64(1))".to_owned();
        if count {
            (t.take(&Token::LParen) && t.take(&Token::Mul) && t.take(&Token::RParen))
                .then_some(())?;
            if t.keyword(Keyword::AS) {
                count_name = t.ident()?.to_ascii_lowercase();
            }
        } else if !t.take(&Token::Mul) {
            loop {
                names.push(t.ident()?);
                if !t.take(&Token::Comma) {
                    break;
                }
            }
        }
        t.keyword(Keyword::FROM).then_some(())?;
        let first = t.ident()?;
        let (table, effective) = if t.take(&Token::Period) {
            let effective = if first.eq_ignore_ascii_case("static") {
                false
            } else if first.eq_ignore_ascii_case("effective") {
                true
            } else {
                return None;
            };
            (t.ident()?, effective)
        } else {
            (first, engine.default_effective)
        };
        let definition = engine.catalog.definition(table)?;
        let projection = if names.is_empty() && !count {
            (0..definition.fields.len()).collect()
        } else {
            names
                .into_iter()
                .map(|name| definition.column(name))
                .collect::<Option<Vec<_>>>()?
        };
        let mut physical = projection.clone();
        physical.sort_unstable();
        if physical.windows(2).any(|p| p[0] == p[1]) {
            return None;
        }
        let mut ranges = Vec::new();
        let mut ids = None;
        if !count && t.keyword(Keyword::WHERE) {
            let id = &definition.fields[definition.identity()?];
            // Effective IDs can exceed the signed SQL literal's domain.
            if effective || id.kind != crate::dbd::Kind::Uint {
                return None;
            }
            let (mut lo, mut hi) = (0_u64, u64::MAX);
            loop {
                if !t.ident()?.eq_ignore_ascii_case(&id.name) {
                    return None;
                }
                if t.keyword(Keyword::BETWEEN) {
                    lo = lo.max(u64::try_from(t.number()?).ok()?);
                    t.keyword(Keyword::AND).then_some(())?;
                    hi = hi.min(u64::try_from(t.number()?).ok()?);
                    if t.keyword(Keyword::AND) {
                        continue;
                    }
                    break;
                }
                let (op, rest) = t.0.split_first()?;
                t.0 = rest;
                let n = u64::try_from(t.number()?).ok()?;
                match op {
                    Token::Eq => {
                        lo = lo.max(n);
                        hi = hi.min(n);
                    }
                    Token::Gt => lo = lo.max(n + 1),
                    Token::GtEq => lo = lo.max(n),
                    Token::Lt => hi = hi.min(n.checked_sub(1)?),
                    Token::LtEq => hi = hi.min(n),
                    _ => return None,
                }
                if !t.keyword(Keyword::AND) {
                    break;
                }
            }
            if lo > hi {
                return None;
            }
            if lo == hi {
                ids = Some(vec![lo]);
            } else {
                ranges.push((lo, hi));
            }
        }
        let limit = if !count && t.keyword(Keyword::LIMIT) {
            let n = usize::try_from(t.number()?).ok()?;
            if n == 0 {
                return None;
            }
            Some(n)
        } else {
            None
        };
        t.take(&Token::SemiColon);
        if !t.0.is_empty() {
            return None;
        }
        let schema = if count {
            Schema::new(vec![Field::new(count_name, DataType::Int64, true)])
        } else {
            Schema::new(
                projection
                    .iter()
                    .map(|&i| {
                        let f = &definition.fields[i];
                        f.arrow().with_name(f.name.to_ascii_lowercase())
                    })
                    .collect::<Vec<_>>(),
            )
        };
        Some(Self {
            table: table.to_ascii_lowercase(),
            effective,
            count,
            scan: Scan {
                projection: Some(projection),
                ids,
                limit,
            },
            ranges,
            schema: Arc::new(schema),
            count_batch: Default::default(),
        })
    }

    fn execute(&self, db: &Table, memory: usize, max_rows: usize, gaps: bool) -> Result<Output> {
        let mut report = ScanReport {
            table: self.table.clone(),
            effective: self.effective,
            scan: self.scan.clone(),
            id_ranges: self.ranges.clone(),
            gap_summary: db.metadata().gap_summary.clone(),
            gaps: if gaps {
                db.metadata().gaps.clone()
            } else {
                vec![]
            },
            rows: 0,
            cells: 0,
        };
        if let Some(p) = &mut report.scan.projection {
            p.sort_unstable();
        }
        let batches = if self.count {
            let rows = db.unfiltered_row_count(self.effective);
            if max_rows == 0 {
                return Err(Error::Limit("SQL result rows"));
            }
            report.rows = rows;
            // A prepared count reads immutable table metadata. The one-cell
            // Arrow representation has the same lifetime as the prepared scan.
            let batch = if let Some(batch) = self.count_batch.get() {
                batch
            } else {
                let batch = RecordBatch::try_new(
                    Arc::clone(&self.schema),
                    vec![Arc::new(Int64Array::from(vec![rows as i64]))],
                )?;
                self.count_batch.get_or_init(|| batch)
            };
            vec![batch.clone()]
        } else {
            let pool: Arc<dyn MemoryPool> = Arc::new(StrictMemoryPool::new(memory));
            let budget = MemoryConsumer::new("SQL returned batches").register(&pool);
            let batches = db.collect_batches(
                &self.scan,
                &self.ranges,
                self.effective,
                &self.schema,
                &budget,
                max_rows,
            )?;
            report.rows = batches.iter().map(RecordBatch::num_rows).sum();
            report.cells = report.rows * self.schema.fields.len();
            batches
        };
        Ok(Output {
            schema: Arc::clone(&self.schema),
            batches,
            scans: vec![report],
        })
    }
}

impl Engine {
    pub(super) async fn direct(&self, query: &Query, gaps: bool) -> Result<Option<Output>> {
        // Let DataFusion arbitrate tightly budgeted queries and all parameter coercions.
        if !query.parameters.is_empty() || query.memory_bytes < 65536 {
            return Ok(None);
        }
        let cached = self
            .last_scan
            .lock()
            .map_err(|_| Error::Invalid("SQL scan cache lock"))?
            .as_ref()
            .filter(|(sql, _)| sql == &query.text)
            .map(|(_, scan)| Arc::clone(scan));
        let scan = if let Some(scan) = cached {
            scan
        } else {
            let Some(scan) = DirectScan::parse(self, &query.text) else {
                return Ok(None);
            };
            let scan = Arc::new(scan);
            *self
                .last_scan
                .lock()
                .map_err(|_| Error::Invalid("SQL scan cache lock"))? =
                Some((query.text.clone(), Arc::clone(&scan)));
            scan
        };
        let (memory, max_rows) = (query.memory_bytes, query.max_rows);
        let point_rows = scan.scan.ids.as_ref().map(Vec::len).or_else(|| {
            scan.ranges
                .first()
                .map(|(lo, hi)| hi.saturating_sub(*lo).saturating_add(1) as usize)
        });
        let bounded = scan
            .scan
            .limit
            .unwrap_or(usize::MAX)
            .min(point_rows.unwrap_or(usize::MAX));
        if (scan.count || bounded.saturating_mul(scan.schema.fields.len()) <= 256)
            && let Some(table) = self.catalog.opened(&scan.table)
        {
            return scan.execute(&table, memory, max_rows, gaps).map(Some);
        }
        let catalog = Arc::clone(&self.catalog);
        tokio::task::spawn_blocking(move || {
            let table = catalog.table(&scan.table)?;
            scan.execute(&table, memory, max_rows, gaps).map(Some)
        })
        .await
        .map_err(|_| Error::Invalid("SQL scan worker"))?
    }
}
