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
        // Without the plan's answer the office cannot tell whether a model container is its own to stop.
        if !model::model_container::moved(&plan.source, &plan.body).unwrap_or(false) {
            return;
        }
        let outcome = self.model_container_stopped(&plan.container);
        let _ = operation.record("model-container-stop", &outcome);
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
