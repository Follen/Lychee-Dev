//! WoWDBDefs parsing and exact schema selection.

use crate::{Error, Result};
use arrow::datatypes::{DataType, Field as ArrowField, Schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Logical field type before physical WDC compression is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Int,
    Uint,
    Float,
    String,
    Locstring,
}

/// Destination of a DBD foreign key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForeignKey {
    pub table: String,
    pub column: String,
}

/// Column as stored in one selected layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    pub foreign_key: Option<ForeignKey>,
    pub verified: bool,
    pub bits: u8,
    pub elements: Option<usize>,
    pub identity: bool,
    pub inline: bool,
    pub relation: bool,
}

impl Field {
    pub(crate) fn signed_id(&self, raw: u64) -> Result<i64> {
        signed_id(raw, self.bits)
    }

    pub(crate) fn record_id(&self, value: i128) -> Option<u64> {
        if self.kind == Kind::Uint {
            return u64::try_from(value).ok();
        }
        let raw = u64::try_from(if value < 0 {
            (1_i128 << self.bits) + value
        } else {
            value
        })
        .ok()?;
        (i128::from(self.signed_id(raw).ok()?) == value).then_some(raw)
    }

    pub(crate) fn scalar_type(&self) -> DataType {
        match self.kind {
            Kind::Int => DataType::Int64,
            Kind::Uint => DataType::UInt64,
            Kind::Float => DataType::Float64,
            Kind::String | Kind::Locstring => DataType::Utf8,
        }
    }

    pub(crate) fn arrow(&self) -> ArrowField {
        let scalar = self.scalar_type();
        let data_type = match self.elements {
            None => scalar,
            Some(_) => DataType::List(Arc::new(ArrowField::new("item", scalar, true))),
        };
        ArrowField::new(&self.name, data_type, !self.identity)
    }
}

pub(crate) fn signed_id(raw: u64, bits: u8) -> Result<i64> {
    if u128::from(raw) < 1_u128 << bits {
        Ok(crate::binary::sign_extend(raw, bits.into()))
    } else {
        // External record IDs can exceed a narrow field's storage width.
        i64::try_from(raw).map_err(|_| Error::Invalid("signed DB2 ID"))
    }
}

/// DBD schema in the declaration's physical field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Definition {
    pub fields: Vec<Field>,
}

impl Definition {
    /// Get the ID column index, when present.
    pub fn identity(&self) -> Option<usize> {
        self.fields.iter().position(|f| f.identity)
    }

    /// Resolve field names case-insensitively.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.fields
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// Build the Arrow schema for the given projection in the requested order.
    pub fn arrow_schema(&self, projection: Option<&[usize]>) -> Result<Schema> {
        Ok(Schema::new(
            self.project(projection)?
                .map(Field::arrow)
                .collect::<Vec<_>>(),
        ))
    }

    pub(crate) fn project<'a>(
        &'a self,
        projection: Option<&'a [usize]>,
    ) -> Result<impl Iterator<Item = &'a Field> + 'a> {
        if projection.is_some_and(|p| p.iter().any(|&idx| idx >= self.fields.len())) {
            return Err(Error::Invalid("DB2 projection index"));
        }
        Ok((0..projection.map_or(self.fields.len(), <[usize]>::len))
            .map(move |i| &self.fields[projection.map_or(i, |p| p[i])]))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        let mut identities = 0;
        let mut elements = 0usize;
        for f in &self.fields {
            identities += usize::from(f.identity);
            elements = elements
                .checked_add(f.elements.unwrap_or(1))
                .ok_or(Error::Limit("DBD elements"))?;
            let integer = matches!(f.kind, Kind::Int | Kind::Uint);
            if f.name.is_empty()
                || !names.insert(f.name.to_ascii_lowercase())
                || !matches!(f.bits, 8 | 16 | 32 | 64)
                || (f.kind == Kind::Float && f.bits != 32)
                || f.elements == Some(0)
                || ((f.identity || !f.inline) && (!integer || f.elements.is_some()))
                || (!f.inline && !f.identity && !f.relation)
            {
                return Err(Error::Invalid("DBD field definition"));
            }
        }
        if identities > 1 || self.fields.is_empty() {
            return Err(Error::Invalid("DBD definition"));
        }
        if elements > 65_536 {
            return Err(Error::Limit("DBD elements"));
        }
        Ok(())
    }
}

type Build = [u32; 4];

/// One group of layout hashes and build ranges sharing a field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Variant {
    pub layouts: Vec<u32>,
    pub builds: Vec<(Build, Build)>,
    pub definition: Definition,
}

/// All schema variants in one DBD document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Document {
    pub variants: Vec<Variant>,
}

impl Document {
    /// Resolve a trailing build number only when one explicit version owns it.
    pub fn select_explicit_build_number(
        &self,
        build_number: u32,
    ) -> Result<([u32; 4], &Definition)> {
        let mut found = None;
        for variant in &self.variants {
            for build in variant.builds.iter().flat_map(|&(low, high)| [low, high]) {
                if build[3] == build_number {
                    let candidate = (build, &variant.definition);
                    if found.is_some_and(|previous| previous != candidate) {
                        return Err(Error::Invalid("ambiguous DBD build"));
                    }
                    found = Some(candidate);
                }
            }
        }
        let (build, definition) =
            found.ok_or_else(|| Error::Missing(format!("explicit DBD build {build_number}")))?;
        definition.validate()?;
        Ok((build, definition))
    }

    /// Choose an explicit matching layout first, falling back to an exact build or range.
    pub fn select(&self, layout: Option<u32>, build: Option<&str>) -> Result<&Definition> {
        if let Some(layout) = layout {
            let mut candidates = self.variants.iter().filter(|v| v.layouts.contains(&layout));
            if let Some(first) = candidates.next() {
                if candidates.any(|v| v.definition != first.definition) {
                    return Err(Error::Invalid("ambiguous DBD layout"));
                }
                first.definition.validate()?;
                return Ok(&first.definition);
            }
        }
        if build.is_some_and(|value| value.trim().is_empty()) {
            return Err(Error::Missing(
                "matching DBD layout; provide an a.b.c.d build version".into(),
            ));
        }
        if let Some(build) = build {
            let build = parse_build(build)?;
            for explicit in [true, false] {
                let mut candidates = self.variants.iter().filter(|v| {
                    v.builds.iter().any(|&(low, high)| {
                        (low == high) == explicit && low <= build && build <= high
                    })
                });
                if let Some(first) = candidates.next() {
                    if candidates.any(|v| v.definition != first.definition) {
                        return Err(Error::Invalid("ambiguous DBD build"));
                    }
                    first.definition.validate()?;
                    return Ok(&first.definition);
                }
            }
        }
        Err(Error::Missing("matching DBD layout or build".to_owned()))
    }
}

pub(crate) fn parse_build(text: &str) -> Result<Build> {
    let mut build = [0; 4];
    let mut parts = text.trim().split('.');
    for n in &mut build {
        *n = number(parts.next().ok_or(Error::Invalid("DBD build"))?)?;
    }
    if parts.next().is_some() {
        return Err(Error::Invalid("DBD build"));
    }
    Ok(build)
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T> {
    text.parse().map_err(|_| Error::Invalid("DBD number"))
}

fn kind(text: &str) -> Result<Kind> {
    match text {
        "int" => Ok(Kind::Int),
        "uint" => Ok(Kind::Uint),
        "float" => Ok(Kind::Float),
        "string" => Ok(Kind::String),
        "locstring" => Ok(Kind::Locstring),
        _ => Err(Error::Unsupported("DBD column type")),
    }
}

fn column(line: &str) -> Result<Field> {
    let (ty, name) = line
        .split_once(char::is_whitespace)
        .ok_or(Error::Invalid("DBD column"))?;
    let (ty, foreign_key) = if let Some((ty, fk)) = ty.split_once('<') {
        let (table, column) = fk
            .strip_suffix('>')
            .and_then(|fk| fk.split_once("::"))
            .ok_or(Error::Invalid("DBD foreign key"))?;
        (
            ty,
            Some(ForeignKey {
                table: table.to_owned(),
                column: column.to_owned(),
            }),
        )
    } else {
        (ty, None)
    };
    let name = name.trim();
    let verified = !name.ends_with('?');
    Ok(Field {
        name: name.trim_end_matches('?').to_owned(),
        kind: kind(ty)?,
        foreign_key,
        verified,
        bits: 32,
        elements: None,
        identity: false,
        inline: true,
        relation: false,
    })
}

fn layout_field(line: &str, columns: &BTreeMap<String, Field>) -> Result<Field> {
    let (annotations, line) = if let Some(line) = line.strip_prefix('$') {
        line.split_once('$')
            .ok_or(Error::Invalid("DBD annotations"))?
    } else {
        ("", line)
    };
    let (line, elements) = if let Some((line, count)) = line.split_once('[') {
        (
            line,
            Some(number(
                count.strip_suffix(']').ok_or(Error::Invalid("DBD array"))?,
            )?),
        )
    } else {
        (line, None)
    };
    let (name, width) = if let Some((name, width)) = line.split_once('<') {
        (
            name,
            Some(width.strip_suffix('>').ok_or(Error::Invalid("DBD width"))?),
        )
    } else {
        (line, None)
    };
    let mut field = columns
        .get(name)
        .cloned()
        .ok_or_else(|| Error::Missing(format!("DBD column {name}")))?;
    field.elements = elements;
    if let Some(width) = width {
        let unsigned = width.starts_with('u');
        field.bits = number(width.trim_start_matches(['u', 'f']))?;
        if unsigned && field.kind == Kind::Int {
            field.kind = Kind::Uint;
        }
    }
    for annotation in annotations
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        match annotation {
            "id" => field.identity = true,
            "relation" => field.relation = true,
            "noninline" => field.inline = false,
            _ => return Err(Error::Unsupported("DBD annotation")),
        }
    }
    Ok(field)
}

/// Parse WoWDBDefs column declarations and layout/build variants.
pub fn parse(text: &str) -> Result<Document> {
    if text.len() > 4 << 20 {
        return Err(Error::Limit("DBD document"));
    }
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default().trim())
        .filter(|line| !line.is_empty() && !line.starts_with("COMMENT"));
    if lines.next() != Some("COLUMNS") {
        return Err(Error::Invalid("DBD COLUMNS header"));
    }
    let mut columns = BTreeMap::new();
    let mut variants = Vec::new();
    let mut variant = Variant {
        layouts: Vec::new(),
        builds: Vec::new(),
        definition: Definition { fields: Vec::new() },
    };
    let mut in_columns = true;
    for line in lines {
        if let Some((label, values)) = line.split_once(char::is_whitespace)
            && matches!(label, "LAYOUT" | "BUILD")
        {
            in_columns = false;
            if !variant.definition.fields.is_empty() {
                variants.push(Variant {
                    layouts: std::mem::take(&mut variant.layouts),
                    builds: std::mem::take(&mut variant.builds),
                    definition: Definition {
                        fields: std::mem::take(&mut variant.definition.fields),
                    },
                });
            }
            for value in values.split(',').map(str::trim) {
                if label == "LAYOUT" {
                    if value.len() != 8 {
                        return Err(Error::Invalid("DBD layout hash"));
                    }
                    variant.layouts.push(
                        u32::from_str_radix(value, 16)
                            .map_err(|_| Error::Invalid("DBD layout hash"))?,
                    );
                } else {
                    let (low, high) = value.split_once('-').unwrap_or((value, value));
                    let (low, high) = (parse_build(low)?, parse_build(high)?);
                    if low > high {
                        return Err(Error::Invalid("DBD build range"));
                    }
                    variant.builds.push((low, high));
                }
            }
        } else if in_columns {
            let field = column(line)?;
            if columns.insert(field.name.clone(), field).is_some() {
                return Err(Error::Invalid("duplicate DBD column"));
            }
        } else {
            variant
                .definition
                .fields
                .push(layout_field(line, &columns)?);
        }
    }
    if in_columns {
        return Err(Error::Invalid("missing DBD layout"));
    }
    if variant.definition.fields.is_empty() {
        return Err(Error::Invalid("DBD definition"));
    }
    variants.push(variant);
    Ok(Document { variants })
}
