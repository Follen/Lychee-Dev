use lychee_live::{
    delivery::VERSION,
    memory::MockMemory,
    protocol::{Bindings, Bootstrap, Diagnostic, InputSample, MailboxState, SCHEMA, Token},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const BASE: u64 = 0x10000;
pub const TEXT: u64 = BASE + 0x1000;
pub const ROOT: u64 = BASE + 0x5000;
pub const IMAGE_SIZE: u64 = 0x7000;
const NS: &str = "LycheeDevInternal";

pub fn token(n: u64) -> Token {
    Token::try_from(format!("{n:032x}")).unwrap()
}

pub fn bindings() -> Bindings {
    Bindings {
        wake: "ALT-CTRL-F12".into(),
        reload: "ALT-CTRL-F11".into(),
    }
}

pub fn sample() -> InputSample {
    InputSample {
        schema: SCHEMA.into(),
        runtime: token(1),
        owner: token(2).as_str().into(),
        guid: "Player-1".into(),
        build: "42".into(),
        next_slot: 1,
        next_challenge: token(3),
        sample_millis: 1000,
        fence: 1,
        input_blocked: false,
        escape_limit: 0,
        bindings: bindings(),
        reason: String::new(),
        slot_reload_required: false,
        frame_sequence: Some(1),
    }
}

pub fn state(combat: bool) -> MailboxState {
    MailboxState {
        schema: SCHEMA.into(),
        release: VERSION.into(),
        runtime: token(1),
        owner: token(2).as_str().into(),
        fence: 1,
        guid: "Player-1".into(),
        build: "42".into(),
        product: "fixture".into(),
        next_slot: 1,
        slots: 128,
        inventory: 128,
        in_combat: combat,
        running: false,
        reload_required: false,
    }
}

fn section(header: &mut [u8], name: &[u8], offset: u32, len: u32, flags: u32) {
    header[..name.len()].copy_from_slice(name);
    header[8..12].copy_from_slice(&len.to_le_bytes());
    header[12..16].copy_from_slice(&offset.to_le_bytes());
    header[36..40].copy_from_slice(&flags.to_le_bytes());
}

pub fn pe_header(text_len: u32) -> Vec<u8> {
    let mut h = vec![0; 512];
    h[..2].copy_from_slice(b"MZ");
    h[60..64].copy_from_slice(&64_u32.to_le_bytes());
    h[64..68].copy_from_slice(b"PE\0\0");
    h[68..70].copy_from_slice(&0x8664_u16.to_le_bytes());
    h[70..72].copy_from_slice(&2_u16.to_le_bytes());
    h[84..86].copy_from_slice(&112_u16.to_le_bytes());
    h[88..90].copy_from_slice(&0x20b_u16.to_le_bytes());
    h[144..148].copy_from_slice(&(IMAGE_SIZE as u32).to_le_bytes());
    h[148..152].copy_from_slice(&512_u32.to_le_bytes());
    section(&mut h[200..240], b".text", 0x1000, text_len, 0x60000000);
    section(&mut h[240..280], b".data", 0x5000, 0x1000, 0xc0000000);
    h
}

pub fn signature(address: u64, root: u64) -> Vec<u8> {
    let mut pattern = hex::decode("488b3d00000000488b1d00000000488bcf448b0500000000488bd3e8000000008b050000000083c0018905000000007400833d00000000007500").unwrap();
    let disp = i32::try_from(root as i64 - (address + 7) as i64).unwrap();
    pattern[3..7].copy_from_slice(&disp.to_le_bytes());
    pattern
}

fn lua_hash(text: &str) -> u32 {
    let text = text.as_bytes();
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

pub fn checksum(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1, 0);
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

pub fn frame(
    runtime: &Token,
    ticket: Option<&Token>,
    kind: u8,
    sequence: u32,
    value: &(impl Serialize + ?Sized),
) -> Vec<u8> {
    let payload = serde_json::to_vec(value).unwrap();
    let runtime = hex::decode(runtime.as_str()).unwrap();
    let nonce = ticket.map_or_else(
        || runtime.clone(),
        |ticket| hex::decode(ticket.as_str()).unwrap(),
    );
    let ticket = if matches!(kind, 5 | 6) {
        vec![0; 16]
    } else {
        nonce.clone()
    };
    let mut frame = b"LYCMEM06".to_vec();
    frame.extend(&nonce);
    frame.extend(&runtime);
    frame.extend(ticket);
    frame.extend([kind, 1, 0, 0]);
    frame.extend(sequence.to_le_bytes());
    frame.extend((payload.len() as u32).to_le_bytes());
    frame.extend(checksum(&payload).to_le_bytes());
    frame.extend(80_u32.to_le_bytes());
    frame.extend(checksum(&frame).to_le_bytes());
    frame.extend(payload);
    frame.extend(b"LYCEND06");
    frame.extend(nonce);
    frame.extend(runtime);
    frame
}

pub struct Fixture {
    pub memory: MockMemory,
    next: u64,
}

impl Fixture {
    pub fn new() -> Self {
        let mut memory = MockMemory::default();
        memory.map(BASE, pe_header(0x1000));
        let mut text = vec![0; 4096];
        let sig = signature(TEXT + 20, ROOT);
        text[20..20 + sig.len()].copy_from_slice(&sig);
        memory.map(TEXT, text);
        Self {
            memory,
            next: 0x10_0000,
        }
    }

    fn store(&mut self, bytes: Vec<u8>) -> u64 {
        let address = self.next;
        self.next += bytes.len() as u64 + 16;
        self.memory.map(address, bytes);
        address
    }

    pub fn text(&mut self, bytes: &[u8]) -> (u64, u8) {
        let mut value = vec![0; 32];
        value[16] = 4;
        value[24..].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        value.extend(bytes);
        (self.store(value), 4)
    }

    pub fn table(&mut self, fields: &[(&str, (u64, u8))]) -> (u64, u8) {
        let slots = (2 * fields.len().max(1)).next_power_of_two();
        let buckets: BTreeSet<_> = fields
            .iter()
            .map(|(name, _)| lua_hash(name) as usize & (slots - 1))
            .collect();
        let mut free = (0..slots).filter(|i| !buckets.contains(i));
        let base = self.next;
        let mut nodes = vec![0; slots * 56];
        self.next += nodes.len() as u64 + 16;
        let mut tails = BTreeMap::new();
        for (name, value) in fields {
            let bucket = lua_hash(name) as usize & (slots - 1);
            let at = if let Some(previous) = tails.get(&bucket).copied() {
                let next = free.next().unwrap();
                let prev_offset = previous * 56 + 48;
                nodes[prev_offset..prev_offset + 8]
                    .copy_from_slice(&(base + next as u64 * 56).to_le_bytes());
                next
            } else {
                bucket
            };
            tails.insert(bucket, at);
            let key = self.text(name.as_bytes());
            let node = &mut nodes[at * 56..(at + 1) * 56];
            node[..8].copy_from_slice(&value.0.to_le_bytes());
            node[8] = value.1;
            node[24..32].copy_from_slice(&key.0.to_le_bytes());
            node[32] = 4;
        }
        self.memory.map(base, nodes);
        let mut header = vec![0; 72];
        header[16] = 5;
        header[19] = slots.ilog2() as u8;
        header[40..48].copy_from_slice(&base.to_le_bytes());
        (self.store(header), 5)
    }

    pub fn lua_root(&mut self, root: u64, mailbox: (u64, u8), bootstrap: (u64, u8)) {
        let ns = self.table(&[("Mailbox", mailbox), ("BootstrapMailbox", bootstrap)]);
        let globals = self.table(&[(NS, ns)]);
        let mut lua = vec![0; 0x90 + 24];
        lua[16] = 8;
        lua[0x90..0x98].copy_from_slice(&globals.0.to_le_bytes());
        lua[0x98] = 5;
        let lua = self.store(lua);
        self.memory.map(root, lua.to_le_bytes().to_vec());
    }

    pub fn mailbox(
        &mut self,
        root: u64,
        input: &InputSample,
        state: &MailboxState,
        receipt: Option<(&Token, Vec<u8>, Vec<u8>)>,
    ) {
        let runtime = &state.runtime;
        let schema = self.text(SCHEMA.as_bytes());
        let release = self.text(VERSION.as_bytes());
        let runtime_text = self.text(runtime.as_str().as_bytes());
        let input = self.text(&frame(
            runtime,
            None,
            5,
            input.frame_sequence.unwrap_or(1),
            input,
        ));
        let state = self.text(&frame(runtime, None, 1, 1, state));
        let error = Diagnostic {
            sequence: 1,
            stage: "rejected".into(),
            reason: "fixture_error".into(),
            slot: 1,
        };
        let errors = self.text(&frame(runtime, None, 7, 1, &[&error]));
        let events = self.text(&frame(runtime, None, 8, 1, &[] as &[Diagnostic]));
        let (receipts, bodies) = match receipt {
            Some((ticket, head, body)) => {
                let head = self.text(&head);
                let body = self.text(&body);
                (
                    self.table(&[(ticket.as_str(), head)]),
                    self.table(&[(ticket.as_str(), body)]),
                )
            }
            None => (
                self.table(&[("schema", schema)]),
                self.table(&[("schema", schema)]),
            ),
        };
        let mailbox = self.table(&[
            ("schema", schema),
            ("runtime", runtime_text),
            ("release", release),
            ("input", input),
            ("state", state),
            ("errors", errors),
            ("events", events),
            ("receipts", receipts),
            ("bodies", bodies),
        ]);
        let boot = Bootstrap {
            schema: "Lycheedev mailbox protocol v1".into(),
            release: VERSION.into(),
            phase: "ready".into(),
            reason: String::new(),
        };
        let boot_token = token(0x99);
        let boot_schema = self.text(boot.schema.as_bytes());
        let boot_runtime = self.text(boot_token.as_str().as_bytes());
        let bootstrap = self.text(&frame(&boot_token, None, 6, 1, &boot));
        let boot_box = self.table(&[
            ("schema", boot_schema),
            ("release", release),
            ("runtime", boot_runtime),
            ("bootstrap", bootstrap),
        ]);
        self.lua_root(root, mailbox, boot_box);
    }
}
