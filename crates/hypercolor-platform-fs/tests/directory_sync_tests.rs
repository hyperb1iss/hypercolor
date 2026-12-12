mod support;

use std::fs;

use hypercolor_platform_fs::sync_directory;

#[test]
fn syncing_a_directory_after_creating_an_entry_succeeds() {
    let directory = support::temporary_directory();
    let root = std::env::current_dir().expect("package working directory");
    let name = directory.path().file_name().expect("fixture name");
    assert_eq!(directory.path().as_os_str(), root.join(name).as_os_str());
    fs::write(directory.path().join("entry.json"), b"{}").expect("write entry");

    sync_directory(directory.path()).expect("directory sync succeeds");
}

#[test]
fn syncing_a_missing_directory_reports_not_found() {
    let directory = support::temporary_directory();
    let missing = directory.path().join("missing");

    let error = sync_directory(&missing).expect_err("missing directory cannot sync");

    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}
