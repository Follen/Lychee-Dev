use bytes::Bytes;
use lychee_data::{Error, asset, blte, db2, hotfix, tact::Keyset};
use md5::{Digest, Md5};
use proptest::prelude::*;
use std::io::Write;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]
    #[test]
    fn arbitrary_containers_are_panic_free(
        mut data in prop::collection::vec(any::<u8>(), 0..2048),
        mode in any::<bool>(),
        offset in any::<usize>(), width in 0_usize..128
    ) {
        let _ = db2::bit_unpack(&data, offset, width);
        if mode {
            data.resize(data.len().max(4), 0);
            for magic in [b"BLTE", b"WDC3", b"WDC4", b"WDC5", b"XFTH", b"BLP2", b"RIFF"] {
                data[..4].copy_from_slice(magic);
                match magic {
                    b"BLTE" => {
                        let _ = blte::decode(Bytes::copy_from_slice(&data), &Default::default(), 4096);
                        let _ = blte::decode_available(Bytes::copy_from_slice(&data), &Default::default(), 4096);
                    }
                    b"WDC3" | b"WDC4" | b"WDC5" => { let _ = db2::parse(Bytes::copy_from_slice(&data)); }
                    b"XFTH" => { let _ = hotfix::parse_dbcache(Bytes::copy_from_slice(&data)); }
                    b"BLP2" => { let _ = asset::decode_blp2(&data, &Default::default()); }
                    _ => { let _ = asset::demux_avi(Bytes::copy_from_slice(&data), &Default::default()); }
                }
            }
        } else {
            let _ = blte::decode(Bytes::copy_from_slice(&data), &Default::default(), 4096);
            let _ = db2::parse(Bytes::copy_from_slice(&data));
            let _ = hotfix::parse_dbcache(Bytes::copy_from_slice(&data));
            let _ = asset::decode_blp2(&data, &Default::default());
            let _ = asset::demux_avi(Bytes::from(data), &Default::default());
        }
    }

    #[test]
    fn unaligned_unpack_matches_bit_by_bit_oracle(
        data in any::<[u8;12]>(), offset in 0_usize..32, width in 0_usize..=64
    ) {
        let expected = (0..width).fold(0_u64, |value, bit| {
            let at = offset + bit;
            value | (u64::from((data[at/8] >> (at%8)) & 1) << bit)
        });
        prop_assert_eq!(db2::bit_unpack(&data,offset,width).unwrap(),expected);
    }
}

fn raw_frame(mode: u8, data: &[u8]) -> Bytes {
    let mut bytes = b"BLTE\0\0\0\0".to_vec();
    bytes.push(mode);
    bytes.extend(data);
    Bytes::from(bytes)
}

fn framed(frames: &[(&[u8], u32)]) -> Bytes {
    let mut output = b"BLTE".to_vec();
    output.extend((12_u32 + (frames.len() as u32) * 24).to_be_bytes());
    output.extend((0x0f00_0000 | frames.len() as u32).to_be_bytes());
    for &(encoded, len) in frames {
        output.extend((encoded.len() as u32).to_be_bytes());
        output.extend(len.to_be_bytes());
        output.extend(Md5::digest(encoded));
    }
    for &(encoded, _) in frames {
        output.extend(encoded);
    }
    Bytes::from(output)
}

#[test]
fn raw_blte_reuses_the_input_allocation() {
    let bytes = raw_frame(b'N', b"payload");
    let decoded = blte::decode(bytes.clone(), &Default::default(), 7).unwrap();
    assert_eq!(&decoded[..], b"payload");
    assert_eq!(decoded.as_ptr(), bytes[9..].as_ptr());
}

#[test]
fn blte_compression_nested_frames_and_checksum() {
    let data = b"lychee lychee lychee";
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(data).unwrap();
    let lz4 = [
        &(data.len() as u64).to_le_bytes()[..],
        &lz4_flex::block::compress(data),
    ]
    .concat();
    let snappy = snap::raw::Encoder::new().compress_vec(data).unwrap();
    let keys = Keyset::default();
    for (mode, payload) in [(b'Z', zlib.finish().unwrap()), (b'4', lz4), (b'S', snappy)] {
        let encoded = raw_frame(mode, &payload);
        let nested = framed(&[(&[b"F", encoded.as_ref()].concat(), data.len() as u32)]);
        assert_eq!(
            &blte::decode(nested.clone(), &keys, data.len()).unwrap()[..],
            data
        );
        assert!(matches!(
            blte::decode(nested.clone(), &keys, data.len() - 1),
            Err(Error::Limit(_))
        ));
        let mut bad = nested.to_vec();
        *bad.last_mut().unwrap() ^= 1;
        assert!(matches!(
            blte::decode(bad.into(), &keys, data.len()),
            Err(Error::Invalid("BLTE frame checksum"))
        ));
        for end in 0..nested.len() {
            assert!(blte::decode(nested.slice(..end), &keys, data.len()).is_err());
        }
    }
}

fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|x| u8::from_str_radix(std::str::from_utf8(x).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn recursive_blte_preserves_readable_bytes_and_rebases_inner_gaps() {
    let key = 0x1234567890abcdef_u64;
    let encrypted = [b"E\x08", key.to_le_bytes().as_slice(), b"\x04\0\0\0\0Sx"].concat();
    let inner = framed(&[(b"Nread", 4), (&encrypted, 3)]);
    let nested = [b"F", inner.as_ref()].concat();
    let keys = Keyset::default();

    for (input, expected, bytes) in [
        (framed(&[(&nested, 7)]), &b"read\0\0\0"[..], 4..7),
        (
            framed(&[(b"Nxy", 2), (&nested, 7)]),
            &b"xyread\0\0\0"[..],
            6..9,
        ),
        (raw_frame(b'F', &inner), &b"read\0\0\0"[..], 4..7),
    ] {
        assert!(matches!(
            blte::decode(input.clone(), &keys, expected.len()),
            Err(Error::MissingKey(actual)) if actual == key
        ));
        let (available, gaps) = blte::decode_available(input, &keys, expected.len()).unwrap();
        assert_eq!(&available[..], expected);
        assert_eq!(gaps, [blte::Gap { bytes, key }]);
    }
}

#[test]
fn partial_blte_requires_checksum_coverage_for_every_outer_chunk() {
    let key = 1_u64;
    let encrypted = [b"E\x08", key.to_le_bytes().as_slice(), b"\x04\0\0\0\0Sx"].concat();
    let checked = framed(&[(b"Nread", 4), (&encrypted, 3)]);
    for digest in [20..36, 44..60] {
        let mut unchecked = checked.to_vec();
        unchecked[digest].fill(0);
        assert!(blte::decode_available(unchecked.into(), &Keyset::default(), 7).is_err());
    }
    let mut complete = framed(&[(b"Nread", 4)]).to_vec();
    complete[20..36].fill(0);
    let (bytes, gaps) = blte::decode_available(complete.into(), &Keyset::default(), 4).unwrap();
    assert_eq!(bytes.as_ref(), b"read");
    assert!(gaps.is_empty());
}

#[test]
fn zlib_requires_the_complete_stream_trailer() {
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(b"sample").unwrap();
    let data = zlib.finish().unwrap();
    let encoded = raw_frame(b'Z', &data[..data.len() - 1]);
    assert!(blte::decode(encoded, &Keyset::default(), 6).is_err());
}

#[test]
fn large_blte_frames_keep_order_gap_offsets_and_first_error() {
    let raw = [b"N".as_slice(), &vec![19; 256 << 10]].concat();
    let key = 0x1234567890abcdef_u64;
    let encrypted = [b"E\x08", key.to_le_bytes().as_slice(), b"\x04\0\0\0\0Sx"].concat();
    let input = framed(&[(&raw, 256 << 10), (&encrypted, 32), (b"Nend", 3)]);
    let (bytes, gaps) = blte::decode_available(input, &Keyset::default(), 300 << 10).unwrap();
    let end = raw.len() - 1;
    assert_eq!(&bytes[..end], &raw[1..]);
    assert_eq!(&bytes[end..end + 32], [0; 32]);
    assert_eq!(&bytes[end + 32..], b"end");
    assert_eq!(
        gaps,
        [blte::Gap {
            bytes: end..end + 32,
            key
        }]
    );

    let bad = framed(&[(b"?", 1), (&raw, 256 << 10)]);
    assert!(matches!(
        blte::decode(bad, &Keyset::default(), 256 << 10),
        Err(Error::Unsupported("BLTE frame mode"))
    ));
}

#[test]
fn unsupported_tact_cipher_precedes_key_lookup() {
    let key = 0x1234567890abcdef_u64;
    let encrypted = [b"E\x08", key.to_le_bytes().as_slice(), b"\x04\0\0\0\0?x"].concat();
    let input = framed(&[(b"Nread", 4), (&encrypted, 3)]);
    let present =
        Keyset::from_wow_text("1234567890abcdef 000102030405060708090a0b0c0d0e0f").unwrap();
    for keys in [&Keyset::default(), &present] {
        assert!(matches!(
            blte::decode_available(input.clone(), keys, 7),
            Err(Error::Unsupported("TACT stream cipher"))
        ));
    }
}

#[test]
fn tact_ciphers_missing_keys_and_authenticated_gaps() {
    // Salsa20 ciphertext generated independently in the Go test fixture with PyCryptodome.
    let cipher = hex(
        "c6a962b5d9c759d5848fa20eb97090e9fffdbc6d153fa9a617fb38d12edf9cc810c6308db54af1f8882085126a009de140c78929ba297f290b146901afc1551de77ad39a74d79a9fab02e23f2511bf23652ca2cde62c8857313bb5f0a78574df17e9f797241fd0412403ff76ba48575064a49cde0c357a02a1b950e13e28650990d096",
    );
    let mut payload = b"E\x08".to_vec();
    let key = 0x1234567890abcdef_u64;
    payload.extend(key.to_le_bytes());
    payload.extend(b"\x04\x11\x22\x33\x44S");
    payload.extend(cipher);
    let input = framed(&[(b"Nprefix", 6), (&payload, 130)]);
    assert!(
        matches!(blte::decode(input.clone(),&Keyset::default(),136),Err(Error::MissingKey(k)) if k==key)
    );
    let (available, gaps) = blte::decode_available(input.clone(), &Keyset::default(), 136).unwrap();
    assert_eq!(&available[..6], b"prefix");
    assert_eq!(gaps, [blte::Gap { bytes: 6..136, key }]);
    let salsa = Keyset::from_wow_text("1234567890abcdef 000102030405060708090a0b0c0d0e0f").unwrap();
    assert_eq!(
        &blte::decode(input, &salsa, 136).unwrap()[6..],
        &(0_u8..130).collect::<Vec<_>>()
    );

    // OpenSSL RC4, discarding the first 1024 bytes, then encrypting "Ntest".
    let mut payload = vec![8];
    payload.extend(key.to_le_bytes());
    payload.extend(b"\x04\0\0\0\0A");
    payload.extend([0xc4, 0x75, 0xcd, 0x65, 0x4d]);
    let keys =
        Keyset::from_json(r#"{"1234567890abcdef":"000102030405060708090a0b0c0d0e0f"}"#).unwrap();
    assert_eq!(
        &blte::decode(raw_frame(b'E', &payload), &keys, 4).unwrap()[..],
        b"test"
    );
}

#[test]
fn blte_accepts_zeroed_chunk_digest_and_classifies_sparse_zero_chunks_as_missing() {
    let payload = b"Nhello";
    let mut zero_digest = b"BLTE".to_vec();
    zero_digest.extend((12_u32 + 24).to_be_bytes());
    zero_digest.extend((0x0f00_0001_u32).to_be_bytes());
    zero_digest.extend((payload.len() as u32).to_be_bytes());
    zero_digest.extend(5_u32.to_be_bytes());
    zero_digest.extend([0_u8; 16]);
    zero_digest.extend(payload);
    let decoded = blte::decode(Bytes::from(zero_digest), &Keyset::default(), 5).unwrap();
    assert_eq!(&decoded[..], b"hello");

    let mut sparse = b"BLTE".to_vec();
    sparse.extend((12_u32 + 24).to_be_bytes());
    sparse.extend((0x0f00_0001_u32).to_be_bytes());
    sparse.extend(65_u32.to_be_bytes());
    sparse.extend(64_u32.to_be_bytes());
    sparse.extend([0xab_u8; 16]); // non-zero expected MD5
    sparse.extend([0_u8; 65]); // unfetched all-zero local chunk
    assert!(matches!(
        blte::decode(Bytes::from(sparse), &Keyset::default(), 64),
        Err(Error::Missing(_))
    ));
}

#[test]
fn blte_gap_serializes_key_as_lowercase_hex_string() {
    let gap = blte::Gap {
        bytes: 4..12,
        key: 0x1020_3040_5060_7080,
    };
    let json = serde_json::to_value(&gap).unwrap();
    assert_eq!(json["key"], "1020304050607080");
    let roundtrip: blte::Gap = serde_json::from_value(json).unwrap();
    assert_eq!(roundtrip, gap);
}
