//! The protected candidate presents its viewer proof before serving.
use super::*;
use crate::service::agent_update::{ControlListener, read_control_request};
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use std::{
    ffi::OsStr,
    io::ErrorKind,
    net::Shutdown,
    os::unix::net::{SocketAddr, UnixStream},
};

const REFUSED: &str = "DEPLOYMENT_EMPLOYEE_TRIAL_UNCONFIRMED";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewerProof {
    operation: String,
    employee_id: String,
    session_id: String,
    session_generation: u64,
    binding_digest: String,
}

impl ViewerProof {
    fn matches(&self, operation: &str) -> bool {
        self.operation == operation
            && super::super::is_uuid(OsStr::new(&self.employee_id))
            && super::super::is_uuid(OsStr::new(&self.session_id))
            && self.session_generation > 0
            && self.binding_digest.len() == 64
            && self
                .binding_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }
}

struct Paths {
    socket: PathBuf,
    completed: PathBuf,
}

fn receipt(proof: ViewerProof, candidate: &str, running: &Value) -> Result<Value> {
    let state = &running["State"];
    require(
        running["Id"] == candidate
            && state["Running"] == true
            && state["Pid"].as_u64().is_some_and(|pid| pid > 0),
        REFUSED,
    )?;
    let epoch = model::string(state, "StartedAt")?;
    require(!epoch.is_empty(), REFUSED)?;
    Ok(json!({"candidate":candidate,"startedAt":epoch,"pid":state["Pid"],"proof":proof}))
}

impl DeploymentService {
    fn employee_trial_paths(&self, operation: &Operation) -> Result<Paths> {
        let control = self.control_bind(&operation.plan.source, REFUSED)?;
        let name = format!("viewer-{}", operation.plan.operation);
        Ok(Paths {
            socket: control.join(format!("{name}.sock")),
            completed: control.join(format!("{name}.ready")),
        })
    }

    pub(super) fn employee_trial_preflight(
        &self,
        operation: &Operation,
        protected_backup: bool,
    ) -> Result<()> {
        if !model::employee_trial(&operation.plan.body, &operation.plan.operation)? {
            return Ok(());
        }
        require(protected_backup, "DEPLOYMENT_BOUNDED_TRIAL_REQUIRED")?;
        self.require_unused_employee_trial(operation)
    }

    fn require_unused_employee_trial(&self, operation: &Operation) -> Result<()> {
        let paths = self.employee_trial_paths(operation)?;
        SocketAddr::from_pathname(&paths.socket)?;
        for path in [paths.socket, paths.completed] {
            require(
                std::fs::symlink_metadata(path)
                    .is_err_and(|error| error.kind() == ErrorKind::NotFound),
                REFUSED,
            )?;
        }
        Ok(())
    }

    pub(super) fn arm_employee_trial(
        &self,
        operation: &Operation,
    ) -> Result<Option<ControlListener>> {
        if !model::employee_trial(&operation.plan.body, &operation.plan.operation)? {
            return Ok(None);
        }
        require(
            operation.compatible_trial()? && operation.verified_snapshot(),
            REFUSED,
        )?;
        self.require_unused_employee_trial(operation)?;
        Ok(Some(ControlListener::bind(
            self.employee_trial_paths(operation)?.socket,
        )?))
    }

    pub(super) fn observe_employee_trial(
        &self,
        operator: ControlListener,
        operation: &Operation,
        candidate: &str,
        deadline: OperationDeadline,
    ) -> Result<()> {
        let deadline = self
            .engine
            .deadline()
            .map_or(deadline, |end| deadline.capped_by(end));
        let end = deadline.readiness();
        let initial = self.engine.container(candidate)?;
        operation.candidate_matches(&initial, &self.engine)?;
        let mut stream = await_peer(&operator, end, || {
            let current = self.engine.container(candidate)?;
            require_same_boot(&initial, &current)
        })?;
        let peer =
            getsockopt(&stream, PeerCredentials).map_err(|_| DeploymentError::new(REFUSED))?;
        require(
            peer.uid() == nix::unistd::geteuid().as_raw() && peer.pid() > 0,
            REFUSED,
        )?;
        self.verify_front_child(candidate, true, Some(peer.pid()))?;
        let proof: ViewerProof = read_control_request(
            &mut stream,
            end.min(Instant::now() + Duration::from_secs(1)),
            REFUSED,
        )?;
        require(proof.matches(&operation.plan.operation), REFUSED)?;
        require_same_boot(&initial, &self.engine.container(candidate)?)?;
        deadline.check()?;
        operation.record(
            model::EMPLOYEE_TRIAL_OBSERVED,
            &receipt(proof, candidate, &initial)?,
        )?;
        let timeout = deadline
            .timeout(Duration::from_secs(1))
            .ok_or_else(|| DeploymentError::new(REFUSED))?;
        stream.set_write_timeout(Some(timeout))?;
        stream.write_all(b"VERIFIED\n")?;
        stream.shutdown(Shutdown::Write)?;
        Ok(())
    }

    pub(super) fn settle_employee_trial(&self, operation: &Operation) -> Result<()> {
        installation::exclusive_json(
            &self.employee_trial_paths(operation)?.completed,
            &json!({"version":1,"operation":operation.plan.operation}),
        )
    }
}

pub(super) fn observation(
    operation: &Operation,
    candidate: &str,
    ready: &Value,
) -> Result<Option<Value>> {
    if !model::employee_trial(&operation.plan.body, &operation.plan.operation)? {
        return Ok(None);
    }
    let observed = operation.read_record(model::EMPLOYEE_TRIAL_OBSERVED)?;
    let proof: ViewerProof = serde_json::from_value(observed["proof"].clone())?;
    require(
        proof.matches(&operation.plan.operation) && observed == receipt(proof, candidate, ready)?,
        REFUSED,
    )?;
    Ok(Some(observed))
}
fn require_same_boot(initial: &Value, current: &Value) -> Result<()> {
    require(
        current["Id"] == initial["Id"]
            && current["State"]["Running"] == true
            && initial["State"]["Pid"] == current["State"]["Pid"]
            && initial["State"]["StartedAt"] == current["State"]["StartedAt"],
        REFUSED,
    )
}

fn await_peer(
    control: &ControlListener,
    end: Instant,
    mut running: impl FnMut() -> Result<()>,
) -> Result<UnixStream> {
    while Instant::now() < end {
        match control.listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                running()?;
                std::thread::sleep(
                    Duration::from_millis(150).min(end.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(DeploymentError::new(REFUSED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::rollback::network_tests::fixture::{Fixture, candidate};

    #[test]
    fn proof_is_scoped_to_the_operation_and_candidate_boot() {
        let operation = "a".repeat(32);
        let candidate = "b".repeat(64);
        let mut proof = ViewerProof {
            operation: operation.clone(),
            employee_id: "11111111-1111-4111-8111-111111111111".into(),
            session_id: "22222222-2222-4222-8222-222222222222".into(),
            session_generation: 1,
            binding_digest: "c".repeat(64),
        };
        assert!(proof.matches(&operation));
        assert!(!proof.matches(&"d".repeat(32)));
        proof.session_generation = 0;
        assert!(!proof.matches(&operation));
        proof.session_generation = 1;
        let current = json!({"Id":candidate,"State":{"StartedAt":"boot","Pid":41,"Running":true}});
        let recorded = receipt(proof, &candidate, &current).unwrap();
        assert_eq!(recorded["candidate"], candidate);
        assert_eq!(recorded["startedAt"], "boot");
        assert_eq!(recorded["pid"], 41);
        assert!(require_same_boot(&current, &current).is_ok());
        for (field, value) in [
            ("StartedAt", json!("restart")),
            ("Pid", json!(42)),
            ("Running", json!(false)),
        ] {
            let mut replaced = current.clone();
            replaced["State"][field] = value;
            assert!(require_same_boot(&current, &replaced).is_err());
        }
    }

    #[test]
    fn a_real_socket_requires_the_candidate_front_child_before_acknowledging() {
        crate::test_namespace::run(
            "service::apply::employee_trial::tests::a_real_socket_requires_the_candidate_front_child_before_acknowledging",
            socket_scenario,
        );
    }

    fn socket_scenario() {
        let mut fixture = Fixture::new();
        let id = fixture.operation.candidate().unwrap();
        let operation = fixture.operation.plan.operation.clone();
        fixture.operation.plan.body["Labels"][model::EMPLOYEE_TRIAL_LABEL] = json!("1");
        model::pin_employee_trial(&mut fixture.operation.plan.body, &operation).unwrap();
        let mut running = candidate(&fixture.operation);
        running["State"]["StartedAt"] = json!("sample");
        running["State"]["Pid"] = json!(41);
        running["State"]["Running"] = json!(true);
        running["State"]["Status"] = json!("running");
        fixture
            .port
            .set(format!("/containers/{id}/json"), running.clone());
        let proof = json!({
            "operation":operation,"employeeId":"11111111-1111-4111-8111-111111111111",
            "sessionId":"22222222-2222-4222-8222-222222222222","sessionGeneration":1,"bindingDigest":"c".repeat(64)
        });
        let top = format!("/containers/{id}/top?ps_args=-eo%20pid,ppid,comm");
        for admitted in [false, true] {
            let pid = std::process::id() + u32::from(!admitted);
            fixture.port.set(
                top.clone(),
                json!({"Processes":[["10","1","reverie-front"],[pid.to_string(),"10","node"]]}),
            );
            let path = PathBuf::from("/tmp/deployment/viewer-test.sock");
            let listener = ControlListener::bind(path.clone()).unwrap();
            let mut client = UnixStream::connect(path).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            client
                .write_all(&serde_json::to_vec(&proof).unwrap())
                .unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let result = fixture.service.observe_employee_trial(
                listener,
                &fixture.operation,
                &id,
                OperationDeadline::Initial(Instant::now() + Duration::from_secs(3)),
            );
            assert_eq!(result.is_ok(), admitted, "{result:?}");
            let mut reply = String::new();
            let _ = client.read_to_string(&mut reply);
            assert_eq!(reply == "VERIFIED\n", admitted);
            assert_eq!(
                fixture.operation.exists(model::EMPLOYEE_TRIAL_OBSERVED),
                admitted
            );
        }
        assert!(
            observation(&fixture.operation, &id, &running)
                .unwrap()
                .is_some()
        );
        running["State"]["StartedAt"] = json!("next-boot");
        assert!(observation(&fixture.operation, &id, &running).is_err());
        fixture.close();
    }
}
