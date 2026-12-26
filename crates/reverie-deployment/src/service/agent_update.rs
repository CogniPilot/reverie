//! A foreground owner grant. Only the current office API may present a request,
//! and the only effect available is the already prepared, verified release.
use super::*;
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use std::{
    io::{Read, Write},
    num::NonZeroU32,
    os::unix::{
        fs::MetadataExt,
        net::{UnixListener, UnixStream},
    },
};

const DENIED: &str = "DEPLOYMENT_EMPLOYEE_NOT_GRANTED";
const USED: &str = "DEPLOYMENT_EMPLOYEE_ALREADY_ACCEPTED";
const EXPIRED: &str = "DEPLOYMENT_EMPLOYEE_GRANT_EXPIRED";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: String,
    employee: String,
    session: String,
    generation: u64,
    image: String,
}

impl Request {
    fn matches(&self, operation: &str, employee: &str, image: &str) -> bool {
        self.operation == operation
            && self.employee == employee
            && self.image == image
            && super::is_uuid(self.session.as_ref())
            && self.generation > 0
    }
}

impl DeploymentService {
    /// A one-use, time-limited owner selection. No worker-supplied path,
    /// container, build, backup policy or command is ever used.
    pub fn await_employee(
        &self,
        id: &str,
        employee: &str,
        root: &Path,
        seconds: NonZeroU32,
    ) -> Result<DeploymentStatus> {
        self.await_employee_with_live_archive(
            id,
            employee,
            root,
            seconds,
            LiveArchivePlacement::Operation,
        )
    }

    pub fn await_employee_with_live_archive(
        &self,
        id: &str,
        employee: &str,
        root: &Path,
        seconds: NonZeroU32,
        archive: LiveArchivePlacement,
    ) -> Result<DeploymentStatus> {
        let operation = self.effect_operation(id)?;
        self.claimed(&operation)?;
        require(!operation.record_present("employee-accepted")?, USED)?;
        require(
            super::is_uuid(employee.as_ref())
                && self.status(id)?.stage == "PREPARED"
                && operation.plan.live_account_writers.is_none(),
            DENIED,
        )?;
        let source = self.source_current(&operation, true)?;
        let control = self.control_bind(&source, DENIED)?;
        let listener = ControlListener::bind(control.join(format!("update-{id}.sock")))?;
        let outcome = self.wait_for_request(&listener.listener, &operation, employee);
        drop(listener);
        outcome?;
        self.apply_with_live_archive(id, root, Some(seconds), archive)
    }

    pub(super) fn control_bind(&self, source: &Value, refused: &'static str) -> Result<PathBuf> {
        let control = self.installation.root.join("runtime/control");
        installation::private(&control, true)?;
        require(
            control.canonicalize()? == control
                && source["Mounts"].as_array().is_some_and(|mounts| {
                    mounts.iter().any(|m| {
                        m["Type"] == "bind"
                            && m["Destination"] == "/run/reverie-control"
                            && m["Source"].as_str() == control.to_str()
                    })
                }),
            refused,
        )?;
        Ok(control)
    }

    fn wait_for_request(
        &self,
        listener: &UnixListener,
        op: &Operation,
        employee: &str,
    ) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let Ok(request) = self.read_employee(&mut stream, op, end) else {
                continue;
            };
            if !request.matches(
                &op.plan.operation,
                employee,
                &op.plan.preview.candidate_image,
            ) {
                let _ = stream.write_all(b"DENIED\n");
                continue;
            }
            self.source_current(op, true)?;
            require(Instant::now() < end, EXPIRED)?;
            op.record("employee-accepted", &serde_json::to_value(request)?)?;
            // A lost reply must never cause a second attempt.
            let _ = stream.write_all(b"ACCEPTED\n");
            return Ok(());
        }
        Err(DeploymentError::new(EXPIRED))
    }

    fn read_employee(
        &self,
        stream: &mut UnixStream,
        op: &Operation,
        end: Instant,
    ) -> Result<Request> {
        let peer = getsockopt(stream, PeerCredentials).map_err(|_| DeploymentError::new(DENIED))?;
        require(
            peer.uid() == nix::unistd::geteuid().as_raw() && peer.pid() > 0,
            DENIED,
        )?;
        self.verify_front_child(&op.plan.preview.source_id, true, Some(peer.pid()))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        read_control_request(
            stream,
            end.min(Instant::now() + Duration::from_secs(1)),
            DENIED,
        )
    }
}

pub(super) struct ControlListener {
    pub(super) listener: UnixListener,
    path: PathBuf,
    identity: std::fs::Metadata,
}

impl ControlListener {
    pub(super) fn bind(path: PathBuf) -> Result<Self> {
        let listener = UnixListener::bind(&path)?;
        let identity = std::fs::symlink_metadata(&path)?;
        let control = Self {
            listener,
            path,
            identity,
        };
        control.listener.set_nonblocking(true)?;
        Ok(control)
    }
}

impl Drop for ControlListener {
    fn drop(&mut self) {
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.ino() == self.identity.ino() && m.dev() == self.identity.dev())
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(super) fn read_control_request<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
    deadline: Instant,
    refused: &'static str,
) -> Result<T> {
    let mut bytes = [0; 1025];
    let mut size = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        require(!remaining.is_zero() && size < bytes.len(), refused)?;
        stream.set_read_timeout(Some(remaining))?;
        let count = stream.read(&mut bytes[size..])?;
        if count == 0 {
            return Ok(serde_json::from_slice(&bytes[..size])?);
        }
        size += count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_requires_one_complete_bounded_request_before_expiry() {
        let body = br#"{"employee":"e","session":"s","generation":1,"image":"i","operation":"o"}"#;
        let (mut receiver, mut sender) = UnixStream::pair().unwrap();
        sender.write_all(body).unwrap();
        assert!(read_control_request::<Request>(&mut receiver, Instant::now(), DENIED).is_err());
        sender.shutdown(std::net::Shutdown::Write).unwrap();
        let end = Instant::now() + Duration::from_secs(2);
        assert_eq!(
            read_control_request::<Request>(&mut receiver, end, DENIED)
                .unwrap()
                .operation,
            "o"
        );
        for malformed in [body.repeat(2), [body.as_slice(), &[b' '; 1024]].concat()] {
            let (mut receiver, mut sender) = UnixStream::pair().unwrap();
            sender.write_all(&malformed).unwrap();
            drop(sender);
            assert!(read_control_request::<Request>(&mut receiver, end, DENIED).is_err());
        }
    }

    #[test]
    fn scope_requires_exact_employee_operation_image_and_session() {
        let employee = "aaaaaaaa-1111-2222-3333-444444444444";
        let mut body = json!({"employee":employee,"session":employee,"generation":1,"image":"reviewed","operation":"ready"});
        let mut request: Request = serde_json::from_value(body.clone()).unwrap();
        assert!(request.matches("ready", employee, "reviewed"));
        assert!(!request.matches("other", employee, "reviewed"));
        assert!(!request.matches("ready", "other", "reviewed"));
        assert!(!request.matches("ready", employee, "other"));
        request.generation = 0;
        assert!(!request.matches("ready", employee, "reviewed"));
        body["command"] = json!("ignored");
        assert!(serde_json::from_value::<Request>(body).is_err());
    }
}
