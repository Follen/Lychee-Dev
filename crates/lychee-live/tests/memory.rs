mod support;

use lychee_live::{
    memory::{MockMemory, locate_mailbox},
    protocol::{Mailbox, ReceiptHead, ReceiptState},
};
use proptest::prelude::*;
use serde_json::json;
use support::{
    BASE, Fixture, IMAGE_SIZE, ROOT, TEXT, checksum, frame, pe_header, sample, signature, state,
    token,
};

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn signature_halves_never_match_across_a_gap(split in 1usize..55) {
        let mut memory = MockMemory::default();
        let pattern = signature(TEXT, ROOT);
        let split = split.min(pattern.len()-1);
        let at = TEXT + 4096 - split as u64;
        let pattern = signature(at, ROOT);
        memory.map(BASE, pe_header(3 * 4096));
        let mut first = vec![0; 4096];
        first[4096 - split..].copy_from_slice(&pattern[..split]);
        memory.map(TEXT, first);
        let mut last = vec![0; 4096];
        last[..pattern.len() - split].copy_from_slice(&pattern[split..]);
        memory.map(TEXT + 2 * 4096, last);
        let found = locate_mailbox(&memory, BASE, IMAGE_SIZE).unwrap();
        prop_assert!(!found.evidence.scan_complete);
        prop_assert_eq!(found.evidence.gaps, vec![TEXT+4096..TEXT+8192]);
        prop_assert_eq!(found.evidence.pattern_matches, 0);
    }

    #[test]
    fn arbitrary_pe_and_memory_do_not_panic(header in proptest::collection::vec(any::<u8>(), 0..700),
        offset in 0usize..512, byte in any::<u8>(), base in any::<u64>(), size in any::<u32>())
    {
        let mut memory = MockMemory::default();
        memory.map(base, header);
        let _ = locate_mailbox(&memory, base, u64::from(size));
        let mut header = pe_header(4096);
        header[offset] = byte;
        memory.map(BASE, header);
        let _ = locate_mailbox(&memory, BASE, IMAGE_SIZE);
    }

    #[test]
    fn forged_table_headers_and_strings_have_bounded_reads(
        huge in (512 * 1024u64 + 1)..=u64::MAX,
        truncate in 0usize..=32,
        cycle in any::<bool>(),
    ) {
        let mut fixture = Fixture::new();
        let address: u64 = 0x2_0000;
        let head = 0x2_1000_u64;
        let nodes = 0x2_2000_u64;
        let string = 0x2_3000_u64;
        let mut header = [0; 72];
        header[16] = 5;
        header[40..48].copy_from_slice(&nodes.to_le_bytes());
        let mut node = [0; 56];
        if cycle {
            node[48..56].copy_from_slice(&nodes.to_le_bytes());
        } else {
            node[32] = 4;
            node[24..32].copy_from_slice(&string.to_le_bytes());
        }
        let mut ts = [0; 32];
        ts[16] = 4;
        ts[24..].copy_from_slice(&huge.to_le_bytes());
        fixture.memory.map(string, ts[..truncate].to_vec());
        fixture.memory.map(nodes, node.to_vec());
        fixture.memory.map(head, header.to_vec());
        let mut lua = vec![0; 0x9a];
        lua[16] = 8;
        lua[0x90..0x98].copy_from_slice(&head.to_le_bytes());
        lua[0x98] = 5;
        fixture.memory.map(address, lua);
        fixture.memory.map(ROOT, address.to_le_bytes().to_vec());
        let found = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap();
        prop_assert_eq!(found.evidence.candidate_roots, vec![ROOT]);
        prop_assert!(found.mailbox.is_none());
    }
}

#[test]
fn contiguous_page_prefixes_recover_one_root_and_deduplicate() {
    let mut fixture = Fixture::new();
    fixture.mailbox(ROOT, &sample(), &state(false), None);
    fixture.memory.map(BASE, pe_header(8192));
    let mut first = vec![0; 4096];
    let at = TEXT + 4091;
    let pattern = signature(at, ROOT);
    first[4091..].copy_from_slice(&pattern[..5]);
    fixture.memory.map(TEXT, first);
    let mut next = vec![0; 4096];
    next[..pattern.len() - 5].copy_from_slice(&pattern[5..]);
    let repeat = signature(TEXT + 4196, ROOT);
    next[100..100 + repeat.len()].copy_from_slice(&repeat);
    fixture.memory.map(TEXT + 4096, next[..15].to_vec());
    fixture.memory.map(TEXT + 4111, next[15..].to_vec());
    let found = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap();
    assert!(found.evidence.scan_complete);
    assert_eq!(found.evidence.pattern_matches, 2);
    assert_eq!(found.evidence.validated_roots, [ROOT]);
    assert_eq!(found.mailbox.unwrap().input().unwrap(), Some(sample()));
}

#[test]
fn distinct_validated_roots_are_ambiguous() {
    let mut fixture = Fixture::new();
    fixture.mailbox(ROOT, &sample(), &state(false), None);
    fixture.mailbox(ROOT + 8, &sample(), &state(false), None);
    let mut text = vec![0; 4096];
    for (offset, root) in [(20, ROOT), (100, ROOT + 8)] {
        let bytes = signature(TEXT + offset as u64, root);
        text[offset..offset + bytes.len()].copy_from_slice(&bytes);
    }
    fixture.memory.map(TEXT, text);
    let located = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap();
    assert!(located.evidence.ambiguous());
    assert_eq!(located.evidence.validated_roots, [ROOT, ROOT + 8]);
    assert!(located.mailbox.is_none());
}

#[test]
fn exact_ticket_reads_matching_head_and_body() {
    let mut fixture = Fixture::new();
    let ticket = token(9);
    let report = json!({"ok":true,"result":"✓"});
    let payload = serde_json::to_vec(&report).unwrap();
    let head = ReceiptHead {
        runtime: token(1),
        ticket: ticket.clone(),
        owner: token(2).as_str().into(),
        fence: 1,
        state: ReceiptState::Reported,
        reason: None,
        report_bytes: Some(payload.len()),
        report_checksum: Some(checksum(&payload)),
    };
    let body_frame = frame(&token(1), Some(&ticket), 3, 2, &report);
    let head_frame = frame(&token(1), Some(&ticket), 2, 2, &head);
    fixture.mailbox(
        ROOT,
        &sample(),
        &state(false),
        Some((&ticket, head_frame.clone(), body_frame.clone())),
    );
    let found = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap();
    let mailbox = found.mailbox.unwrap();
    assert!(mailbox.receipt(&token(1), &token(8)).unwrap().is_none());
    assert!(mailbox.receipt(&token(10), &ticket).unwrap().is_none());
    assert_eq!(
        mailbox.receipt(&token(1), &ticket).unwrap().unwrap().report,
        Some(report)
    );
    let mut invalid_body = body_frame;
    invalid_body[81] ^= 1;
    fixture.mailbox(
        ROOT,
        &sample(),
        &state(false),
        Some((&ticket, head_frame, invalid_body)),
    );
    let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    assert!(mailbox.receipt(&token(1), &ticket).is_err());
}

#[test]
fn read_only_diagnostics_remain_available_in_combat() {
    let mut fixture = Fixture::new();
    let mut input = sample();
    input.input_blocked = true;
    input.reason = "input_combat_lockdown".into();
    fixture.mailbox(ROOT, &input, &state(true), None);
    let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let read = mailbox.observe().unwrap();
    assert!(read.state.in_combat);
    assert_eq!(read.errors[0].reason, "fixture_error");
    assert!(read.events.is_empty());
}

#[test]
fn runtime_transformed_pe_header_fields_still_locate_mailbox() {
    let mut fixture = Fixture::new();
    fixture.mailbox(ROOT, &sample(), &state(false), None);
    let mut header = pe_header(4096);
    // Match live WoW runtime loader mutations observed in process memory.
    header[68..70].copy_from_slice(&0x0200_u16.to_le_bytes());
    header[144..148].copy_from_slice(&0xdead_beef_u32.to_le_bytes());
    header[148..152].copy_from_slice(&0xda0d_8f69_u32.to_le_bytes());
    fixture.memory.map(BASE, header);
    let located = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap();
    assert!(located.evidence.scan_complete);
    assert_eq!(located.evidence.validated_roots, [ROOT]);
    assert_eq!(located.mailbox.unwrap().input().unwrap(), Some(sample()));
}

#[test]
fn lua_teardown_reads_return_would_block_while_corrupt_frames_stay_invalid() {
    use std::cell::RefCell;
    use std::io;

    struct SwitchingMemory {
        base: RefCell<MockMemory>,
        teardown: RefCell<Option<u64>>,
    }
    impl lychee_live::memory::MemoryReader for SwitchingMemory {
        fn read(&self, address: u64, output: &mut [u8]) -> io::Result<usize> {
            if let Some(null_state) = *self.teardown.borrow() {
                if null_state == 0 && address == ROOT {
                    let zeros = 0_u64.to_le_bytes();
                    let n = output.len().min(zeros.len());
                    output[..n].copy_from_slice(&zeros[..n]);
                    return Ok(n);
                }
                if null_state == 1 && address >= 0x2_0000 {
                    // Simulate unmapped Lua heap page mid-/reload.
                    return Ok(0);
                }
            }
            self.base.borrow().read(address, output)
        }
    }

    let mut fixture = Fixture::new();
    fixture.mailbox(ROOT, &sample(), &state(false), None);
    let mem = SwitchingMemory {
        base: RefCell::new(fixture.memory),
        teardown: RefCell::new(None),
    };
    let mailbox = locate_mailbox(&mem, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    assert!(mailbox.state().unwrap().is_some());

    // During /reload, *root becomes null.
    *mem.teardown.borrow_mut() = Some(0);
    assert_eq!(
        mailbox.state().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        mailbox.receipt(&token(1), &token(9)).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    // During /reload, Lua heap pages become temporarily unmapped.
    *mem.teardown.borrow_mut() = Some(1);
    assert_eq!(
        mailbox.state().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        mailbox.input().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    // Once reload finishes, reads succeed again.
    *mem.teardown.borrow_mut() = None;
    assert!(mailbox.state().unwrap().is_some());
}
