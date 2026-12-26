//! Shared, process-local identity for pane reads and effects.
use reverie_core::{
    session_terminal::input::InputObject,
    terminal_registry::{MuxPaneObservation, MuxRegistration, MuxRegistry, PaneMutation},
};
use reverie_host::tmux_observation::RegisteredPane;
use reverie_store::mux_metadata::SavedPaneBinding;

#[derive(Clone, PartialEq)]
pub(super) struct LiveRegistration {
    pub(super) binding: SavedPaneBinding,
    pub(super) pane: RegisteredPane,
    pub(super) identity: MuxRegistration,
}

impl LiveRegistration {
    pub(super) fn receipt_subject(&self) -> [u8; 32] {
        self.pane.receipt_subject()
    }
}

pub(super) struct Probe {
    id: Vec<u16>,
    previous: Option<MuxRegistration>,
}

struct Entry {
    pane: Option<(SavedPaneBinding, RegisteredPane)>,
    predecessor: Option<MuxRegistration>,
    input: InputObject,
}

#[derive(Default)]
pub(super) struct LivePanes {
    rows: MuxRegistry<Entry>,
}

impl LivePanes {
    pub(super) fn probe(&self, id: &str) -> Probe {
        let id: Vec<_> = id.encode_utf16().collect();
        let previous = self.identity(&id);
        Probe { id, previous }
    }

    /// Join a completed OS observation to the registration seen when the
    /// probe began. A late completion cannot overwrite a newer observation.
    /// Concurrent probes that agree may share the same newly installed row.
    pub(super) fn finish(
        &mut self,
        probe: Probe,
        observed: Option<(SavedPaneBinding, RegisteredPane)>,
    ) -> Option<Option<LiveRegistration>> {
        if self.rows.mutating(&probe.id) {
            return None;
        }
        let current = self.identity(&probe.id);
        let same = self
            .rows
            .get(&probe.id)
            .and_then(|entry| entry.pane.as_ref())
            == observed.as_ref();
        if current != probe.previous {
            let coalesces = self
                .rows
                .get(&probe.id)
                .is_some_and(|entry| entry.predecessor == probe.previous);
            if !same || !coalesces {
                return None;
            }
        } else if !same || current.is_none() {
            self.rows.insert(
                probe.id.clone(),
                Entry {
                    pane: observed,
                    predecessor: probe.previous,
                    input: InputObject::default(),
                },
            );
        }
        Some(self.registration(&probe.id))
    }

    pub(super) fn input(&self, id: &str, proof: &LiveRegistration) -> Option<&InputObject> {
        let id: Vec<_> = id.encode_utf16().collect();
        if self.rows.mutating(&id) || self.identity(&id).as_ref() != Some(&proof.identity) {
            return None;
        }
        self.rows.get(&id).map(|entry| &entry.input)
    }

    pub(super) fn for_binding(
        &self,
        id: &str,
        binding: &SavedPaneBinding,
    ) -> Option<LiveRegistration> {
        let id: Vec<_> = id.encode_utf16().collect();
        self.registration(&id)
            .filter(|pane| &pane.binding == binding)
    }

    pub(super) fn retire(&mut self, id: &str, pane: &LiveRegistration) {
        if self.input(id, pane).is_some() {
            let _ = self.finish(self.probe(id), None);
        }
    }

    pub(super) fn revoke(&mut self, probe: Probe, binding: &SavedPaneBinding) {
        if self
            .rows
            .get(&probe.id)
            .and_then(|entry| entry.pane.as_ref())
            .is_some_and(|(current, _)| current == binding)
        {
            let _ = self.finish(probe, None);
        }
    }

    pub(super) fn missing(&mut self, probe: Probe) {
        if probe.previous.is_some() {
            let _ = self.finish(probe, None);
        }
    }

    pub(super) fn begin_launch(&mut self, id: &str) -> Option<PaneMutation> {
        self.rows.begin_mutation(id.encode_utf16().collect())
    }

    pub(super) fn owns_launch(&self, claim: &PaneMutation) -> bool {
        self.rows.owns_mutation(claim)
    }

    pub(super) fn publish_launch(
        &mut self,
        claim: &PaneMutation,
        binding: SavedPaneBinding,
        pane: RegisteredPane,
    ) -> bool {
        self.rows
            .publish_created(
                claim,
                Entry {
                    pane: Some((binding, pane)),
                    predecessor: None,
                    input: InputObject::default(),
                },
            )
            .is_ok()
    }

    pub(super) fn release_launch(&mut self, claim: &PaneMutation) {
        self.rows.release_mutation(claim);
    }

    fn identity(&self, id: &[u16]) -> Option<MuxRegistration> {
        let entry = self.rows.get(id)?;
        let pane = entry.pane.as_ref().map_or(
            MuxPaneObservation {
                name: None,
                pid: None,
            },
            |(binding, _)| observation(binding),
        );
        self.rows.observe(id, pane)
    }

    fn registration(&self, id: &[u16]) -> Option<LiveRegistration> {
        let (binding, pane) = self.rows.get(id)?.pane.as_ref()?;
        Some(LiveRegistration {
            binding: binding.clone(),
            pane: pane.clone(),
            identity: self.identity(id)?,
        })
    }
}

fn observation(binding: &SavedPaneBinding) -> MuxPaneObservation {
    MuxPaneObservation {
        name: Some(binding.mux_name.encode_utf16().collect()),
        pid: Some(f64::from(binding.pid)),
    }
}
