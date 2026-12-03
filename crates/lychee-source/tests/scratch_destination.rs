use lychee_source::index::{Snapshot, SnapshotFile};

#[test]
fn requested_destination_can_match_the_first_scratch_name() {
    // This integration binary starts with its own scratch sequence at zero.
    let dir = tempfile::tempdir().unwrap();
    let destination = dir
        .path()
        .join(format!(".lychee-source-{}-0.tmp", std::process::id()));
    let snapshot = Snapshot::build(
        "collision",
        vec![("Probe.lua".into(), b"return 1".to_vec())],
    )
    .unwrap();
    snapshot.publish(&destination).unwrap();
    assert_eq!(
        SnapshotFile::open(&destination).unwrap().commit(),
        "collision"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
