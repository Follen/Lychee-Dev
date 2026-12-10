pub(super) fn put(dest: &mut [u8], offset: usize, value: u32) {
    dest[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// One fixed-record section, before appending rows, strings and copies.
pub(super) fn header(
    magic: &[u8; 4],
    widths: &[usize],
    row_count: usize,
    copy_count: usize,
) -> Vec<u8> {
    let fields = widths.len();
    let start = 112 + fields * 28;
    let mut bytes = vec![0; start];
    bytes[..4].copy_from_slice(magic);
    for (at, value) in [
        (4, row_count),
        (8, fields),
        (12, widths.iter().sum()),
        (44, fields),
        (56, 24 * fields),
        (68, 1),
        (80, start),
        (84, row_count),
        (108, copy_count),
    ] {
        put(&mut bytes, at, value as u32);
    }
    let mut offset_bits = 0;
    for (i, &width) in widths.iter().enumerate() {
        let width_bits = (width * 8) as u32;
        put(
            &mut bytes,
            112 + fields * 4 + i * 24,
            offset_bits | width_bits << 16,
        );
        offset_bits += width_bits;
    }
    bytes
}
