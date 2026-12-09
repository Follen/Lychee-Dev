//! Locale operations from the copy of ICU installed with Windows.
mod api;
use api::{Api, Close, Handle, Out, Status};
use std::{
    ffi::{CStr, CString},
    io,
    ops::Range,
    ptr::{null, null_mut},
};

pub struct Icu {
    api: Api,
}
pub struct DoctorReport {
    pub version: [u8; 4],
    pub library: &'static str,
}
pub fn doctor_report() -> io::Result<DoctorReport> {
    Ok(DoctorReport {
        version: Icu::load()?.version(),
        library: "System32\\icu.dll",
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NumberStyle {
    Decimal,
    Integer,
    Percent,
    Currency,
}
#[repr(i32)]
#[derive(Clone, Copy, Debug)]
pub enum CurrencyName {
    Symbol = 0,
    NarrowSymbol = 2,
    Long = 1,
    Formal = 3,
    Variant = 4,
}
#[repr(i32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DateStyle {
    None = -1,
    Short = 3,
    Medium = 2,
    Long = 1,
    Full = 0,
}
#[repr(i32)]
#[derive(Clone, Copy, Debug)]
pub enum Strength {
    Primary = 0,
    Secondary = 1,
    Tertiary = 2,
    Quaternary = 3,
    Identical = 15,
}
#[derive(Clone, Copy, Debug)]
pub enum Unit {
    Second,
    Minute,
    Hour,
    Day,
}
#[derive(Clone, Copy, Debug)]
pub struct DurationPart {
    pub unit: Unit,
    pub value: f64,
    pub fraction_digits: u8,
}
#[repr(i32)]
#[derive(Clone, Copy, Debug)]
pub enum Width {
    Wide,
    Short,
    Narrow,
}
#[derive(Clone, Copy, Debug)]
pub enum Whitespace {
    Keep,
    Locale,
    Strip,
}
pub type ParsedNumber = (f64, Option<String>);

struct Object(Handle, Close);
impl Drop for Object {
    fn drop(&mut self) {
        unsafe { (self.1)(self.0) }
    }
}
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s)
}
fn length(n: usize) -> io::Result<i32> {
    i32::try_from(n).map_err(|_| bad("ICU input too long"))
}
fn wide(s: &str) -> io::Result<Vec<u16>> {
    length(s.len())?;
    Ok(s.encode_utf16().collect())
}
fn decode(buf: &[u16]) -> io::Result<String> {
    String::from_utf16(buf).map_err(io::Error::other)
}
fn currency(code: &str) -> io::Result<[u16; 4]> {
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(bad("expected a three-letter currency code"));
    }
    let b = code.as_bytes();
    Ok([
        b[0].to_ascii_uppercase() as u16,
        b[1].to_ascii_uppercase() as u16,
        b[2].to_ascii_uppercase() as u16,
        0,
    ])
}

impl Icu {
    pub fn load() -> io::Result<Self> {
        Ok(Self { api: Api::load()? })
    }
    pub fn version(&self) -> [u8; 4] {
        let mut v = [0; 4];
        unsafe { (self.api.u_getVersion)(v.as_mut_ptr()) };
        v
    }
    pub fn error_name(&self, code: i32) -> String {
        unsafe { CStr::from_ptr((self.api.u_errorName)(code)) }
            .to_string_lossy()
            .into_owned()
    }
    fn check(&self, status: i32) -> io::Result<()> {
        if status > 0 {
            Err(io::Error::other(self.error_name(status)))
        } else {
            Ok(())
        }
    }
    fn open(&self, close: Close, open: impl FnOnce(Status) -> Handle) -> io::Result<Object> {
        let mut s = 0;
        let p = open(&mut s);
        let obj = (!p.is_null()).then(|| Object(p, close));
        self.check(s)?;
        obj.ok_or_else(|| io::Error::other("ICU returned a null object"))
    }
    fn string(&self, mut write: impl FnMut(Out, i32, Status) -> i32) -> io::Result<String> {
        let mut buf = vec![0; 128];
        loop {
            let mut s = 0;
            let n = write(buf.as_mut_ptr(), length(buf.len())?, &mut s);
            if s == 15 {
                buf.resize(
                    n.checked_add(1)
                        .filter(|&v| v > buf.len() as i32)
                        .ok_or_else(|| bad("invalid ICU output length"))?
                        as usize,
                    0,
                );
                continue;
            }
            self.check(s)?;
            return decode(
                buf.get(..n as usize)
                    .ok_or_else(|| bad("invalid ICU output length"))?,
            );
        }
    }
    fn locale(&self, input: &str) -> io::Result<CString> {
        let tag = if input.len() == 4
            && input.as_bytes()[..2].iter().all(u8::is_ascii_lowercase)
            && input.as_bytes()[2..].iter().all(u8::is_ascii_uppercase)
        {
            format!("{}-{}", &input[..2], &input[2..])
        } else {
            input.replace('_', "-")
        };
        let tag = CString::new(tag)?;
        let n = length(tag.as_bytes().len())?;
        if n == 0 {
            return Err(bad("empty locale"));
        }
        let mut data = vec![0u8; tag.as_bytes().len() + 128];
        let (mut s, mut used) = (0, 0);
        let out = unsafe {
            (self.api.uloc_forLanguageTag)(
                tag.as_ptr(),
                data.as_mut_ptr().cast(),
                length(data.len())?,
                &mut used,
                &mut s,
            )
        };
        self.check(s)?;
        if used != n || out < 0 || out as usize >= data.len() {
            return Err(bad("invalid locale"));
        }
        data.truncate(out as usize);
        Ok(CString::new(data)?)
    }
    fn number(&self, locale: &str, style: NumberStyle) -> io::Result<Object> {
        let loc = self.locale(locale)?;
        let a = &self.api;
        let kind = match style {
            NumberStyle::Decimal | NumberStyle::Integer => 1,
            NumberStyle::Currency => 2,
            NumberStyle::Percent => 3,
        };
        unsafe {
            let fmt = self.open(a.unum_close, |s| {
                (a.unum_open)(kind, null(), 0, loc.as_ptr(), null_mut(), s)
            })?;
            if style == NumberStyle::Integer {
                for (attr, val) in [(6, 0), (7, 0), (11, 4), (0, 1)] {
                    (a.unum_setAttribute)(fmt.0, attr, val);
                }
            }
            Ok(fmt)
        }
    }
    pub fn format_number(
        &self,
        locale: &str,
        style: NumberStyle,
        value: f64,
        code: Option<&str>,
    ) -> io::Result<String> {
        let fmt = self.number(locale, style)?;
        let a = &self.api;
        unsafe {
            if let Some(code) = code {
                let c = currency(code)?;
                let mut s = 0;
                (a.unum_setTextAttribute)(fmt.0, 5, c.as_ptr(), 3, &mut s);
                self.check(s)?;
            }
            self.string(|out, n, s| (a.unum_formatDouble)(fmt.0, value, out, n, null_mut(), s))
        }
    }
    pub fn parse_number(
        &self,
        locale: &str,
        style: NumberStyle,
        text: &str,
        with_currency: bool,
    ) -> io::Result<Option<ParsedNumber>> {
        let fmt = self.number(locale, style)?;
        let input = wide(text)?;
        let n = length(input.len())?;
        let (mut used, mut s, mut code) = (0, 0, [0u16; 4]);
        let value = unsafe {
            if with_currency {
                (self.api.unum_parseDoubleCurrency)(
                    fmt.0,
                    input.as_ptr(),
                    n,
                    &mut used,
                    code.as_mut_ptr(),
                    &mut s,
                )
            } else {
                (self.api.unum_parseDouble)(fmt.0, input.as_ptr(), n, &mut used, &mut s)
            }
        };
        if s == 9 {
            return Ok(None);
        }
        self.check(s)?;
        if used == 0 || used != n || !value.is_finite() {
            return Ok(None);
        }
        Ok(Some((
            value,
            with_currency.then(|| decode(&code[..3])).transpose()?,
        )))
    }
    fn known(&self, code: &[u16; 4]) -> io::Result<bool> {
        let mut s = 0;
        let known =
            unsafe { (self.api.ucurr_isAvailable)(code.as_ptr(), -f64::MAX, f64::MAX, &mut s) };
        self.check(s)?;
        Ok(known != 0)
    }
    pub fn currency_name(
        &self,
        locale: &str,
        code: &str,
        style: CurrencyName,
    ) -> io::Result<Option<String>> {
        let c = currency(code)?;
        if !self.known(&c)? {
            return Ok(None);
        }
        let loc = self.locale(locale)?;
        let (mut choice, mut n, mut s) = (0, 0, 0);
        unsafe {
            let p = (self.api.ucurr_getName)(
                c.as_ptr(),
                loc.as_ptr(),
                style as i32,
                &mut choice,
                &mut n,
                &mut s,
            );
            self.check(s)?;
            if p.is_null() || n < 0 {
                return Err(bad("invalid currency name"));
            }
            Ok(Some(decode(std::slice::from_raw_parts(p, n as usize))?))
        }
    }
    pub fn currency_fraction_digits(&self, code: &str) -> io::Result<Option<i32>> {
        let c = currency(code)?;
        if !self.known(&c)? {
            return Ok(None);
        }
        let mut s = 0;
        let n = unsafe { (self.api.ucurr_getDefaultFractionDigits)(c.as_ptr(), &mut s) };
        self.check(s)?;
        Ok(Some(n))
    }
    pub fn format_date_time(
        &self,
        locale: &str,
        ms: f64,
        date: DateStyle,
        time: DateStyle,
        zone: &str,
    ) -> io::Result<String> {
        if !ms.is_finite() {
            return Err(bad("invalid timestamp"));
        }
        let loc = self.locale(locale)?;
        let z = wide(zone)?;
        let a = &self.api;
        unsafe {
            self.string(|out, n, s| {
                (a.ucal_getCanonicalTimeZoneID)(z.as_ptr(), z.len() as i32, out, n, null_mut(), s)
            })?;
            if date == DateStyle::None && time == DateStyle::None {
                return Ok(String::new());
            }
            let fmt = self.open(a.udat_close, |s| {
                (a.udat_open)(
                    time as i32,
                    date as i32,
                    loc.as_ptr(),
                    z.as_ptr(),
                    z.len() as i32,
                    null(),
                    0,
                    s,
                )
            })?;
            self.string(|out, n, s| (a.udat_format)(fmt.0, ms, out, n, null_mut(), s))
        }
    }
    pub fn display_name(&self, target: &str, display: &str) -> io::Result<String> {
        let target = self.locale(target)?;
        let display = self.locale(display)?;
        self.string(|out, n, s| unsafe {
            (self.api.uloc_getDisplayName)(target.as_ptr(), display.as_ptr(), out, n, s)
        })
    }
    pub fn format_duration_units(
        &self,
        locale: &str,
        parts: &[DurationPart],
        width: Width,
        whitespace: Whitespace,
    ) -> io::Result<String> {
        if !(1..=4).contains(&parts.len()) {
            return Err(bad("expected one to four duration parts"));
        }
        let loc = self.locale(locale)?;
        let a = &self.api;
        let lang = loc
            .to_bytes()
            .split(|&b| b == b'_')
            .next()
            .unwrap_or_default();
        let strip = match whitespace {
            Whitespace::Keep => false,
            Whitespace::Strip => true,
            Whitespace::Locale => lang != b"de" && lang != b"ru",
        };
        let mut texts = Vec::new();
        unsafe {
            for p in parts {
                if !p.value.is_finite() || p.value < 0. || !matches!(p.fraction_digits, 0 | 3) {
                    return Err(bad("invalid duration value or precision"));
                }
                let unit = match p.unit {
                    Unit::Second => "second",
                    Unit::Minute => "minute",
                    Unit::Hour => "hour",
                    Unit::Day => "day",
                };
                let style = match width {
                    Width::Wide => "full-name",
                    Width::Narrow => "narrow",
                    Width::Short => "short",
                };
                let precision = if p.fraction_digits == 3 {
                    ".###"
                } else {
                    "precision-integer"
                };
                let skel = wide(&format!(
                    "measure-unit/duration-{unit} unit-width-{style} group-off {precision}"
                ))?;
                let fmt = self.open(a.unumf_close, |s| {
                    (a.unumf_openForSkeletonAndLocale)(
                        skel.as_ptr(),
                        skel.len() as i32,
                        loc.as_ptr(),
                        s,
                    )
                })?;
                let result = self.open(a.unumf_closeResult, |s| (a.unumf_openResult)(s))?;
                let mut s = 0;
                (a.unumf_formatDouble)(fmt.0, p.value, result.0, &mut s);
                self.check(s)?;
                let mut text =
                    self.string(|out, n, s| (a.unumf_resultToString)(result.0, out, n, s))?;
                if strip {
                    text.retain(|c| !c.is_whitespace());
                }
                texts.push(wide(&text)?);
            }
            let list = self.open(a.ulistfmt_close, |s| {
                (a.ulistfmt_openForType)(loc.as_ptr(), 2, width as i32, s)
            })?;
            let ptrs: Vec<_> = texts.iter().map(|t| t.as_ptr()).collect();
            let lens: Vec<_> = texts.iter().map(|t| t.len() as i32).collect();
            self.string(|out, n, s| {
                (a.ulistfmt_format)(
                    list.0,
                    ptrs.as_ptr(),
                    lens.as_ptr(),
                    texts.len() as i32,
                    out,
                    n,
                    s,
                )
            })
        }
    }
    pub fn transliterate(&self, text: &str, id: &str) -> io::Result<String> {
        if id.is_empty() || id.contains('\0') {
            return Err(bad("invalid transliterator ID"));
        }
        let src = wide(text)?;
        let id = wide(id)?;
        let a = &self.api;
        unsafe {
            let trans = self.open(a.utrans_close, |s| {
                (a.utrans_openU)(id.as_ptr(), id.len() as i32, 0, null(), 0, null_mut(), s)
            })?;
            let mut capacity = src
                .len()
                .checked_add(1)
                .ok_or_else(|| bad("input too long"))?;
            loop {
                let cap = length(capacity)?;
                let mut buf = src.clone();
                buf.resize(capacity, 0);
                let mut n = src.len() as i32;
                let mut limit = n;
                let mut s = 0;
                (a.utrans_transUChars)(
                    trans.0,
                    buf.as_mut_ptr(),
                    &mut n,
                    cap,
                    0,
                    &mut limit,
                    &mut s,
                );
                if s == 15 {
                    capacity = capacity.saturating_mul(2).max(n as usize + 1);
                    continue;
                }
                self.check(s)?;
                return decode(
                    buf.get(..n as usize)
                        .ok_or_else(|| bad("invalid transformed length"))?,
                );
            }
        }
    }
    /// Non-overlapping UTF-8 byte ranges suitable for slicing the original text.
    pub fn find_matches(
        &self,
        locale: &str,
        text: &str,
        pattern: &str,
        strength: Strength,
    ) -> io::Result<Vec<Range<usize>>> {
        let loc = self.locale(locale)?;
        let src = wide(text)?;
        let needle = wide(pattern)?;
        if src.is_empty() || needle.is_empty() {
            return Ok(Vec::new());
        }
        let a = &self.api;
        unsafe {
            let col = self.open(a.ucol_close, |s| (a.ucol_open)(loc.as_ptr(), s))?;
            let mut s = 0;
            (a.ucol_setStrength)(col.0, strength as i32);
            (a.ucol_setAttribute)(col.0, 4, 17, &mut s);
            self.check(s)?;
            let search = self.open(a.usearch_close, |s| {
                (a.usearch_openFromCollator)(
                    needle.as_ptr(),
                    needle.len() as i32,
                    src.as_ptr(),
                    src.len() as i32,
                    col.0,
                    null_mut(),
                    s,
                )
            })?;
            let mut positions = vec![None; src.len() + 1];
            let mut offset = 0;
            for (byte, ch) in text.char_indices() {
                positions[offset] = Some(byte);
                offset += ch.len_utf16();
            }
            positions[offset] = Some(text.len());
            let mut matches = Vec::new();
            let mut start = (a.usearch_first)(search.0, &mut s);
            let mut previous = -1;
            loop {
                self.check(s)?;
                if start == -1 {
                    break;
                }
                let len = (a.usearch_getMatchedLength)(search.0);
                let end = start
                    .checked_add(len)
                    .ok_or_else(|| bad("invalid search range"))?;
                if start <= previous || len <= 0 {
                    return Err(bad("invalid search progress"));
                }
                let at = |i: i32| {
                    positions
                        .get(i as usize)
                        .copied()
                        .flatten()
                        .ok_or_else(|| bad("invalid search boundary"))
                };
                matches.push(at(start)?..at(end)?);
                previous = end - 1;
                start = (a.usearch_next)(search.0, &mut s);
            }
            Ok(matches)
        }
    }
}
