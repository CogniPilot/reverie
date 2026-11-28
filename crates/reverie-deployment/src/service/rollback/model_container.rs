//! A rollback to an office that requests the GPU itself stops the model container.
//!
//! The update moved the office's GPU to its model container (`model::model_container`). The
//! original office loads the model in its own container again, so the newer office's model
//! container would hold a second copy in GPU memory. It is stopped, never removed: it holds no
//! data, and an office that moves the GPU again makes it anew or replaces it. Only the container
//! under the model container's name that carries this office's labels is stopped. A failure to
//! stop it never keeps the original office down; its outcome is journaled as
//! `model-container-stop`, and a journal that cannot be written (a full disk) does not keep it
//! down either: the record is best effort, the start of the original office is not.
use super::*;

impl DeploymentService {
    pub(super) fn stop_model_container(&self, operation: &Operation) {
        let plan = &operation.plan;
        // A plan that cannot say whether the GPU moved: the container under the model container's name that carries
        // this office's labels is stopped all the same, so the original office never starts beside it.
        let unreadable = match model::model_container::moved(&plan.source, &plan.body) {
            Ok(false) => return,
            Ok(true) => false,
            Err(_) => true,
        };
        let mut outcome = self.model_container_stopped(&plan.container);
        if unreadable {
            outcome["planUnreadable"] = json!(true);
        }
        let _ = operation.record("model-container-stop", &outcome);
    }

    /// Before an original office that requests the GPU itself is recorded as
    /// restored without any effect, no model container under its name may run:
    /// it would hold a second copy of the model in GPU memory. Nothing is stopped.
    pub(super) fn require_model_container_idle(&self, operation: &Operation) -> Result<()> {
        let plan = &operation.plan;
        if let Ok(false) = model::model_container::moved(&plan.source, &plan.body) {
            return Ok(());
        }
        let name = model::model_container::name(&plan.container);
        match self.engine.named_or_absent(&name)? {
            None => Ok(()),
            Some(container) => require(
                container["State"]["Running"] == false,
                "DEPLOYMENT_MODEL_CONTAINER_RUNNING",
            ),
        }
    }

    fn model_container_stopped(&self, office: &str) -> Value {
        let name = model::model_container::name(office);
        let container = match self.engine.named_or_absent(&name) {
            Ok(Some(container)) => container,
            Ok(None) => return json!({"name":name,"outcome":"ABSENT"}),
            Err(error) => return json!({"name":name,"outcome":"UNKNOWN","code":error.code()}),
        };
        let Some(id) = container["Id"].as_str().filter(|id| model::cid(id).is_ok()) else {
            return json!({"name":name,"outcome":"UNKNOWN","code":"DEPLOYMENT_CANONICAL_ID_REQUIRED"});
        };
        if !model::model_container::made_by(&container, office) {
            return json!({"name":name,"id":id,"outcome":"NOT_THE_OFFICE_MODEL_CONTAINER"});
        }
        if container["State"]["Running"] != true {
            return json!({"name":name,"id":id,"outcome":"NOT_RUNNING"});
        }
        match self.engine.stop(id) {
            Ok(()) => json!({"name":name,"id":id,"outcome":"STOPPED"}),
            Err(error) => json!({"name":name,"id":id,"outcome":"STOP_FAILED","code":error.code()}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::rollback::network_tests::fixture::Fixture;

    #[test]
    fn a_plan_that_cannot_say_whether_the_gpu_moved_still_stops_the_office_model_container() {
        crate::test_namespace::run(
            "service::rollback::model_container::tests::a_plan_that_cannot_say_whether_the_gpu_moved_still_stops_the_office_model_container",
            || {
                let mut f = Fixture::gpu_office();
                // The recorded request names the GPU and still asks for a device itself: what it means cannot be read.
                f.operation.plan.body["HostConfig"]["DeviceRequests"] = json!([{"Driver":"cdi","Count":0,
                    "DeviceIDs":["nvidia.com/gpu=GPU-35850527-2c54-02a5-1563-59b3042f27b0"]}]);
                assert!(
                    model::model_container::moved(&f.operation.plan.source, &f.operation.plan.body)
                        .is_err()
                );
                let model = "9".repeat(64);
                let container = |running: bool| {
                    json!({"Id":model,"Name":"/fixture-model","Config":{"Labels":{
                        "org.reverie.purpose":"office-model-v1","reverie.office.model.office":"fixture"}},
                        "State":{"Running":running,"Pid":if running { 7 } else { 0 }}})
                };
                f.port
                    .set("/containers/fixture-model/json".into(), container(true));
                f.port.effect(
                    format!("POST /containers/{model}/stop?t=30"),
                    vec![(model.as_str(), container(false))],
                );
                f.service.stop_model_container(&f.operation);
                assert_eq!(
                    f.port.posts(),
                    vec![format!("POST /containers/{model}/stop?t=30")]
                );
                let record: Value = serde_json::from_slice(
                    &std::fs::read(f.operation.directory.join("model-container-stop.json"))
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(record["data"]["outcome"], "STOPPED");
                assert_eq!(record["data"]["planUnreadable"], true);
                f.close();
            },
        );
    }
}
