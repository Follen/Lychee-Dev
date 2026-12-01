use std::collections::BTreeMap;

use lychee_publish::leveldb::{Mutation, read_log, read_table};
use proptest::prelude::*;

fn masked_crc(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0x82f6_3b78
            } else {
                crc >> 1
            };
        }
    }
    (!crc).rotate_right(15).wrapping_add(0xa282_ead8)
}

fn block(entries: &[(u8, &[u8], &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    for &(shared, suffix, value) in entries {
        data.extend([
            shared,
            u8::try_from(suffix.len()).unwrap(),
            u8::try_from(value.len()).unwrap(),
        ]);
        data.extend(suffix);
        data.extend(value);
    }
    data.extend(0_u32.to_le_bytes());
    data.extend(1_u32.to_le_bytes());
    data
}

fn append_block(table: &mut Vec<u8>, payload: &[u8], compression: u8) -> [u8; 2] {
    let handle = [
        u8::try_from(table.len()).unwrap(),
        u8::try_from(payload.len()).unwrap(),
    ];
    let start = table.len();
    table.extend(payload);
    table.push(compression);
    table.extend(masked_crc(&table[start..]).to_le_bytes());
    handle
}

fn table() -> Vec<u8> {
    let mut label = b"format".to_vec();
    label.extend((1_u64 << 8 | 1).to_le_bytes());
    let mut theme = b"nt".to_vec();
    theme.extend((2_u64 << 8 | 1).to_le_bytes());
    let payload = block(&[(0, &label, b"zip"), (2, &theme, b"Inter")]);
    let compressed = snap::raw::Encoder::new().compress_vec(&payload).unwrap();
    let mut table = Vec::new();
    let data = append_block(&mut table, &compressed, 1);
    let meta = append_block(&mut table, &block(&[]), 0);
    let index = append_block(&mut table, &block(&[(0, b"g", &data)]), 0);
    let mut footer = [0_u8; 48];
    footer[..2].copy_from_slice(&meta);
    footer[2..4].copy_from_slice(&index);
    footer[40..].copy_from_slice(&0xdb47_7524_8b80_fb57_u64.to_le_bytes());
    table.extend(footer);
    table
}

fn physical_record(log: &mut Vec<u8>, kind: u8, payload: &[u8]) {
    let mut checksummed = vec![kind];
    checksummed.extend(payload);
    log.extend(masked_crc(&checksummed).to_le_bytes());
    log.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
    log.extend(checksummed);
}

fn log() -> Vec<u8> {
    let mut batch = Vec::new();
    batch.extend(3_u64.to_le_bytes());
    batch.extend(3_u32.to_le_bytes());
    batch.extend(b"\0\x06format\x01\x04font");
    let font = vec![b'A'; 32_768];
    batch.extend(b"\x80\x80\x02");
    batch.extend(font);
    batch.extend(b"\x01\x05theme\x04dark");
    let mut log = Vec::new();
    let split = 32_768 - 7;
    physical_record(&mut log, 2, &batch[..split]);
    physical_record(&mut log, 4, &batch[split..]);
    log
}

#[test]
fn compressed_table_and_fragmented_log_replay_in_sequence() {
    let mut latest = BTreeMap::new();
    let mut visit = |mutation: Mutation<'_>| {
        latest.insert(
            mutation.key.to_vec(),
            (mutation.sequence, mutation.value.map(<[u8]>::to_vec)),
        );
    };
    read_table(&table(), &mut visit).unwrap();
    read_log(&log(), visit).unwrap();
    assert_eq!(latest[b"format".as_slice()], (3, None));
    assert_eq!(latest[b"font".as_slice()], (4, Some(vec![b'A'; 32_768])));
    assert_eq!(latest[b"theme".as_slice()], (5, Some(b"dark".to_vec())));
}

#[test]
fn corrupt_table_and_log_checksums_return_errors() {
    let mut table = table();
    table[0] ^= 1;
    assert!(read_table(&table, |_| panic!("corrupt block produced a mutation")).is_err());

    let mut log = log();
    log[7] ^= 1;
    assert!(read_log(&log, |_| panic!("corrupt log produced a mutation")).is_err());
}

#[test]
fn corrupt_metaindex_checksum_is_rejected_before_replay() {
    let mut table = table();
    let footer = table.len() - 48;
    let checksum = usize::from(table[footer]) + usize::from(table[footer + 1]) + 1;
    table[checksum] ^= 1;
    let mut mutations = 0;
    assert!(read_table(&table, |_| mutations += 1).is_err());
    assert_eq!(mutations, 0);
}

proptest! {
    #[test]
    fn arbitrary_and_mutated_table_and_log_images_do_not_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..4096),
        offset in any::<usize>(),
        mask in any::<u8>(),
    ) {
        let _ = read_table(&bytes, |_| {});
        let _ = read_log(&bytes, |_| {});
        let mut table = table();
        let mut log = log();
        let table_offset = offset % table.len();
        let log_offset = offset % log.len();
        table[table_offset] ^= mask;
        log[log_offset] ^= mask;
        let _ = read_table(&table, |_| {});
        let _ = read_log(&log, |_| {});
        let _ = read_table(&table[..table_offset], |_| {});
        let _ = read_log(&log[..log_offset], |_| {});
    }
}
