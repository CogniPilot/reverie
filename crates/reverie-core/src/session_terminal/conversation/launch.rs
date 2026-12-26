//! Resolve provider aliases from the actual launch or restored pane.

pub struct LaunchAliases {
    pub session_id: Vec<u16>,
    pub explicit_resume: Option<Vec<u16>>,
    pub omp_resume: Option<Vec<u16>>,
    pub codex_resume: Option<Vec<u16>>,
    pub configured_resume: Option<Vec<u16>>,
}

impl LaunchAliases {
    pub fn seed(self) -> Vec<u16> {
        [
            self.explicit_resume,
            self.omp_resume,
            self.codex_resume,
            self.configured_resume,
        ]
        .into_iter()
        .flatten()
        .find(|candidate| !candidate.is_empty())
        .unwrap_or(self.session_id)
    }
}

pub enum ResumeSource {
    Configured,
    RuntimeSelected,
    LegacyChain,
}

pub struct MuxLaunch {
    pub restored: bool,
    pub respawned: bool,
    pub actual_resume: Option<Vec<u16>>,
}

pub struct InteractiveLaunch {
    pub aliases: LaunchAliases,
    pub mux: Option<MuxLaunch>,
    pub resume_source: ResumeSource,
    pub remote: bool,
}

impl InteractiveLaunch {
    pub(super) fn alias(self, chain_tail: Option<&[u16]>, first_hand: bool) -> Option<Vec<u16>> {
        let Some(mux) = self.mux else {
            return Some(self.aliases.seed());
        };
        let provider_owns_alias = if self.remote {
            first_hand
        } else {
            mux.respawned || !mux.restored
        };
        if matches!(self.resume_source, ResumeSource::RuntimeSelected) && provider_owns_alias {
            return None;
        }
        let observed = if mux.respawned && matches!(self.resume_source, ResumeSource::LegacyChain) {
            mux.actual_resume
        } else if mux.restored {
            chain_tail.map(<[u16]>::to_vec)
        } else {
            None
        };
        Some(
            observed
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| self.aliases.seed()),
        )
    }
}

pub(super) fn candidates(
    chain_tail: Option<&[u16]>,
    session_id: Vec<u16>,
    explicit_resume: Option<Vec<u16>>,
) -> Vec<Vec<u16>> {
    let mut candidates = Vec::with_capacity(3);
    for id in [
        chain_tail.map(<[u16]>::to_vec),
        explicit_resume,
        Some(session_id),
    ]
    .into_iter()
    .flatten()
    {
        if !id.is_empty() && !candidates.contains(&id) {
            candidates.push(id);
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases() -> LaunchAliases {
        LaunchAliases {
            session_id: vec![1],
            explicit_resume: Some(Vec::new()),
            omp_resume: None,
            codex_resume: Some(vec![2]),
            configured_resume: Some(vec![3]),
        }
    }

    fn mux(restored: bool, respawned: bool, actual_resume: Option<Vec<u16>>) -> Option<MuxLaunch> {
        Some(MuxLaunch {
            restored,
            respawned,
            actual_resume,
        })
    }

    fn alias(
        mux: Option<MuxLaunch>,
        resume_source: ResumeSource,
        remote: bool,
        first_hand: bool,
    ) -> Option<Vec<u16>> {
        InteractiveLaunch {
            aliases: aliases(),
            mux,
            resume_source,
            remote,
        }
        .alias(Some(&[4]), first_hand)
    }

    #[test]
    fn direct_start_keeps_the_configured_alias_and_a_restored_pane_keeps_its_chain_tail() {
        assert_eq!(aliases().seed(), vec![2]);
        assert_eq!(
            alias(None, ResumeSource::Configured, false, false),
            Some(vec![2])
        );
        assert_eq!(
            alias(
                mux(true, false, None),
                ResumeSource::RuntimeSelected,
                false,
                false
            ),
            Some(vec![4])
        );
    }

    #[test]
    fn runtime_selected_launches_keep_the_provider_in_charge_of_their_alias() {
        assert_eq!(
            alias(
                mux(false, false, None),
                ResumeSource::RuntimeSelected,
                false,
                false
            ),
            None
        );
        assert_eq!(
            alias(
                mux(true, true, Some(vec![5])),
                ResumeSource::RuntimeSelected,
                false,
                true
            ),
            None
        );
        assert_eq!(
            alias(
                mux(true, false, None),
                ResumeSource::RuntimeSelected,
                true,
                true
            ),
            None
        );
        assert_eq!(
            alias(
                mux(true, false, None),
                ResumeSource::RuntimeSelected,
                true,
                false
            ),
            Some(vec![4])
        );
    }

    #[test]
    fn legacy_respawn_uses_the_id_actually_chosen_and_does_not_restore_a_missing_tail() {
        assert_eq!(
            alias(
                mux(true, true, Some(vec![5])),
                ResumeSource::LegacyChain,
                false,
                false
            ),
            Some(vec![5])
        );
        assert_eq!(
            alias(
                mux(true, true, None),
                ResumeSource::LegacyChain,
                false,
                false
            ),
            Some(vec![2])
        );
    }

    #[test]
    fn provider_candidates_are_nonempty_unique_and_ordered() {
        assert_eq!(
            candidates(Some(&[4]), vec![1], Some(vec![4])),
            [vec![4], vec![1]]
        );
        assert_eq!(candidates(Some(&[]), vec![2], Some(vec![2])), [vec![2]]);
        assert_eq!(
            candidates(Some(&[4]), vec![1], Some(vec![2])),
            [vec![4], vec![2], vec![1]]
        );
    }
}
