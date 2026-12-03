use lychee_core::{
    ChannelCatalog, ChannelId, Envelope, ExitCode, PathSafetyError, ProductCatalog, replace_output,
    resolve_channel, resolve_product, safe_output_path,
};
use proptest::{prelude::*, test_runner::RngSeed};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[test]
fn product_ids_and_aliases_identify_one_product_across_both_catalogs() {
    let products = ProductCatalog::ALL.products;
    let mut ids = HashSet::new();
    let mut aliases = HashSet::new();
    for product in products {
        let id = product.id.as_str();
        assert!(ids.insert(id), "duplicate product ID {id}");
        assert!(products.iter().all(|p| !p.folder.eq_ignore_ascii_case(id)));
        assert_eq!(resolve_product(id).unwrap().id, product.id);
        assert_eq!(resolve_product(product.folder).unwrap().id, product.id);
        assert!(!product.aliases.is_empty(), "{id}");
        for alias in product.aliases {
            assert!(!alias.trim().is_empty(), "{id}");
            assert!(aliases.insert(alias.to_ascii_lowercase()), "{alias}");
            for spelling in [alias.to_ascii_lowercase(), alias.to_ascii_uppercase()] {
                assert_eq!(resolve_product(&spelling).unwrap().id, product.id);
                let channel = resolve_channel(&spelling).unwrap();
                assert_eq!(channel.as_product(), Some(product.id));
                assert_eq!(channel.source_family(), product.id);
            }
        }
    }
}

#[test]
fn alias_matching_uses_only_ascii_case_folding() {
    assert!(resolve_product("wlK").is_err());
    assert!(resolve_channel("wlK").is_err());
}

#[cfg(unix)]
#[test]
fn distinct_non_utf8_installations_have_distinct_state() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = tempfile::tempdir().unwrap();
    let state = |name: &[u8]| {
        lychee_core::default_live_state_dir(&dir.path().join(OsStr::from_bytes(name))).unwrap()
    };
    assert_ne!(state(b"wow-\xff"), state(b"wow-\xfe"));
}

#[test]
fn every_ptr_and_beta_alias_resolves_only_as_a_channel() {
    use ChannelId::{Beta, ClassicBeta, ClassicEraPtr, ClassicPtr, Ptr, Ptr2};
    for id in [Ptr, Ptr2, Beta, ClassicPtr, ClassicBeta, ClassicEraPtr] {
        let spec = ChannelCatalog::ALL
            .channels
            .iter()
            .find(|c| c.id == id)
            .unwrap();
        for alias in spec
            .aliases
            .iter()
            .copied()
            .chain([id.as_str(), spec.folder])
        {
            for spelling in [alias.to_ascii_lowercase(), alias.to_ascii_uppercase()] {
                let channel = resolve_channel(&spelling).unwrap();
                assert_eq!(channel.id, id);
                assert_eq!(channel.as_product(), None);
                assert!(resolve_product(&spelling).is_err(), "{spelling}");
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: RngSeed::Fixed(7201),
        failure_persistence: None,
        ..ProptestConfig::with_cases(64)
    })]

    #[test]
    fn protected_roots_reject_direct_and_traversing_paths(
        parts in prop::collection::vec("part-[a-z0-9]{1,8}", 1..5),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        fs::create_dir(&game).unwrap();
        let roots = std::slice::from_ref(&game);
        let suffix: PathBuf = parts.iter().collect();
        let outside = dir.path().join("game-reports");
        prop_assert!(safe_output_path(&outside.join(&suffix), roots).is_ok());
        for path in [&game, &game.join(&suffix), &outside.join("../game").join(&suffix)] {
            let result = safe_output_path(path, roots);
            prop_assert!(matches!(result, Err(PathSafetyError::Forbidden(_))), "{path:?}: {result:?}");
        }
    }

    #[test]
    fn nul_is_invalid_in_any_component(prefix in "[a-z]{0,8}", suffix in "[a-z]{0,8}") {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{prefix}\0{suffix}")).join("output");
        let result = safe_output_path(&path, &[]);
        prop_assert!(matches!(result, Err(PathSafetyError::InvalidPath(_))), "{result:?}");
    }

    #[cfg(windows)]
    #[test]
    fn win32_rejects_trailing_dots_spaces_and_streams(stem in "file-[a-z0-9]{1,8}") {
        let dir = tempfile::tempdir().unwrap();
        for name in [format!("{stem}."), format!("{stem} "), format!("{stem}:data")] {
            let bad = dir.path().join(name);
            for path in [&bad, &bad.join("output")] {
                let result = safe_output_path(path, &[]);
                prop_assert!(matches!(result, Err(PathSafetyError::InvalidPath(_))), "{path:?}: {result:?}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn win32_rejects_reserved_device_names(ancestor in "dir-[a-z]{1,6}") {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join(ancestor);
        for name in [
            "CON", "prn", "AuX", "NuL", "com1", "lPt1", "COM9", "LPT9",
            "COM¹", "com²", "CoM³", "LPT¹", "lpt²", "LpT³",
        ] {
            for tail in ["", ".txt", "  .txt"] {
                let path = parent.join(format!("{name}{tail}")).join("file");
                prop_assert!(matches!(safe_output_path(&path, &[]), Err(PathSafetyError::InvalidPath(_))), "{path:?}");
            }
        }
        for name in ["console.txt", "com0.log", "com10", "COM10.txt", "lpt99", ".con"] {
            prop_assert!(safe_output_path(&parent.join(name), &[]).is_ok(), "{name}");
        }
    }

    #[test]
    fn writer_error_preserves_original_and_removes_staging_file(
        original in prop::collection::vec(any::<u8>(), 0..128),
        partial in prop::collection::vec(any::<u8>(), 1..128),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("report");
        fs::write(&dest, &original).unwrap();
        let result = replace_output(&dest, |writer| {
            writer.write_all(&partial)?;
            writer.flush()?;
            Err(io::Error::other("injected writer error"))
        });
        prop_assert_eq!(result.unwrap_err().to_string(), "injected writer error");
        prop_assert_eq!(fs::read(&dest).unwrap(), original);
        let entries: Vec<_> = dir.path().read_dir().unwrap().map(|entry| entry.unwrap().path()).collect();
        prop_assert_eq!(entries, vec![dest]);
    }

    #[test]
    fn result_envelopes_round_trip_as_json(
        command in ".{0,20}", message in ".{0,32}", hints in prop::collection::vec(".{0,12}", 0..3),
        data in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let success = Envelope::success(&command, data);
        check_json_round_trip(success, true, 0);
        for code in ExitCode::ALL.into_iter().filter(|code| *code != ExitCode::Complete) {
            let failure = Envelope::failure(&command, code, message.clone(), hints.clone());
            check_json_round_trip(failure, false, code.as_u8());
        }
    }
}

fn check_json_round_trip(envelope: Envelope<Vec<u8>>, ok: bool, code: u8) {
    // The public schemars macro serializes the envelope into a JSON value via Serde.
    let schema = schemars::json_schema!({ "const": envelope }).to_value();
    let wire = &schema["const"];
    assert_eq!(wire["schema"], "lycheedev.result.v2");
    assert_eq!(wire["ok"], ok);
    assert_eq!(wire["exit_code"], code);
    assert_eq!(Envelope::<Vec<u8>>::deserialize(wire).unwrap(), envelope);
}
