//! Bounded, read-only PE and Lua mailbox access.

use crate::{
    delivery::VERSION,
    invalid,
    protocol::{
        Bootstrap, Diagnostic, InputSample, MAX_BODY, Mailbox, MailboxState, Receipt, ReceiptHead,
        ReceiptState, SCHEMA, Token, checksum,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    ops::Range,
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::WindowsProcessMemory;

const PAGE: u64 = 4096;
const SCAN_CHUNK: usize = 2 * 1024 * 1024;
const TEXT_LIMIT: u64 = 128 * 1024 * 1024;
const HEADER_LIMIT: u64 = 1024 * 1024;
const MAX_ROOTS: usize = 256;
const MAX_GAPS: usize = 4096;
const MAX_SCAN_READS: usize = 262_144;
const MAX_READS: usize = 512;
const MAX_READ_BYTES: usize = 1024 * 1024;
const BOOTSTRAP_SCHEMA: &str = "Lycheedev mailbox protocol v1";

/// Read a contiguous prefix. A result of zero means no bytes were readable.
pub trait MemoryReader {
    fn read(&self, address: u64, output: &mut [u8]) -> io::Result<usize>;
}

/// Sparse memory for deterministic offline reads and simulated gaps.
#[derive(Debug, Default)]
pub struct MockMemory {
    pages: BTreeMap<u64, Vec<u8>>,
}

impl MockMemory {
    pub fn map(&mut self, address: u64, bytes: impl Into<Vec<u8>>) {
        self.pages.insert(address, bytes.into());
    }
}

impl MemoryReader for MockMemory {
    fn read(&self, address: u64, output: &mut [u8]) -> io::Result<usize> {
        let Some((&start, bytes)) = self.pages.range(..=address).next_back() else {
            return Ok(0);
        };
        let offset = usize::try_from(address - start).unwrap_or(usize::MAX);
        let Some(bytes) = bytes.get(offset..) else {
            return Ok(0);
        };
        let count = bytes.len().min(output.len());
        output[..count].copy_from_slice(&bytes[..count]);
        Ok(count)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScanEvidence {
    pub scan_complete: bool,
    pub gaps: Vec<Range<u64>>,
    pub omitted_gaps: usize,
    pub pattern_matches: usize,
    pub rejected_matches: usize,
    pub candidate_roots: Vec<u64>,
    pub validated_roots: Vec<u64>,
    pub candidate_limit_reached: bool,
    pub read_limit_reached: bool,
}

impl ScanEvidence {
    pub fn ambiguous(&self) -> bool {
        self.validated_roots.len() > 1
    }
}

#[derive(Debug, Clone)]
struct Section {
    addresses: Range<u64>,
    flags: u32,
    text: bool,
}

const EXEC: u32 = 0x20000000;
const READ: u32 = 0x40000000;
const WRITE: u32 = 0x80000000;

fn add(base: u64, offset: u64) -> io::Result<u64> {
    base.checked_add(offset)
        .ok_or_else(|| invalid("address range overflow"))
}

fn exact(memory: &dyn MemoryReader, address: u64, output: &mut [u8]) -> io::Result<()> {
    add(address, output.len() as u64)?;
    let mut done = 0;
    while done < output.len() {
        let count = memory.read(address + done as u64, &mut output[done..])?;
        if count == 0 || count > output.len() - done {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unreadable memory",
            ));
        }
        done += count;
    }
    Ok(())
}

fn le16(buf: &[u8]) -> u16 {
    u16::from_le_bytes([buf[0], buf[1]])
}
fn le32(buf: &[u8]) -> u32 {
    u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]])
}
fn le64(buf: &[u8]) -> u64 {
    u64::from_le_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ])
}

fn sections(memory: &dyn MemoryReader, base: u64, image_size: u64) -> io::Result<Vec<Section>> {
    add(base, image_size)?;
    if !(64..=1 << 32).contains(&image_size) {
        return Err(invalid("PE image size"));
    }
    let mut dos = [0; 64];
    exact(memory, base, &mut dos)?;
    let nt = u64::from(le32(&dos[60..]));
    if &dos[..2] != b"MZ" || !(64..HEADER_LIMIT).contains(&nt) || nt + 26 > image_size {
        return Err(invalid("PE DOS header"));
    }
    // Live WoW clients transform unrelated COFF/optional header fields (such as
    // Machine and SizeOfHeaders) in memory. Validate only the fields that locate
    // and bound the PE32+ section table against the OS-reported module size.
    let mut header = [0; 26];
    exact(memory, add(base, nt)?, &mut header)?;
    let count = usize::from(le16(&header[6..]));
    let optional_size = u64::from(le16(&header[20..]));
    let table = nt + 24 + optional_size;
    let table_end = table
        .checked_add(count as u64 * 40)
        .ok_or_else(|| invalid("PE image layout"))?;
    if &header[..4] != b"PE\0\0"
        || !(1..=96).contains(&count)
        || optional_size < 112
        || le16(&header[24..]) != 0x20b
        || table_end > image_size.min(HEADER_LIMIT)
    {
        return Err(invalid("PE image layout"));
    }
    let mut table_bytes = vec![0; count * 40];
    exact(memory, add(base, table)?, &mut table_bytes)?;
    let mut out: Vec<Section> = Vec::with_capacity(count);
    for bytes in table_bytes.as_chunks::<40>().0 {
        let offset = u64::from(le32(&bytes[12..]));
        let length = u64::from(le32(&bytes[8..]));
        if offset < table_end || length == 0 || offset + length > image_size {
            return Err(invalid("PE section range"));
        }
        let addresses = base + offset..base + offset + length;
        if out
            .iter()
            .any(|s| addresses.start < s.addresses.end && s.addresses.start < addresses.end)
        {
            return Err(invalid("overlapping PE sections"));
        }
        out.push(Section {
            addresses,
            flags: le32(&bytes[36..]),
            text: &bytes[..8] == b".text\0\0\0",
        });
    }
    Ok(out)
}

const PATTERNS: [&str; 3] = [
    "48 8b 3d ?? ?? ?? ?? 48 8b 1d ?? ?? ?? ?? 48 8b cf 44 8b 05 ?? ?? ?? ?? 48 8b d3 e8 ?? ?? ?? ?? 8b 05 ?? ?? ?? ?? 83 c0 01 89 05 ?? ?? ?? ?? 74 ?? 83 3d ?? ?? ?? ?? 00 75 ??",
    "48 8b 1d ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 48 8b cb 4c 8b 38 e8 ?? ?? ?? ?? 49 8b d7 48 8b cb 44 8b 40 08 e8 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ??",
    "48 8b 1d ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 48 8b cb 48 8b 28 e8 ?? ?? ?? ?? 48 8b d5 48 8b cb 44 8b 40 08 e8 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ??",
];

#[derive(Debug, Clone)]
struct Anchor {
    address: u64,
    bytes: Vec<u8>,
}

struct Scan {
    evidence: ScanEvidence,
    roots: BTreeMap<u64, Anchor>,
}

fn scan(memory: &dyn MemoryReader, base: u64, size: u64) -> io::Result<Scan> {
    let sections = sections(memory, base, size)?;
    let mut text = sections.iter().filter(|s| s.text);
    let text = text
        .next()
        .filter(|s| {
            s.flags & (EXEC | READ) == (EXEC | READ)
                && s.addresses.end - s.addresses.start <= TEXT_LIMIT
        })
        .ok_or_else(|| invalid("invalid PE .text section"))?
        .addresses
        .clone();
    if sections.iter().filter(|s| s.text).count() != 1 {
        return Err(invalid("multiple PE .text sections"));
    }
    let patterns: Vec<Vec<_>> = PATTERNS
        .iter()
        .map(|pattern| {
            pattern
                .split_ascii_whitespace()
                .map(|byte| u8::from_str_radix(byte, 16).ok())
                .collect()
        })
        .collect();
    let overlap = patterns.iter().map(Vec::len).max().unwrap_or(1) - 1;
    // Longest fixed literal sub-slices for SIMD pre-filtering:
    // Pattern 0 at offset 14: 48 8b cf 44 8b 05
    // Patterns 1 & 2 at offset 29: 48 8b cb 44 8b 40 08 e8
    const ANCHOR_0_OFFSET: usize = 14;
    const ANCHOR_0: &[u8] = &[0x48, 0x8b, 0xcf, 0x44, 0x8b, 0x05];
    const ANCHOR_12_OFFSET: usize = 29;
    const ANCHOR_12: &[u8] = &[0x48, 0x8b, 0xcb, 0x44, 0x8b, 0x40, 0x08, 0xe8];
    debug_assert!(
        ANCHOR_0
            .iter()
            .enumerate()
            .all(|(i, &b)| patterns[0][ANCHOR_0_OFFSET + i] == Some(b))
    );
    debug_assert!(ANCHOR_12.iter().enumerate().all(|(i, &b)| {
        patterns[1][ANCHOR_12_OFFSET + i] == Some(b) && patterns[2][ANCHOR_12_OFFSET + i] == Some(b)
    }));
    let finder0 = memchr::memmem::Finder::new(ANCHOR_0);
    let finder12 = memchr::memmem::Finder::new(ANCHOR_12);
    let chunk_cap = ((text.end - text.start) as usize).min(SCAN_CHUNK);
    let mut data = Vec::with_capacity(chunk_cap + overlap);
    let mut chunk = vec![0u8; chunk_cap];
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    let mut at = text.start;
    let mut roots = BTreeMap::new();
    let mut evidence = ScanEvidence {
        scan_complete: true,
        gaps: Vec::new(),
        omitted_gaps: 0,
        pattern_matches: 0,
        rejected_matches: 0,
        candidate_roots: Vec::new(),
        validated_roots: Vec::new(),
        candidate_limit_reached: false,
        read_limit_reached: false,
    };
    let mut reads = 0;
    while at < text.end {
        if reads == MAX_SCAN_READS {
            evidence.scan_complete = false;
            evidence.read_limit_reached = true;
            evidence.gaps.push(at..text.end);
            break;
        }
        reads += 1;
        let want = (text.end - at).min(chunk.len() as u64) as usize;
        let count = match memory.read(at, &mut chunk[..want]) {
            Ok(count) if count <= want => count,
            _ => 0,
        };
        if count == 0 {
            let end = at + (text.end - at).min(PAGE - at % PAGE);
            evidence.scan_complete = false;
            if let Some(last) = evidence.gaps.last_mut().filter(|last| last.end == at) {
                last.end = end;
            } else if evidence.gaps.len() < MAX_GAPS {
                evidence.gaps.push(at..end);
            } else {
                evidence.omitted_gaps += 1;
            }
            data.clear();
            at = end;
            continue;
        }
        let previous = data.len();
        data.extend_from_slice(&chunk[..count]);
        candidates.clear();
        for pos in finder0.find_iter(&data) {
            if let Some(index) = pos.checked_sub(ANCHOR_0_OFFSET) {
                candidates.push((index, 0));
            }
        }
        for pos in finder12.find_iter(&data) {
            if let Some(index) = pos.checked_sub(ANCHOR_12_OFFSET) {
                candidates.push((index, 1));
                candidates.push((index, 2));
            }
        }
        if candidates.len() > 1 {
            candidates.sort_unstable();
        }
        for &(index, pat_idx) in &candidates {
            let pattern = &patterns[pat_idx];
            let end = index + pattern.len();
            if end <= previous || end > data.len() {
                continue;
            }
            let code = &data[index..end];
            if !code
                .iter()
                .zip(pattern)
                .all(|(b, p)| p.is_none_or(|want| want == *b))
            {
                continue;
            }
            evidence.pattern_matches += 1;
            let address = at - previous as u64 + index as u64;
            let rip = i64::from(i32::from_le_bytes([code[3], code[4], code[5], code[6]]));
            let Some(root) = (address + 7).checked_add_signed(rip).filter(|root| {
                root % 8 == 0
                    && sections.iter().any(|s| {
                        s.flags & (EXEC | READ | WRITE) == (READ | WRITE)
                            && *root >= s.addresses.start
                            && root
                                .checked_add(8)
                                .is_some_and(|last| last <= s.addresses.end)
                    })
            }) else {
                evidence.rejected_matches += 1;
                continue;
            };
            if roots.len() == MAX_ROOTS && !roots.contains_key(&root) {
                evidence.candidate_limit_reached = true;
                evidence.scan_complete = false;
                continue;
            }
            roots.entry(root).or_insert_with(|| Anchor {
                address,
                bytes: code.to_vec(),
            });
        }
        if data.len() > overlap {
            let suffix = data.len() - overlap;
            data.copy_within(suffix.., 0);
            data.truncate(overlap);
        }
        at += count as u64;
    }
    evidence.candidate_roots = roots.keys().copied().collect();
    Ok(Scan { evidence, roots })
}

#[derive(Clone, Copy)]
struct TValue {
    pointer: u64,
    tag: u8,
}

struct Walker<'a> {
    memory: &'a dyn MemoryReader,
    evidence: Vec<(u64, Vec<u8>)>,
    bytes: usize,
    reads: usize,
}
impl<'a> Walker<'a> {
    fn new(memory: &'a dyn MemoryReader) -> Self {
        Self {
            memory,
            evidence: Vec::new(),
            bytes: 0,
            reads: 0,
        }
    }

    fn read(&mut self, address: u64, count: usize) -> io::Result<Vec<u8>> {
        if address == 0 || count > MAX_READ_BYTES - self.bytes {
            return Err(invalid("Lua memory read budget or address"));
        }
        let mut bytes = vec![0; count];
        lua_read(self.memory, address, &mut bytes, &mut self.reads)?;
        self.bytes += count;
        self.evidence.push((address, bytes.clone()));
        Ok(bytes)
    }

    fn verify(&self) -> io::Result<()> {
        let mut reads = 0;
        for (address, before) in self.evidence.iter().rev() {
            let mut after = vec![0; before.len()];
            if lua_read(self.memory, *address, &mut after, &mut reads).is_err() || before != &after
            {
                return Err(crate::pending(
                    "Lua mailbox publication changed during observation",
                ));
            }
        }
        Ok(())
    }

    fn string(&mut self, value: TValue, limit: usize) -> io::Result<Vec<u8>> {
        if value.tag != 4 {
            return Err(crate::pending("Lua value is not a string"));
        }
        let header = self.read(value.pointer, 32)?;
        let length = le64(&header[24..]);
        if header[16] != 4 || length > limit as u64 {
            return Err(crate::pending("Lua TString layout or size"));
        }
        if length == 0 {
            return Ok(Vec::new());
        }
        self.read(add(value.pointer, 32)?, length as usize)
    }

    fn field(&mut self, table: TValue, name: &str) -> io::Result<Option<TValue>> {
        if table.tag != 5 {
            return Err(crate::pending("Lua value is not a table"));
        }
        let header = self.read(table.pointer, 72)?;
        if header[16] != 5 || header[19] > 20 {
            return Err(crate::pending("Lua Table layout"));
        }
        let nodes = le64(&header[40..]);
        if nodes == 0 {
            return Err(crate::pending("Lua Table has no node storage"));
        }
        let count = 1_u64 << header[19];
        let end = add(nodes, count * 56)?;
        let mut address = nodes + (u64::from(lua_hash(name.as_bytes())) & (count - 1)) * 56;
        let mut seen = BTreeSet::new();
        for _ in 0..64 {
            if !(nodes..end).contains(&address)
                || !(address - nodes).is_multiple_of(56)
                || !seen.insert(address)
            {
                return Err(crate::pending("Lua collision chain invalid or cyclic"));
            }
            let node = self.read(address, 56)?;
            if node[32] == 4 {
                if node[33] != 0 {
                    return Err(invalid("restricted Lua key"));
                }
                let key = TValue {
                    pointer: le64(&node[24..]),
                    tag: 4,
                };
                if self.string(key, 256)? == name.as_bytes() {
                    if node[9] != 0 {
                        return Err(invalid("restricted Lua value"));
                    }
                    return Ok((node[8] != 0).then(|| TValue {
                        pointer: le64(&node),
                        tag: node[8],
                    }));
                }
            }
            address = le64(&node[48..]);
            if address == 0 {
                return Ok(None);
            }
        }
        Err(crate::pending("Lua collision chain limit"))
    }

    fn namespace(&mut self, root: u64) -> io::Result<Option<TValue>> {
        let state = le64(&self.read(root, 8)?);
        if state == 0 || self.read(add(state, 16)?, 1)?[0] != 8 {
            return Err(crate::pending("Lua state unavailable or invalid"));
        }
        let globals = self.read(add(state, 0x90)?, 10)?;
        if globals[8] != 5 || globals[9] != 0 {
            return Err(crate::pending("Lua globals layout invalid"));
        }
        self.field(
            TValue {
                pointer: le64(&globals),
                tag: 5,
            },
            "LycheeDevInternal",
        )
    }

    fn publication(
        &mut self,
        root: u64,
        bootstrap: bool,
    ) -> io::Result<Option<(TValue, Token, bool)>> {
        let Some(ns) = self.namespace(root)? else {
            return Ok(None);
        };
        let name = if bootstrap {
            "BootstrapMailbox"
        } else {
            "Mailbox"
        };
        let Some(table) = self.field(ns, name)? else {
            return Ok(None);
        };
        let mut text = |name| {
            let value = self
                .field(table, name)?
                .ok_or_else(|| crate::pending("mailbox identity field missing"))?;
            String::from_utf8(self.string(value, 128)?).map_err(io::Error::other)
        };
        let schema = text("schema")?;
        let release = text("release")?;
        let runtime = Token::try_from(text("runtime")?)?;
        let compatible =
            (schema == SCHEMA || bootstrap && schema == BOOTSTRAP_SCHEMA) && release == VERSION;
        Ok(Some((table, runtime, compatible)))
    }
}

fn lua_read(
    memory: &dyn MemoryReader,
    address: u64,
    output: &mut [u8],
    reads: &mut usize,
) -> io::Result<()> {
    add(address, output.len() as u64)?;
    let mut done = 0;
    while done < output.len() {
        if *reads == MAX_READS {
            return Err(invalid("Lua read step limit"));
        }
        *reads += 1;
        let count = memory.read(address + done as u64, &mut output[done..])?;
        if count == 0 || count > output.len() - done {
            return Err(crate::pending("short Lua memory read"));
        }
        done += count;
    }
    Ok(())
}

fn lua_hash(text: &[u8]) -> u32 {
    let mut hash = text.len() as u32;
    let step = (text.len() >> 5) + 1;
    let mut n = text.len();
    while n >= step {
        hash ^= (hash << 5)
            .wrapping_add(hash >> 2)
            .wrapping_add(u32::from(text[n - 1]));
        n -= step;
    }
    hash
}

/// Re-resolves each field through the named mailbox and checks its immutable record.
pub struct MemoryMailbox<'a> {
    memory: &'a dyn MemoryReader,
    root: u64,
    anchor: Anchor,
}

/// Scanner evidence remains available when an otherwise valid image has no unique root.
pub struct LocatedMailbox<'a> {
    pub evidence: ScanEvidence,
    pub mailbox: Option<MemoryMailbox<'a>>,
}

pub fn locate_mailbox(
    memory: &dyn MemoryReader,
    base: u64,
    image_size: u64,
) -> io::Result<LocatedMailbox<'_>> {
    let Scan {
        mut evidence,
        roots,
    } = scan(memory, base, image_size)?;
    let mut verified = None;
    for (root, anchor) in roots {
        let mut reader = Walker::new(memory);
        let valid = reader.publication(root, false).is_ok_and(|p| p.is_some()) || {
            let mut boot = Walker::new(memory);
            boot.publication(root, true).is_ok_and(|p| p.is_some()) && boot.verify().is_ok()
        };
        if valid && reader.verify().is_ok() {
            evidence.validated_roots.push(root);
            verified = Some(MemoryMailbox {
                memory,
                root,
                anchor,
            });
        }
    }
    let mailbox = if evidence.validated_roots.len() == 1 && evidence.scan_complete {
        verified
    } else {
        None
    };
    Ok(LocatedMailbox { evidence, mailbox })
}

impl MemoryMailbox<'_> {
    fn transaction<T>(
        &self,
        bootstrap: bool,
        read: impl FnOnce(&mut Walker<'_>, TValue, &Token, bool) -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        let mut reader = Walker::new(self.memory);
        let anchor_ok = reader
            .read(self.anchor.address, self.anchor.bytes.len())
            .is_ok_and(|bytes| bytes == self.anchor.bytes);
        if !anchor_ok {
            return Err(invalid("Lua locator instruction changed"));
        }
        let value = match reader.publication(self.root, bootstrap)? {
            Some((table, runtime, compatible)) => read(&mut reader, table, &runtime, compatible)?,
            None => None,
        };
        reader.verify()?;
        Ok(value)
    }

    fn read_field_with_sequence<T: DeserializeOwned>(
        &self,
        bootstrap: bool,
        field: &str,
        kind: u8,
        cap: usize,
    ) -> io::Result<Option<(T, u32)>> {
        self.transaction(bootstrap, |reader, table, runtime, compatible| {
            if !bootstrap && !compatible && field != "state" {
                return Err(invalid("mailbox schema or release incompatible"));
            }
            let Some(value) = reader.field(table, field)? else {
                return Ok(None);
            };
            let frame = reader.string(value, cap + 120)?;
            let ticket = if kind == 5 || kind == 6 {
                crate::protocol::ZERO
            } else {
                runtime.as_str()
            };
            let (payload, sequence) = frame_payload(&frame, kind, runtime, runtime, ticket, cap)?;
            Ok(Some((serde_json::from_slice(payload)?, sequence)))
        })
    }

    fn read_field<T: DeserializeOwned>(
        &self,
        bootstrap: bool,
        field: &str,
        kind: u8,
        cap: usize,
    ) -> io::Result<Option<T>> {
        Ok(self
            .read_field_with_sequence(bootstrap, field, kind, cap)?
            .map(|(value, _)| value))
    }
}

fn frame_payload<'a>(
    frame: &'a [u8],
    kind: u8,
    runtime: &Token,
    nonce: &Token,
    ticket: &str,
    cap: usize,
) -> io::Result<(&'a [u8], u32)> {
    if frame.len() < 120
        || &frame[..8] != b"LYCMEM06"
        || frame[56] != kind
        || frame[57] != 1
        || frame[58..60] != [0; 2]
        || le32(&frame[72..]) != 80
        || checksum(&frame[..76]) != le32(&frame[76..])
    {
        return Err(invalid("invalid mailbox record header"));
    }
    let len = le32(&frame[64..]) as usize;
    if len > cap || frame.len() != len + 120 {
        return Err(invalid("invalid mailbox record length"));
    }
    let payload = &frame[80..80 + len];
    let tail = &frame[80 + len..];
    if hex::encode(&frame[8..24]) != nonce.as_str()
        || hex::encode(&frame[24..40]) != runtime.as_str()
        || hex::encode(&frame[40..56]) != ticket
        || &tail[..8] != b"LYCEND06"
        || tail[8..] != frame[8..40]
        || le32(&frame[68..]) != checksum(payload)
    {
        return Err(invalid("invalid mailbox record identity or checksum"));
    }
    Ok((payload, le32(&frame[60..])))
}

fn diagnostic_ring(value: Option<serde_json::Value>) -> io::Result<Vec<Diagnostic>> {
    match value {
        Some(serde_json::Value::Object(object)) if object.is_empty() => Ok(Vec::new()),
        Some(value) => Ok(serde_json::from_value(value)?),
        None => Err(invalid("diagnostic ring unavailable")),
    }
}

impl Mailbox for MemoryMailbox<'_> {
    fn input(&self) -> io::Result<Option<InputSample>> {
        Ok(self
            .read_field_with_sequence::<InputSample>(false, "input", 5, 2048)?
            .map(|(mut sample, sequence)| {
                sample.frame_sequence = Some(sequence);
                sample
            }))
    }

    fn receipt(&self, runtime: &Token, ticket: &Token) -> io::Result<Option<Receipt>> {
        self.transaction(false, |reader, table, published_runtime, compatible| {
            if published_runtime != runtime {
                return Ok(None);
            }
            if !compatible {
                return Err(invalid("receipt publication incompatible"));
            }
            let receipts = reader
                .field(table, "receipts")?
                .ok_or_else(|| invalid("receipt map missing"))?;
            let Some(head) = reader.field(receipts, ticket.as_str())? else {
                return Ok(None);
            };
            let head = reader.string(head, 4096 + 120)?;
            let (payload, sequence) =
                frame_payload(&head, 2, runtime, ticket, ticket.as_str(), 4096)?;
            let head: ReceiptHead = serde_json::from_slice(payload)?;
            if head.runtime != *runtime || head.ticket != *ticket {
                return Err(invalid("receipt payload identity changed"));
            }
            let report = if head.state == ReceiptState::Reported {
                let bodies = reader
                    .field(table, "bodies")?
                    .ok_or_else(|| invalid("body map missing"))?;
                let value = reader
                    .field(bodies, ticket.as_str())?
                    .ok_or_else(|| invalid("reported body absent or evicted"))?;
                let bytes = reader.string(value, MAX_BODY + 120)?;
                let (body, body_sequence) =
                    frame_payload(&bytes, 3, runtime, ticket, ticket.as_str(), MAX_BODY)?;
                if body_sequence != sequence
                    || head.report_bytes != Some(body.len())
                    || head.report_checksum != Some(checksum(body))
                {
                    return Err(invalid("receipt HEAD/BODY mismatch"));
                }
                Some(serde_json::from_slice(body)?)
            } else {
                None
            };
            Ok(Some(Receipt { head, report }))
        })
    }

    fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
        self.read_field(true, "bootstrap", 6, 4096)
    }
    fn state(&self) -> io::Result<Option<MailboxState>> {
        self.read_field(false, "state", 1, 4096)
    }
    fn errors(&self) -> io::Result<Vec<Diagnostic>> {
        diagnostic_ring(self.read_field(false, "errors", 7, 8192)?)
    }
    fn events(&self) -> io::Result<Vec<Diagnostic>> {
        diagnostic_ring(self.read_field(false, "events", 8, 8192)?)
    }
}
