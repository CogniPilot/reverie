//! An Engine restart recreates the built-in `bridge` network under a new ID.
//!
//! Docker removes and creates its default bridge each time the daemon starts
//! (unless live restore keeps containers running), so a plan frozen before a
//! restart names a bridge ID that no longer exists. A container that was
//! created or stopped before the restart still reports the old ID; one
//! started after it reports the new one, because Docker selects the built-in
//! bridge by name. Neither is a change of grant.
//!
//! The recreated bridge is accepted only when it is the Engine's own default
//! bridge, every setting other than its ID and creation time is unchanged,
//! and the frozen bridge is the one it replaces. Every user-defined network
//! keeps its exact frozen ID and configuration. The result lives only in
//! memory: no plan is rewritten.
use super::*;

const CHANGED: &str = "DEPLOYMENT_NETWORK_CHANGED";

impl Topology {
    /// The selection with the Engine's current default bridge in place of a
    /// frozen one it recreated, or `None` while the frozen one is current.
    pub(crate) fn after_engine_restart(&self, engine: &Engine) -> Result<Option<Self>> {
        // Docker refuses user-defined networks under a built-in name, and
        // network IDs are hexadecimal, so this name selects the default bridge.
        self.with_default_bridge(engine.json("GET", "/networks/bridge", None)?)
    }

    pub(super) fn with_default_bridge(&self, current: Value) -> Result<Option<Self>> {
        self.validate()?;
        require(self.replaced_bridge.is_none(), CHANGED)?;
        let frozen = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.name == "bridge")
            .ok_or_else(|| crate::DeploymentError::new(INVALID))?;
        let id = model::cid(model::string(&current, "Id")?)?.to_owned();
        require(current["Name"] == "bridge", CHANGED)?;
        if id == frozen.network_id {
            return Ok(None);
        }
        let replacement = Endpoint {
            name: frozen.name.clone(),
            network_id: id.clone(),
            aliases: Vec::new(),
        };
        let before = configuration(self.configurations[&frozen.network_id].clone(), frozen)?;
        let after = configuration(current, &replacement)?;
        require(
            default_bridge_settings(before)? == default_bridge_settings(after.clone())?,
            CHANGED,
        )?;
        let mut next = self.clone();
        next.configurations.remove(&frozen.network_id);
        next.configurations.insert(id.clone(), after);
        for endpoint in &mut next.endpoints {
            if endpoint.name == "bridge" {
                endpoint.network_id.clone_from(&id);
            }
        }
        next.replaced_bridge = Some(frozen.network_id.clone());
        next.validate()?;
        Ok(Some(next))
    }

    /// A container created or stopped before the restart still names the
    /// frozen default bridge that `expected` replaced.
    pub(super) fn replaced(&self, expected: &Endpoint, actual: &Endpoint) -> bool {
        expected.name == "bridge"
            && self.replaced_bridge.as_deref() == Some(actual.network_id.as_str())
    }

    /// Every frozen endpoint of a running container is unchanged; returns
    /// whether the container has joined other networks since. Reads no
    /// network: the caller verifies those it joined.
    pub(crate) fn require_frozen_endpoints(&self, container: &Value) -> Result<bool> {
        self.validate()?;
        let observed = endpoints(container)?;
        for expected in &self.endpoints {
            let actual = observed
                .iter()
                .find(|endpoint| endpoint.name == expected.name)
                .ok_or_else(|| crate::DeploymentError::new(CHANGED))?;
            require(
                actual.aliases == expected.aliases
                    && (actual.network_id == expected.network_id
                        || self.replaced(expected, actual)),
                CHANGED,
            )?;
        }
        Ok(observed.len() > self.endpoints.len())
    }

    /// Whether the Engine's default bridge now has another ID than the frozen
    /// one: a sign that the Engine restarted, not a proof of equal settings.
    pub(crate) fn bridge_recreated(&self, engine: &Engine) -> bool {
        let frozen = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.name == "bridge");
        engine
            .json("GET", "/networks/bridge", None)
            .is_ok_and(|current| {
                current["Name"] == "bridge"
                    && current["Id"].as_str().is_some_and(|id| {
                        model::cid(id).is_ok()
                            && frozen.is_some_and(|frozen| frozen.network_id != id)
                    })
            })
    }
}
