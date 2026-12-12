pub(super) fn temporary_directory() -> tempfile::TempDir {
    // Windows compares the requested path to the handle's resolved path.
    // Joining "." would leave a literal dot component in the request.
    let root = std::env::current_dir().expect("package working directory");
    tempfile::Builder::new()
        .prefix("platform-fs-")
        .tempdir_in(root)
        .expect("temporary directory")
}
