use bytes::Bytes;
use lychee_data::{Error, asset, dbd, listfile};
use std::collections::BTreeMap;

fn set32(dest: &mut [u8], at: usize, val: u32) {
    dest[at..at + 4].copy_from_slice(&val.to_le_bytes());
}

fn blp(encoding: u8, alpha: u8, mode: u8, data: &[u8]) -> Vec<u8> {
    let start = if encoding == 1 { 1172 } else { 148 };
    let mut bytes = vec![0; start];
    bytes[..4].copy_from_slice(b"BLP2");
    set32(&mut bytes, 4, 1);
    bytes[8..12].copy_from_slice(&[encoding, alpha, mode, 0x11]);
    set32(&mut bytes, 12, 1);
    set32(&mut bytes, 16, 1);
    set32(&mut bytes, 20, start as u32);
    set32(&mut bytes, 84, data.len() as u32);
    if encoding == 1 {
        bytes[152..156].copy_from_slice(&[7, 80, 191, 0]);
    }
    bytes.extend(data);
    bytes
}

#[test]
fn textures_decode_all_formats_and_write_safe_png_webp() {
    let bc1 = [0x00, 0xf8, 0, 0, 0, 0, 0, 0];
    let mut bc2 = vec![0x0a; 8];
    bc2.extend(bc1);
    let mut bc3 = vec![222, 77, 0, 0, 0, 0, 0, 0];
    bc3.extend(bc1);
    let options = asset::TextureOptions::default();
    let fixtures = [
        (blp(1, 4, 0, &[1, 0x0a]), [191, 80, 7, 170]),
        (blp(3, 8, 0, &[1, 2, 3, 4]), [3, 2, 1, 4]),
        (blp(2, 0, 0, &bc1), [255, 0, 0, 255]),
        (blp(2, 0, 0, &[0, 0, 1, 0, 3, 0, 0, 0]), [0, 0, 0, 255]),
        (blp(2, 1, 0, &[0, 0, 1, 0, 3, 0, 0, 0]), [0, 0, 0, 0]),
        (blp(2, 4, 1, &bc2), [255, 0, 0, 170]),
        (blp(2, 8, 7, &bc3), [255, 0, 0, 222]),
    ];
    for (bytes, rgba) in fixtures {
        let texture = asset::decode_blp2(&bytes, &options).unwrap();
        assert_eq!(texture.rgba, rgba);
        for end in 0..bytes.len() {
            assert!(asset::decode_blp2(&bytes[..end], &options).is_err());
        }
    }
    let mut bytes = blp(3, 8, 0, &[1, 2, 3, 4]);
    let start = bytes.len() as u32;
    set32(&mut bytes, 20 + 15 * 4, start);
    set32(&mut bytes, 84 + 15 * 4, 4);
    bytes.extend([3, 4, 5, 90]);
    let texture = asset::decode_blp2(
        &bytes,
        &asset::TextureOptions {
            mipmap: 15,
            channel: asset::Channel::Alpha,
            max_pixels: 1,
        },
    )
    .unwrap();
    assert_eq!(texture.rgba, [90, 90, 90, 255]);
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir(&game).unwrap();
    assert!(matches!(
        asset::export_raw(&bytes, &game.join("deny"), std::slice::from_ref(&game)),
        Err(Error::Output(_))
    ));
    for (format, name) in [
        (asset::ImageFormat::Png, "texture.png"),
        (asset::ImageFormat::Webp, "texture.webp"),
    ] {
        let file = asset::export_texture(
            &texture,
            format,
            &dir.path().join(name),
            std::slice::from_ref(&game),
        )
        .unwrap();
        let png = image::open(file).unwrap().into_rgba8();
        assert_eq!(png.into_raw(), texture.rgba);
    }
}

fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut encoded = id.to_vec();
    encoded.extend((payload.len() as u32).to_le_bytes());
    encoded.extend(payload);
    if payload.len() % 2 == 1 {
        encoded.push(0);
    }
    encoded
}

#[test]
fn avi_rejects_video_chunks_without_vp9_metadata() {
    let movi = chunk(
        b"LIST",
        &[b"movi", chunk(b"00dc", b"vp9").as_slice()].concat(),
    );
    let raw = Bytes::from(chunk(b"RIFF", &[b"AVI ", movi.as_slice()].concat()));
    assert!(matches!(
        asset::demux_avi(raw, &Default::default()),
        Err(Error::Unsupported("AVI video codec"))
    ));
}

#[test]
fn avi_frames_are_borrowed_and_bounded() {
    let mut strf = [0; 40];
    set32(&mut strf, 4, 32);
    set32(&mut strf, 8, 16);
    strf[16..20].copy_from_slice(b"VP90");
    let frame = chunk(b"00dc", b"abc");
    let audio = chunk(b"01wb", b"audio");
    let list = chunk(
        b"LIST",
        &[
            b"movi",
            frame.as_slice(),
            audio.as_slice(),
            frame.as_slice(),
        ]
        .concat(),
    );
    let avih = chunk(b"avih", &10_000_u32.to_le_bytes());
    let format = chunk(b"strf", &strf);
    let riff = Bytes::from(chunk(
        b"RIFF",
        &[b"AVI ", avih.as_slice(), format.as_slice(), list.as_slice()].concat(),
    ));
    let complete = asset::demux_avi(riff.clone(), &Default::default()).unwrap();
    assert_eq!(
        (complete.width, complete.height, complete.frames.len()),
        (32, 16, 2)
    );
    assert_eq!(complete.frames[1].timestamp_us, 10_000);
    let opts = asset::AviOptions {
        max_frames: 1,
        max_bytes: 3,
        allow_partial: true,
    };
    let partial = asset::demux_avi(riff.clone(), &opts).unwrap();
    assert!(partial.truncated.is_some());
    let frame = &partial.frames[0];
    assert_eq!(&frame.payload(&riff).unwrap()[..], b"abc");
    assert_eq!(
        frame.payload(&riff).unwrap().as_ptr(),
        riff[frame.offset..].as_ptr()
    );
    let opts = asset::AviOptions {
        allow_partial: false,
        ..opts
    };
    assert!(matches!(
        asset::demux_avi(riff.clone(), &opts),
        Err(Error::Limit(_))
    ));
    for end in 0..riff.len() {
        assert!(asset::demux_avi(riff.slice(..end), &Default::default()).is_err());
    }
}

#[test]
fn listfile_accepts_semicolons_in_csv_paths_and_normalizes_deserialized_entries() {
    let raw = b"\xef\xbb\xbf2,\"Folder\\A;B.blp\"\n3,\"  \"\n1;other\n";
    let list =
        listfile::Listfile::parse_text(listfile::Format::CommunityCsv, raw, &Default::default())
            .unwrap();
    assert_eq!(list.rejected, 1);
    let query = listfile::Query {
        file_id: Some(2),
        ..Default::default()
    };
    assert_eq!(list.search(&query).entries[0].path, "folder/a;b.blp");
    let restored: listfile::Listfile = serde_json::from_value(serde_json::json!({
        "format":"community-csv", "rejected":0,
        "entries":[{"id":2,"path":" Folder\\A;B.blp "},{"id":1,"path":"Other"},{"id":2,"path":"folder/a;b.blp"}]
    })).unwrap();
    assert_eq!(restored.search(&query), list.search(&query));
    assert_eq!(
        restored.search(&Default::default()),
        list.search(&Default::default())
    );
}

#[test]
fn listfile_preserves_unicode_aliases_and_limits_across_text_blocks() {
    use listfile::{Format, Limits, Listfile, Query};
    let mut input = "\u{feff}+0000000000000042,\"  İ\\ΟΣ\\A\"\"B.BLP  \"\r\n4294967295;LAST\n#"
        .as_bytes()
        .to_vec();
    input.extend(std::iter::repeat_n(b'x', 1024 * 1024));
    input.extend_from_slice(b"\n#\xff\n4294967296;overflow\n0;zero\n3;bad\0path\n");
    input.extend_from_slice("42,other\n\u{feff}42;i\u{307}/ος/a\"b.blp\n1;FIRST".as_bytes());

    let list = Listfile::parse_text(Format::CommunityCsv, &input, &Limits::default()).unwrap();
    let expected = serde_json::json!({
        "format": "community-csv", "rejected": 4,
        "entries": [
            {"id": 1, "path": "first"},
            {"id": 42, "path": "i\u{307}/ος/a\"b.blp"},
            {"id": 42, "path": "other"},
            {"id": u32::MAX, "path": "last"},
        ]
    });
    assert_eq!(serde_json::to_value(&list).unwrap(), expected);
    let query = Query {
        file_id: Some(42),
        path: Some(" İ\\ΟΣ\\A\"B.BLP ".into()),
        query: Some("ΟΣ".into()),
        extension: Some("..BLP".into()),
        limit: 0,
    };
    assert!(list.search(&query).truncated);
    let found = list.search(&Query { limit: 1, ..query });
    assert_eq!(found.entries[0].path, "i\u{307}/ος/a\"b.blp");
    assert!(!found.truncated);
    assert!(matches!(
        Listfile::parse_text(
            Format::CommunityCsv,
            &input,
            &Limits {
                entries: 4,
                ..Limits::default()
            }
        ),
        Err(Error::Limit("listfile entries"))
    ));
}

#[test]
fn both_text_listfiles_and_binary_listfile_find_the_same_bounded_paths() {
    let raw = b"\xef\xbb\xbf12;Interface\\Icons\\Lychee.BLP\r\n22,\"other/lychee.blp\"\n22,other/lychee.blp\n";
    let opts = listfile::Query {
        query: Some("LYCHEE".into()),
        extension: Some(".BLP".into()),
        limit: 1,
        ..Default::default()
    };
    let mut paths = Vec::new();
    for format in [
        listfile::Format::CommunityCsv,
        listfile::Format::WowexportText,
    ] {
        let list = listfile::Listfile::parse_text(format, raw, &Default::default()).unwrap();
        let matches = list.search(&opts);
        assert!(matches.truncated);
        paths.push(matches.entries[0].clone());
    }
    let index = [0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 0, 22, 0, 0, 0, 0, 2];
    let pools: BTreeMap<_, _> = listfile::Listfile::binary_components()
        .map(|name| {
            (
                name.to_owned(),
                match name {
                    "listfile-id-index.dat" => index.as_slice(),
                    "listfile-strings.dat" => b"interface/icons/lychee.blp\0",
                    "listfile-pf-textures.dat" => b"other/lychee.blp\0",
                    _ => b"",
                },
            )
        })
        .collect();
    let binary = listfile::Listfile::parse_binary(&pools, &Default::default()).unwrap();
    paths.push(binary.search(&opts).entries[0].clone());
    assert!(paths.windows(2).all(|w| w[0] == w[1]));
    let second = binary.search(&listfile::Query {
        file_id: Some(22),
        path: Some("OTHER\\LYCHEE.BLP".into()),
        ..Default::default()
    });
    assert_eq!(second.entries[0].id, 22);
}

#[test]
fn dbd_layout_overrides_build_and_keeps_array_and_relation_types() {
    let dbd = dbd::parse("COLUMNS\nint ID\nint<Test::ID> Parent?\nstring Label\n\nBUILD 1.0.0.1-1.0.0.9\n$id$ID<32>\nLabel\n\nLAYOUT 12345678\nBUILD 2.0.0.1\n$noninline,id$ID<u32>\n$noninline,relation$Parent<u16>\nLabel[1]\n").unwrap();
    let selected = dbd.select(Some(0x12345678), Some("1.0.0.4")).unwrap();
    assert_eq!(selected.fields[0].kind, dbd::Kind::Uint);
    assert_eq!(
        selected.fields[1].foreign_key.as_ref().unwrap().table,
        "Test"
    );
    assert!(!selected.fields[1].verified);
    assert!(selected.fields[1].relation);
    assert_eq!(selected.fields[2].elements, Some(1));
    let build = dbd.select(None, Some("1.0.0.4")).unwrap();
    assert_eq!(build.fields.len(), 2);
    assert!(dbd.select(None, Some("1.0.1.4")).is_err());
}

#[test]
fn dbd_validates_only_the_selected_layout() {
    let doc = dbd::parse(concat!(
        "COLUMNS\nuint ID\nfloat Legacy\n",
        "LAYOUT 11111111\nBUILD 7.3.2.25549\n$id$ID\n$noninline,relation$Legacy\n",
        "LAYOUT 22222222\n$id$ID\n",
    ))
    .unwrap();
    assert_eq!(doc.select(Some(0x22222222), None).unwrap().fields.len(), 1);
    for (layout, build) in [(Some(0x11111111), None), (None, Some("7.3.2.25549"))] {
        assert!(matches!(
            doc.select(layout, build),
            Err(Error::Invalid("DBD field definition"))
        ));
    }
}

#[test]
fn avi_maps_vp9_track_after_audio_and_uses_stream_rate() {
    let mut video = [0; 56];
    video[..8].copy_from_slice(b"vidsVP90");
    set32(&mut video, 20, 1001);
    set32(&mut video, 24, 30000);
    set32(&mut video, 28, 2);
    let mut audio = [0; 56];
    audio[..4].copy_from_slice(b"auds");
    let audio = chunk(
        b"LIST",
        &[
            b"strl",
            chunk(b"strh", &audio).as_slice(),
            chunk(b"strf", &[0; 44]).as_slice(),
        ]
        .concat(),
    );
    let video = chunk(
        b"LIST",
        &[b"strl", chunk(b"strh", &video).as_slice()].concat(),
    );
    let tracks = chunk(
        b"LIST",
        &[b"hdrl", audio.as_slice(), video.as_slice()].concat(),
    );
    let movi = chunk(
        b"LIST",
        &[
            b"movi",
            chunk(b"00wb", b"audio").as_slice(),
            chunk(b"01dc", b"vp9").as_slice(),
            chunk(b"01dc", b"next").as_slice(),
        ]
        .concat(),
    );
    let raw = Bytes::from(chunk(
        b"RIFF",
        &[b"AVI ", tracks.as_slice(), movi.as_slice()].concat(),
    ));
    let result = asset::demux_avi(raw.clone(), &Default::default()).unwrap();
    assert_eq!(result.frame_duration_us, 33_366);
    assert_eq!(result.frames.len(), 2);
    assert_eq!(result.frames[0].timestamp_us, 66_733);
    assert_eq!(result.frames[1].timestamp_us, 100_100);
    assert_eq!(&result.frames[0].payload(&raw).unwrap()[..], b"vp9");
}

fn append_mip(bytes: &mut Vec<u8>, level: usize, size: usize, fill: u8) {
    let offset = bytes.len();
    set32(bytes, 20 + 4 * level, offset as u32);
    set32(bytes, 84 + 4 * level, size as u32);
    bytes.resize(offset + size, fill);
}

#[test]
fn blp2_gpu_preserves_bc_blocks_and_partial_tail_mips() {
    use asset::{Blp2Encoding as E, Blp2GpuFormat as F};
    for (alpha, mode, block, encoding, format) in [
        (0, 0, 8, E::Dxt1, F::Bc1Srgb),
        (4, 1, 16, E::Dxt3, F::Bc2Srgb),
        (8, 7, 16, E::Dxt5, F::Bc3Srgb),
    ] {
        let mut raw = blp(2, alpha, mode, &vec![10; 4 * block]);
        set32(&mut raw, 12, 7);
        set32(&mut raw, 16, 5);
        for level in 1..3 {
            append_mip(&mut raw, level, block, level as u8);
        }
        let header = asset::inspect_blp2_header(&raw[..148]).unwrap();
        assert_eq!(
            (
                header.width,
                header.height,
                header.encoding,
                header.mip_count
            ),
            (7, 5, encoding, Some(3))
        );
        let prefix = asset::inspect_blp2_header(&raw[..20]).unwrap();
        assert_eq!(
            (prefix.width, prefix.height, prefix.mip_count),
            (7, 5, None)
        );
        let gpu = asset::extract_blp2_gpu_payload(&raw).unwrap();
        assert_eq!((gpu.width, gpu.height, gpu.format), (7, 5, format));
        assert_eq!(
            gpu.mips
                .iter()
                .map(|m| (m.width, m.height, m.bytes.clone()))
                .collect::<Vec<_>>(),
            [
                (7, 5, vec![10; 4 * block]),
                (3, 2, vec![1; block]),
                (1, 1, vec![2; block])
            ]
        );
    }
}

#[test]
fn blp2_gpu_keeps_complete_blocks_from_retail_panel_button() {
    let mut raw = blp(2, 8, 1, &[0; 4096]);
    set32(&mut raw, 12, 128);
    set32(&mut raw, 16, 32);
    for (level, size) in [1024, 256, 64, 16, 16, 16, 16].into_iter().enumerate() {
        append_mip(&mut raw, level + 1, size, 0);
    }
    let payload = asset::extract_blp2_gpu_payload(&raw).unwrap();
    assert_eq!(
        payload
            .mips
            .iter()
            .map(|m| (m.width, m.height))
            .collect::<Vec<_>>(),
        [(128, 32), (64, 16), (32, 8), (16, 4)]
    );
    set32(&mut raw, 84 + 4 * 5, 15);
    assert!(asset::extract_blp2_gpu_payload(&raw).is_err());
}

#[test]
fn blp2_dalaran_loose_icon_has_an_extra_block_and_eof_sentinels() {
    let mut raw = blp(2, 8, 7, &[0; 4096]);
    set32(&mut raw, 12, 64);
    set32(&mut raw, 16, 64);
    for (i, size) in [1024, 256, 64, 16, 16, 16, 16].into_iter().enumerate() {
        append_mip(&mut raw, i + 1, size, i as u8);
    }
    let end = raw.len() as u32;
    for i in 8..16 {
        set32(&mut raw, 20 + i * 4, end);
    }
    assert_eq!(
        asset::decode_blp2(&raw, &Default::default())
            .unwrap()
            .rgba
            .len(),
        64 * 64 * 4
    );
    let gpu = asset::extract_blp2_gpu_payload(&raw).unwrap();
    assert_eq!(gpu.mips.len(), 7);
    assert_eq!(gpu.mips.last().unwrap().bytes, [5; 16]);
    set32(&mut raw, 20 + 8 * 4, end - 1);
    assert!(asset::extract_blp2_gpu_payload(&raw).is_err());
}

#[test]
fn blp2_uploads_one_stored_image_when_all_mips_alias_the_base() {
    // Some addon exporters repeat the full BC3 image in every directory slot.
    let mut raw = blp(2, 8, 7, &[0x66; 1024]);
    set32(&mut raw, 12, 32);
    set32(&mut raw, 16, 32);
    for level in 1..6 {
        set32(&mut raw, 20 + 4 * level, 148);
        set32(&mut raw, 84 + 4 * level, 1024);
    }
    let gpu = asset::extract_blp2_gpu_payload(&raw).unwrap();
    assert_eq!(gpu.mips.len(), 1);
    assert_eq!(gpu.mips[0].bytes, raw[148..]);
    assert_eq!(asset::inspect_blp2_header(&raw).unwrap().mip_count, Some(1));
}

#[test]
fn blp2_gpu_rejects_invalid_dimensions_directory_and_late_mip_lengths() {
    let base = blp(2, 0, 0, &[0; 8]);
    for end in 0..base.len() {
        assert!(asset::extract_blp2_gpu_payload(&base[..end]).is_err());
    }
    for (at, value) in [
        (12, 0),
        (16, 0),
        (20, 0),
        (20, 147),
        (84, 0),
        (84, 7),
        (24, 149),
        (88, 8),
    ] {
        let mut bad = base.clone();
        set32(&mut bad, at, value);
        assert!(
            asset::extract_blp2_gpu_payload(&bad).is_err(),
            "{at} {value}"
        );
    }
    for (offset, len) in [(148, 8), (156, 7), (156, 9), (u32::MAX, 8)] {
        let mut bad = base.clone();
        bad.extend([0; 8]);
        set32(&mut bad, 24, offset);
        set32(&mut bad, 88, len);
        assert!(asset::extract_blp2_gpu_payload(&bad).is_err());
    }
    let mut bad = base.clone();
    bad[8] = 4;
    assert!(asset::inspect_blp2_header(&bad).is_err());
    let mut overflow = blp(2, 8, 7, &[0; 16]);
    set32(&mut overflow, 12, u32::MAX);
    set32(&mut overflow, 16, u32::MAX);
    assert!(asset::extract_blp2_gpu_payload(&overflow).is_err());
}

#[test]
fn blp2_gpu_converts_palette_and_bgra_base_level() {
    for (raw, expected) in [
        (blp(1, 4, 0, &[1, 10]), [191, 80, 7, 170]),
        (blp(3, 8, 0, &[1, 2, 3, 4]), [3, 2, 1, 4]),
    ] {
        let gpu = asset::extract_blp2_gpu_payload(&raw).unwrap();
        assert_eq!(gpu.format, asset::Blp2GpuFormat::Rgba8);
        assert_eq!(
            gpu.mips,
            [asset::Blp2GpuMip {
                width: 1,
                height: 1,
                bytes: expected.to_vec()
            }]
        );
    }
}
#[test]
fn listfile_ordered_text_matches_its_sorted_entry_representation() {
    let csv = (1..=12_000)
        .map(|n| format!("{};Directory\\File_{n}.BLP\r\n", 3 * n))
        .collect::<String>();
    let list = listfile::Listfile::parse_text(
        listfile::Format::CommunityCsv,
        csv.as_bytes(),
        &Default::default(),
    )
    .unwrap();
    let materialized: listfile::Listfile =
        serde_json::from_value(serde_json::to_value(&list).unwrap()).unwrap();
    for id in (0..=902).map(Some).chain([None]) {
        let query = listfile::Query {
            file_id: id,
            query: Some("DIRECTORY/".into()),
            limit: 2,
            ..Default::default()
        };
        assert_eq!(
            list.search(&query),
            materialized.search(&query),
            "id={id:?}"
        );
    }
    for path in ["DIRECTORY\\FILE_9701.BLP", "directory/file_00.blp", "BlP"] {
        for limit in [0, 1, 10] {
            let query = listfile::Query {
                path: Some(path.into()),
                extension: Some(".blp".into()),
                limit,
                ..Default::default()
            };
            assert_eq!(list.search(&query), materialized.search(&query));
        }
    }
}
