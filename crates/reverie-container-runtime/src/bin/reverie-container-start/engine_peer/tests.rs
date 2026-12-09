use super::*;
use std::{
    fs,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::UnixListener,
    },
    path::PathBuf,
};

#[test]
fn only_the_goal_scan_accepts_arguments_and_docker_cannot_select_another_host() {
    let command =
        |args: &[&str]| fixed_command(&args.iter().map(OsString::from).collect::<Vec<_>>());
    assert!(command(&["container", "ls", "--no-trunc", "--quiet"]));
    assert!(command(&[
        "image", "inspect", "--format", "{{.Id}}", "sha256:a"
    ]));
    for args in [
        &["container", "ls", "--host", "tcp://other"][..],
        &["container", "ls", "--context=other"],
        &["container", "ls", "--config=/tmp/other"],
        &["container", "ls", "-Htcp://other"],
        &["container", "rm", "other"],
    ] {
        assert!(!command(args));
    }
}

struct SocketFixture {
    directory: PathBuf,
    path: PathBuf,
    listener: UnixListener,
}

impl SocketFixture {
    fn new() -> Self {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let name = u64::from_ne_bytes(random);
        let directory = std::env::temp_dir().join(format!("peer-{name:x}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let path = directory.join("sock");
        let short = File::open(&directory).unwrap();
        let listener =
            UnixListener::bind(format!("/proc/self/fd/{}/sock", short.as_raw_fd())).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660)).unwrap();
        Self {
            directory,
            path,
            listener,
        }
    }
}

impl Drop for SocketFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn connects_through_the_pinned_socket_and_reports_its_filesystem_identity() {
    let fixture = SocketFixture::new();
    let stamp = fixture.path.symlink_metadata().unwrap();
    let uid = nix::unistd::geteuid().as_raw();
    let socket = EngineSocket::authenticated(&fixture.path, uid).unwrap();
    assert_eq!(socket.stamp, (stamp.dev(), stamp.ino()));
    // Metadata and the selected inode stay valid while the expected peer UID changes.
    assert_eq!(
        socket.require_peer(uid ^ 1).unwrap_err().to_string(),
        "socket peer"
    );
}

#[test]
fn refuses_a_symlink_a_regular_file_and_an_overbroad_socket_mode() {
    let fixture = SocketFixture::new();
    let alias = fixture.directory.join("alias");
    let regular = fixture.directory.join("file");
    let uid = nix::unistd::geteuid().as_raw();
    symlink(&fixture.path, &alias).unwrap();
    File::create(&regular).unwrap();
    fs::set_permissions(&fixture.path, fs::Permissions::from_mode(0o666)).unwrap();
    for path in [alias, regular, fixture.path.clone()] {
        assert!(EngineSocket::authenticated(&path, uid).is_err());
    }
}

#[test]
fn a_replaced_path_cannot_redirect_the_cli_or_join_the_same_scan() {
    let fixture = SocketFixture::new();
    let uid = nix::unistd::geteuid().as_raw();
    let socket = EngineSocket::authenticated(&fixture.path, uid).unwrap();
    fixture.listener.accept().unwrap();

    fs::rename(&fixture.path, fixture.directory.join("previous")).unwrap();
    let replacement = UnixListener::bind(&fixture.path).unwrap();
    fs::set_permissions(&fixture.path, fs::Permissions::from_mode(0o660)).unwrap();

    let changed = EngineSocket::authenticated(&fixture.path, uid).unwrap();
    replacement.accept().unwrap();
    assert!(changed.cli_endpoint(socket.stamp).is_err());

    let endpoint = socket.cli_endpoint(socket.stamp).unwrap();
    let _connection = UnixStream::connect(endpoint.strip_prefix("unix://").unwrap()).unwrap();
    fixture.listener.set_nonblocking(true).unwrap();
    fixture.listener.accept().unwrap();
    replacement.set_nonblocking(true).unwrap();
    assert_eq!(
        replacement.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
