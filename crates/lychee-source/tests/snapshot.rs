use lychee_source::index::{Snapshot, SnapshotFile};
use proptest::prelude::*;
use std::fs;

proptest! {
    #[test]
    fn archive_round_trips_and_rejects_corruption(raw in proptest::collection::vec(any::<u8>(), 0..256)) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.index");
        let snapshot = Snapshot::build("fixture", vec![("Addon/Code.lua".into(), raw.clone())]).unwrap();
        snapshot.publish(&path).unwrap();
        {
            let read = SnapshotFile::open(&path).unwrap();
            prop_assert_eq!(read.file("Addon/Code.lua").unwrap(), raw);
        }
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&path, &bytes).unwrap();
        prop_assert!(SnapshotFile::open(&path).is_err());
        fs::write(&path, &bytes[..last]).unwrap();
        prop_assert!(SnapshotFile::open(&path).is_err());
        prop_assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[test]
fn concurrent_publish_is_idempotent_and_abort_cleans_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("published.index");
    let snapshot =
        Snapshot::build("same", vec![("Code.lua".into(), b"return 1".to_vec())]).unwrap();
    std::thread::scope(|scope| {
        let left = scope.spawn(|| snapshot.publish(&path));
        let right = scope.spawn(|| snapshot.publish(&path));
        left.join().unwrap().unwrap();
        right.join().unwrap().unwrap();
    });
    let other =
        Snapshot::build("different", vec![("Code.lua".into(), b"return 2".to_vec())]).unwrap();
    let opened = SnapshotFile::open(&path).unwrap();
    assert!(other.publish(&path).is_err());
    assert_eq!(opened.file("Code.lua"), Some(b"return 1".as_slice()));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
