use std::os::unix::net::UnixListener;
use std::path::Path;

pub(super) fn create_socket_entry(path: &Path) {
    // Only the fixture suffix needs to fit in sockaddr_un.
    let root = std::env::current_dir().expect("package working directory");
    let relative = path.strip_prefix(root).expect("socket inside the fixture");
    UnixListener::bind(relative).expect("bind fixture socket");
}
