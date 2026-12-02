use std::collections::HashSet;
use std::fs;
use std::path::Path;

use lychee_core::{
    PathSafetyError, ProductCatalog, ProductId, display_path, fuzzy_suggest, resolve_product,
    safe_output_path,
};
use proptest::prelude::*;

#[test]
fn resolves_every_id_and_alias() {
    let mut aliases = HashSet::new();
    for product in ProductCatalog::ALL.products {
        assert_eq!(resolve_product(product.id.as_str()), Ok(*product));
        for alias in product.aliases {
            assert!(
                aliases.insert(alias.to_lowercase()),
                "ambiguous alias {alias}"
            );
            assert_eq!(resolve_product(alias), Ok(*product));
            assert_eq!(resolve_product(&alias.to_uppercase()), Ok(*product));
        }
    }
    assert_eq!(resolve_product("国服时光").unwrap().id, ProductId::Titan);
    assert_eq!(resolve_product("国服正式服").unwrap().id, ProductId::Retail);
    assert_eq!(resolve_product("熊猫人服").unwrap().id, ProductId::Classic);
    assert_eq!(resolve_product("mop").unwrap().id, ProductId::Classic);
    assert_eq!(resolve_product("wlk").unwrap().id, ProductId::Titan);
    assert_eq!(resolve_product("wotlk").unwrap().id, ProductId::Titan);
    assert_eq!(resolve_product("tbc").unwrap().id, ProductId::Anniversary);
    assert_eq!(resolve_product("60怀旧").unwrap().id, ProductId::ClassicEra);
    assert_eq!(
        resolve_product("时光服x").unwrap_err().suggestions[0],
        "titan"
    );
    assert_eq!(
        resolve_product("国服时光服").unwrap_err().suggestions[0],
        "titan"
    );
    assert!(resolve_product("").unwrap_err().suggestions.is_empty());
    assert!(
        resolve_product("xyz123")
            .unwrap_err()
            .suggestions
            .is_empty()
    );
    assert!(fuzzy_suggest("", &["retail", "titan"], 3).is_empty());
    assert!(fuzzy_suggest("xyz123", &["retail", "titan"], 3).is_empty());
    assert_eq!(
        fuzzy_suggest("doctor", &["live doctor", "live status", "data db2"], 3)[0],
        "live doctor"
    );
}

#[test]
fn display_path_strips_windows_verbatim_prefixes() {
    assert_eq!(
        display_path(Path::new(r"\\?\D:\Game\World of Warcraft")),
        r"D:\Game\World of Warcraft"
    );
    assert_eq!(
        display_path(Path::new(r"\\?\UNC\server\share\addon")),
        r"\\server\share\addon"
    );
    assert_eq!(display_path(Path::new("relative/path")), "relative/path");
}

#[test]
fn output_path_blocks_direct_and_traversal_destinations() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("Game");
    let allowed = root.path().join("Game-reports");
    fs::create_dir(&game).unwrap();
    fs::create_dir(&allowed).unwrap();
    let forbidden = std::slice::from_ref(&game);
    for candidate in [
        game.clone(),
        game.join("missing/result.json"),
        allowed.join("../Game/another/result.json"),
    ] {
        assert!(
            matches!(
                safe_output_path(&candidate, forbidden),
                Err(PathSafetyError::Forbidden(_))
            ),
            "accepted {candidate:?}"
        );
    }
    assert_eq!(
        safe_output_path(&allowed.join("new/result.json"), forbidden).unwrap(),
        allowed
            .canonicalize()
            .unwrap()
            .join("new")
            .join("result.json")
    );
    assert!(matches!(
        safe_output_path(&allowed.join("nul\0path"), forbidden),
        Err(PathSafetyError::InvalidPath(_))
    ));
}

#[cfg(windows)]
#[test]
fn output_path_blocks_real_windows_junction() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("Game");
    let junction = root.path().join("junction");
    fs::create_dir(&game).unwrap();
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J", "junction", "Game"])
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "mklink failed: {output:?}");
    assert_eq!(
        junction.canonicalize().unwrap(),
        game.canonicalize().unwrap()
    );
    assert_eq!(
        lychee_core::canonical_install_hash(&junction.join("future")).unwrap(),
        lychee_core::canonical_install_hash(&game.join("future")).unwrap()
    );
    assert_eq!(
        lychee_core::ensure_disjoint_roots(&junction.join("future"), &game)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
    let result = safe_output_path(&junction.join("new/output.json"), &[game]);
    fs::remove_dir(&junction).unwrap();
    assert!(
        matches!(result, Err(PathSafetyError::Forbidden(_))),
        "{result:?}"
    );
}

#[cfg(windows)]
#[test]
fn output_path_blocks_missing_path_under_drive_root() {
    let temp = tempfile::tempdir().unwrap();
    let volume = temp.path().ancestors().last().unwrap().to_owned();
    let missing = volume
        .join(temp.path().file_name().unwrap())
        .join("report.json");
    assert!(!missing.exists());
    let result = safe_output_path(&missing, &[volume]);
    assert!(
        matches!(result, Err(PathSafetyError::Forbidden(_))),
        "{result:?}"
    );
}

fn arbitrary_path() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        prop::collection::vec(
            prop_oneof![
                "[A-Za-z0-9]{0,12}",
                Just("../".into()),
                Just(r"..\".into()),
                Just(r"/\".into())
            ],
            0..16
        )
        .prop_map(|parts| parts.concat()),
    ]
}
proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_paths_do_not_panic(path in arbitrary_path()) {
        let _ = safe_output_path(Path::new(&path), &[]);
    }

    #[test]
    fn paths_under_forbidden_root_are_always_rejected(
        segments in prop::collection::vec("[a-zA-Z0-9_-]{1,12}", 1..8),
        separator in prop_oneof![Just("/"), Just("\\")],
        add_parent in any::<bool>(),
    ) {
        let root = tempfile::tempdir().unwrap();
        let game = root.path().join("game");
        fs::create_dir(&game).unwrap();
        fs::create_dir(game.join("existing")).unwrap();
        let directory = if add_parent { game.join("existing/..") } else { game.clone() };
        let suffix = if cfg!(windows) { segments.join(separator) } else { segments.join("/") };
        let outcome = safe_output_path(&directory.join(suffix), &[game]);
        prop_assert!(outcome.is_err(), "accepted {outcome:?}");
    }

    #[test]
    fn arbitrary_product_inputs_are_deterministic(query in any::<String>()) {
        let outcome = resolve_product(&query);
        prop_assert_eq!(&outcome, &resolve_product(&query));
        if let Err(error) = outcome {
            prop_assert!(error.suggestions.len() <= 3);
            prop_assert!(error.suggestions.iter().all(|id| resolve_product(id).is_ok()));
        }
    }

    #[test]
    fn fuzzy_suggestions_are_bounded_distinct_and_deterministic(
        query in any::<String>(),
        candidates in prop::collection::vec(".{0,24}", 0..16),
        max in 0usize..20,
    ) {
        let mut inputs: Vec<_> = candidates.iter().map(String::as_str).collect();
        inputs.extend(candidates.iter().map(String::as_str));
        let suggested = fuzzy_suggest(&query, &inputs, max);
        let input_count = candidates.iter().map(|candidate| candidate.to_lowercase()).collect::<HashSet<_>>().len();
        prop_assert!(suggested.len() <= max.min(input_count));
        let unique: HashSet<_> = suggested.iter().map(|value| value.to_lowercase()).collect();
        prop_assert_eq!(unique.len(), suggested.len());
        prop_assert!(suggested.iter().all(|item| candidates.contains(item)));
        inputs.reverse();
        prop_assert_eq!(suggested, fuzzy_suggest(&query, &inputs, max));
    }
}
