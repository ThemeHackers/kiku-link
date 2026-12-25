//! A program that never set how secret files are encrypted
//! (`bt_store::secret_files::set`): nothing is written, least of all as
//! plain text. A test program of its own: the setting is per process.

use bt_store::link_keys::FileLinkKeyStore;

#[test]
fn keys_are_not_written_as_plain_text() {
    let dir = std::env::temp_dir().join(format!("bluecaster-no-secret-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("link_keys.txt");
    bt_store::link_keys::store(&file, &[0, 0xA2, 0xD0, 0, 0, 2], &[7; 16], 4);
    assert!(!file.exists());
    // A file that is there stays as it is
    std::fs::write(&file, "00-A2-D0-00-00-02 00112233445566778899aabbccddeeff 4\n").unwrap();
    let before = std::fs::read(&file).unwrap();
    assert!(FileLinkKeyStore::open(&file).entries().is_empty());
    bt_store::link_keys::store(&file, &[0, 0xA2, 0xD0, 0, 0, 3], &[7; 16], 4);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}
