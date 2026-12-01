use std::fs;
use std::sync::OnceLock;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use lychee_publish::sqlite_wal::merge_sqlite_wal;
use proptest::prelude::*;
use rusqlite::{Connection, MAIN_DB};

fn snapshot_after(page_size: u32, update: impl FnOnce(&Connection)) -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.sqlite");
    let connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "page_size", page_size)
        .unwrap();
    connection
        .execute_batch(
            "CREATE TABLE fixture (label TEXT); INSERT INTO fixture VALUES ('baseline');",
        )
        .unwrap();
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    connection
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    let base = fs::read(&path).unwrap();
    update(&connection);
    let wal = fs::read(dir.path().join("fixture.sqlite-wal")).unwrap();
    (base, wal)
}

fn snapshot(page_size: u32) -> (Vec<u8>, Vec<u8>) {
    snapshot_after(page_size, |connection| {
        connection
            .execute("UPDATE fixture SET label = 'committed'", [])
            .unwrap();
    })
}

fn read_only(image: &[u8]) -> Connection {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .deserialize_read_exact(MAIN_DB, image, image.len(), true)
        .unwrap();
    connection
}

fn read_label(image: &[u8]) -> String {
    read_only(image)
        .query_row("SELECT label FROM fixture", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn committed_pages_read_back_in_sqlite() {
    for page_size in [512, 4096, 65536] {
        let (db, wal) = snapshot(page_size);
        assert_eq!(read_label(&merge_sqlite_wal(&db, &[]).unwrap()), "baseline");
        assert_eq!(
            read_label(&merge_sqlite_wal(&db, &wal).unwrap()),
            "committed"
        );
    }
}

#[test]
fn invalid_wal_header_and_page_size_are_rejected() {
    let (mut db, wal) = snapshot(512);
    for offset in [0, 7, 11, 15, 31] {
        let mut damaged = wal.clone();
        damaged[offset] ^= 1;
        assert!(
            merge_sqlite_wal(&db, &damaged).is_err(),
            "header offset {offset}"
        );
    }
    db[17] = 3;
    assert!(merge_sqlite_wal(&db, &wal).is_err());
}

#[test]
fn torn_uncommitted_and_invalid_frames_leave_the_last_commit() {
    let (db, wal) = snapshot(512);
    let expected = merge_sqlite_wal(&db, &wal).unwrap();
    assert_eq!(wal.len(), 32 + 24 + 512);
    let mut frame = wal[32..].to_vec();
    let last_checksum = [
        u32::from_be_bytes(frame[16..20].try_into().unwrap()),
        u32::from_be_bytes(frame[20..24].try_into().unwrap()),
    ];
    let label = frame
        .windows(9)
        .position(|part| part == b"committed")
        .unwrap();
    frame[label..label + 9].copy_from_slice(b"discarded");
    frame[4..8].fill(0);
    let little_endian = wal[3] == 0x82;
    let mut checksum = last_checksum;
    for bytes in frame[..8]
        .as_chunks::<8>()
        .0
        .iter()
        .chain(frame[24..].as_chunks::<8>().0)
    {
        let word = |bytes: &[u8]| {
            let word: [u8; 4] = bytes.try_into().unwrap();
            if little_endian {
                u32::from_le_bytes(word)
            } else {
                u32::from_be_bytes(word)
            }
        };
        checksum[0] = checksum[0]
            .wrapping_add(word(&bytes[..4]))
            .wrapping_add(checksum[1]);
        checksum[1] = checksum[1]
            .wrapping_add(word(&bytes[4..]))
            .wrapping_add(checksum[0]);
    }
    frame[16..20].copy_from_slice(&checksum[0].to_be_bytes());
    frame[20..24].copy_from_slice(&checksum[1].to_be_bytes());
    for suffix in [&frame[..], &frame[..frame.len() - 1]] {
        let full_wal = [wal.as_slice(), suffix].concat();
        assert_eq!(merge_sqlite_wal(&db, &full_wal).unwrap(), expected);
    }

    // Mark the same tail as committed without updating its checksum.
    frame[4..8].copy_from_slice(&wal[36..40]);
    let full_wal = [wal.as_slice(), &frame].concat();
    assert_eq!(merge_sqlite_wal(&db, &full_wal).unwrap(), expected);
}

#[test]
fn authenticated_fixture_blob_survives_a_multipage_commit() {
    let plaintext = b"synthetic artifact payload".repeat(256);
    let key = Aes256Gcm::new_from_slice(&[0x34; 32]).unwrap();
    let wrong_key = Aes256Gcm::new_from_slice(&[0x35; 32]).unwrap();
    let nonce = Nonce::from([0x56; 12]);
    let ciphertext = key.encrypt(&nonce, plaintext.as_slice()).unwrap();
    let (db, wal) = snapshot_after(512, |connection| {
        connection
            .execute_batch("BEGIN; CREATE TABLE payload (data BLOB);")
            .unwrap();
        connection
            .execute("INSERT INTO payload VALUES (?1)", [&ciphertext])
            .unwrap();
        connection.execute_batch("COMMIT;").unwrap();
    });
    let merged = merge_sqlite_wal(&db, &wal).unwrap();
    assert!(merged.len() > db.len(), "fixture must grow the database");
    let connection = read_only(&merged);
    let stored: Vec<u8> = connection
        .query_row("SELECT data FROM payload", [], |row| row.get(0))
        .unwrap();
    assert_eq!(key.decrypt(&nonce, stored.as_slice()).unwrap(), plaintext);
    assert!(wrong_key.decrypt(&nonce, stored.as_slice()).is_err());
    assert!(key.decrypt(&nonce, &stored[..stored.len() - 1]).is_err());
}

proptest! {
    #[test]
    fn arbitrary_and_truncated_buffers_do_not_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..4096),
        split in any::<usize>(),
        cut in any::<usize>(),
    ) {
        static FIXTURE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
        let (db, wal) = FIXTURE.get_or_init(|| snapshot(512));
        let split = split % (bytes.len() + 1);
        let _ = merge_sqlite_wal(&bytes[..split], &bytes[split..]);
        let _ = merge_sqlite_wal(db, &bytes);
        let _ = merge_sqlite_wal(&db[..cut % db.len()], wal);
        let _ = merge_sqlite_wal(db, &wal[..cut % wal.len()]);
    }
}
