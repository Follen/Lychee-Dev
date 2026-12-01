use std::{fs, path::PathBuf, time::Instant};

use lychee_core::ProductId;
use lychee_source::{
    git_store::{GitSelection, GitStore, read_addon},
    index::{Snapshot, SnapshotFile, Topic},
    ops::{
        ContextQuery, Direction, Query, RefQuery, ValidateOptions, ValidateTarget, context, query,
        refs, validate,
    },
};
use lychee_wow_lua::{api_doc::ApiKind, encoding::Document, flow::FindingKind, toc::parse_toc};

const COMMIT: &str = "18c6d677b605b312f3d813d498404631fb941977";

#[test]
fn retail_pinned_snapshot_and_multifile_addon() {
    let using_override = std::env::var_os("LYCHEE_SOURCE_TEST_MIRROR");
    let mirror = using_override.clone().map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|home| PathBuf::from(home).join(".lycheedev/mirrors/wow-ui-source.git"))
    });
    let Some(mirror) = mirror.filter(|path| path.is_dir()) else {
        assert!(using_override.is_none(), "explicit test mirror is missing");
        eprintln!("SKIP pinned Retail fixture: local mirror unavailable");
        return;
    };
    let store = GitStore::new(mirror);
    let selection = GitSelection::Commit(COMMIT.into());
    if let Err(error) = store.resolve(&selection) {
        assert!(
            using_override.is_none(),
            "explicit mirror lacks pinned commit: {error}"
        );
        eprintln!("SKIP pinned Retail fixture: {error}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("retail.index");
    let start = Instant::now();
    let tree = store.read(&selection).unwrap();
    let read_time = start.elapsed();
    assert_eq!(tree.commit, COMMIT);
    let (_, account_store_toc) = tree
        .files
        .iter()
        .find(|(path, _)| {
            path == "Interface/AddOns/Blizzard_AccountStore/Blizzard_AccountStore.toc"
        })
        .unwrap();
    let account_store = parse_toc(&Document::new(account_store_toc.clone()));
    assert!(
        account_store
            .dependencies
            .iter()
            .any(|load| { load.path == "Blizzard_UIParentPanelManager [AllowLoad game]" })
    );
    let version = tree
        .files
        .iter()
        .find(|(path, _)| path == "version.txt")
        .unwrap();
    assert!(
        String::from_utf8_lossy(&version.1).contains("12.1.5"),
        "{:?}",
        version
    );
    let parse_start = Instant::now();
    Snapshot::from_tree(tree).unwrap().publish(&output).unwrap();
    let build_time = parse_start.elapsed();
    let total_time = start.elapsed();
    let archive_size = output.metadata().unwrap().len();

    let cold_start = Instant::now();
    let index = SnapshotFile::open(&output).unwrap();
    let map_time = cold_start.elapsed();
    let results = query(
        &index,
        &Query {
            text: "C_UnitAuras".into(),
            topic: Some(Topic::Api),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    let cold_time = cold_start.elapsed();
    assert!(
        results
            .items
            .iter()
            .any(|result| result.name == "C_UnitAuras")
    );
    assert!(results.truncated);
    assert!(
        results.coverage.lua_files >= 2_554
            && results.coverage.xml_files >= 1_000
            && results.coverage.toc_files > 300
    );
    let details = context(
        &index,
        &ContextQuery {
            name: "C_UnitAuras".into(),
            examples: Some(4),
            flow: false,
        },
    )
    .unwrap();
    assert!(
        !details.types.is_empty()
            && !details.examples.is_empty()
            && !details.related_events.is_empty()
    );
    assert!(
        details
            .examples
            .iter()
            .any(|example| example.edge.from != "<file>")
    );
    let records = index.api().unwrap();
    assert!(
        records
            .iter()
            .any(|record| record.kind == ApiKind::Event && record.name == "UNIT_AURA")
    );
    assert!(
        records
            .iter()
            .any(|record| record.kind == ApiKind::ScriptObject)
    );
    assert!(
        records
            .iter()
            .any(|record| record.security.contains_key("SecretReturns"))
    );
    let uses = refs(
        &index,
        &RefQuery {
            name: details.examples[0].edge.to.clone(),
            direction: Direction::Incoming,
            ..RefQuery::default()
        },
    )
    .unwrap();
    assert!(!uses.items.is_empty());

    let addon = temp.path().join("Fixture");
    fs::create_dir_all(addon.join("Libs")).unwrap();
    fs::write(addon.join("Fixture.toc"), "## Interface: 120105,120100\n## Dep: Utility [AllowLoad game]\nLibs\\Base.lua\nMain.lua\nView.xml\n").unwrap();
    let dependency = temp.path().join("Utility");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("Utility.toc"),
        "## Interface: 120105\nUtility.lua\n",
    )
    .unwrap();
    fs::write(
        dependency.join("Utility.lua"),
        "function UtilityName() return 'player' end\n",
    )
    .unwrap();
    fs::write(addon.join("Libs/Base.lua"), "local _, ns = ...\nFirst = {}\nfunction First:GetUnit() return UtilityName() end\nSecond = {}\nfunction Second:GetIndex() return 1 end\nns.aura = C_UnitAuras.GetAuraDataByIndex('player', 1, 'HELPFUL')\n").unwrap();
    let main = "local _, ns = ...\nlocal mix = CreateFromMixins(First, Second)\nlocal unit = mix:GetUnit()\nlocal index = mix:GetIndex()\nC_UnitAuras.AddBlockedAura(unit, ns.aura.auraInstanceID)\nC_UnitAuras.MissingFixtureMethod()\nMissingFixtureGlobal()\nPlayerFrame:Show()\n";
    fs::write(addon.join("Main.lua"), main).unwrap();
    fs::write(addon.join("View.xml"), "<Ui>\n<Frame name=\"FixtureFrame\"><Scripts>\n<OnLoad><![CDATA[\n  self:RegisterEvent('UNIT_AURA')\n]]></OnLoad>\n</Scripts></Frame>\n</Ui>").unwrap();
    let tree = read_addon(&addon).unwrap();
    let validated = validate(
        &tree,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            interface: None,
            manifest: None,
        },
        &ValidateOptions { flow: true },
    )
    .unwrap();
    assert!(
        validated
            .closure
            .files
            .iter()
            .any(|path| path == "Utility/Utility.lua")
    );
    assert!(
        validated
            .issues
            .iter()
            .any(|issue| issue.code == "api-unavailable"
                && issue.detail.ends_with("MissingFixtureMethod"))
    );
    assert!(
        validated
            .unresolved
            .iter()
            .any(|edge| edge.to == "MissingFixtureGlobal")
    );
    assert!(
        !validated
            .analysis
            .facts
            .iter()
            .flat_map(|facts| &facts.diagnostics)
            .any(|diag| {
                diag.location.path.ends_with("Main.lua")
                    && diag.location.line == main.lines().count()
                    && matches!(diag.code.as_str(), "undefined-global" | "undefined-field")
            }),
        "{:#?}",
        validated.analysis.facts
    );
    assert!(
        validated
            .analysis
            .facts
            .iter()
            .flat_map(|facts| &facts.relationships)
            .any(|edge| edge.to == "UNIT_AURA"
                && edge.location.line == 4
                && edge.location.path.ends_with("View.xml"))
    );
    assert!(
        !validated
            .analysis
            .facts
            .iter()
            .flat_map(|facts| &facts.diagnostics)
            .any(|diagnostic| {
                diagnostic.location.path.ends_with("View.xml")
                    && matches!(
                        diagnostic.code.as_str(),
                        "syntax-error" | "undefined-global" | "undefined-field"
                    )
            })
    );
    assert!(validated.flow.unwrap().findings.iter().any(|finding| {
        finding.kind == FindingKind::SecretArgument
            && finding.location.path.ends_with("Main.lua")
            && finding
                .chain
                .iter()
                .any(|step| step.detail.contains("GetAuraDataByIndex"))
    }));
    eprintln!(
        "retail fixture {COMMIT}: {} files ({} Lua, {} XML, {} TOC), {} API records, {} syntax issues, {} metadata gaps; git {read_time:?}, build+publish {build_time:?}, end-to-end {total_time:?}, archive {archive_size} bytes, fresh mmap open+verification {map_time:?}, open+query {cold_time:?}, query {:?}",
        results.coverage.files,
        results.coverage.lua_files,
        results.coverage.xml_files,
        results.coverage.toc_files,
        results.coverage.api_records,
        results.coverage.syntax_issues,
        results.coverage.metadata_issues,
        cold_time - map_time
    );
}
