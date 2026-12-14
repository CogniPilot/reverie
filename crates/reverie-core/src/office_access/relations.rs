//! Session and Board grants over the current Office observations.
const PARENT_HOPS: usize = 32;
const PREDECESSOR_HOPS: usize = 8;

fn ancestor<E>(
    ancestor: &str,
    session: &str,
    mut parent_of: impl FnMut(&str) -> Result<Option<String>, E>,
) -> Result<bool, E> {
    let mut current = session.to_owned();
    for _ in 0..PARENT_HOPS {
        let Some(parent) = parent_of(&current)?.filter(|parent| !parent.is_empty()) else {
            return Ok(false);
        };
        if parent == ancestor {
            return Ok(true);
        }
        current = parent;
    }
    Ok(false)
}

pub fn related<E>(
    caller: &str,
    target: &str,
    recorded_parent: impl FnMut(&str) -> Result<Option<String>, E>,
) -> Result<bool, E> {
    if caller == target {
        return Ok(true);
    }
    ancestor(caller, target, recorded_parent)
}

fn inherited_parent<E>(
    session: &str,
    recorded_parent: &mut impl FnMut(&str) -> Result<Option<String>, E>,
    predecessor: &mut impl FnMut(&str) -> Result<Option<String>, E>,
) -> Result<Option<String>, E> {
    let mut current = session.to_owned();
    for _ in 0..PREDECESSOR_HOPS {
        if current.is_empty() {
            return Ok(None);
        }
        if let Some(parent) = recorded_parent(&current)?.filter(|parent| !parent.is_empty()) {
            return Ok(Some(parent));
        }
        let Some(prior) = predecessor(&current)? else {
            return Ok(None);
        };
        current = prior;
    }
    Ok(None)
}

/// Watcher lineage may restore upward input but cannot grant descendant control.
pub fn upward<E>(
    caller: &str,
    target: &str,
    mut recorded_parent: impl FnMut(&str) -> Result<Option<String>, E>,
    mut predecessor: impl FnMut(&str) -> Result<Option<String>, E>,
    target_coordinates: impl FnOnce() -> Result<bool, E>,
) -> Result<bool, E> {
    if ancestor(target, caller, |session| {
        inherited_parent(session, &mut recorded_parent, &mut predecessor)
    })? {
        return Ok(true);
    }
    target_coordinates()
}

#[derive(Clone, Copy)]
pub struct Seat<'a> {
    pub session_id: &'a str,
    pub role: &'a str,
    pub agent_added: bool,
}

impl Seat<'_> {
    fn owner_made(self) -> bool {
        !self.agent_added
    }

    fn coordinates(self) -> bool {
        self.role == "coordinator"
    }
}

pub fn coordinated_room<'a>(
    caller: &str,
    target: &str,
    mut members: impl Iterator<Item = Seat<'a>> + Clone,
) -> bool {
    members
        .clone()
        .find(|seat| seat.session_id == caller)
        .is_some_and(|seat| seat.owner_made() && seat.coordinates())
        && members
            .find(|seat| seat.session_id == target)
            .is_some_and(Seat::owner_made)
}

pub fn upward_room<'a>(
    caller: &str,
    target: &str,
    mut members: impl Iterator<Item = Seat<'a>> + Clone,
) -> bool {
    members.clone().any(|seat| seat.session_id == caller)
        && members.any(|seat| seat.session_id == target && seat.coordinates())
}

pub fn board_coordinator<'a>(
    session: &str,
    archived: bool,
    mut members: impl Iterator<Item = Seat<'a>>,
) -> bool {
    !archived
        && members.any(|seat| seat.session_id == session && seat.coordinates() && seat.owner_made())
}

pub fn employee_listed(
    employee: Option<&str>,
    mut eligible: impl Iterator<Item = impl AsRef<str>>,
) -> bool {
    employee
        .filter(|id| !id.is_empty())
        .is_some_and(|id| eligible.any(|entry| entry.as_ref() == id))
}

#[derive(Clone, Copy)]
pub enum SessionObservation {
    Known,
    Related,
    Coordinated,
    Keeper,
    Upward,
}

impl SessionObservation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Related => "related",
            Self::Coordinated => "coordinated",
            Self::Keeper => "keeper",
            Self::Upward => "upward",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SessionAccess {
    Unscoped,
    Related,
    Coordinated,
    Keeper,
    Upward,
    Denied,
}

impl SessionAccess {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unscoped => "unscoped",
            Self::Related => "related",
            Self::Coordinated => "coordinated",
            Self::Keeper => "keeper",
            Self::Upward => "upward",
            Self::Denied => "denied",
        }
    }
}

pub fn session_access<E>(
    caller: &str,
    target: Option<&str>,
    input: bool,
    mut observe: impl FnMut(SessionObservation, &str) -> Result<bool, E>,
) -> Result<SessionAccess, E> {
    let Some(target) = target.filter(|id| !id.is_empty() && *id != caller) else {
        return Ok(SessionAccess::Unscoped);
    };
    if !observe(SessionObservation::Known, target)? {
        return Ok(SessionAccess::Unscoped);
    }
    if observe(SessionObservation::Related, target)? {
        return Ok(SessionAccess::Related);
    }
    if input {
        for (observation, grant) in [
            (SessionObservation::Coordinated, SessionAccess::Coordinated),
            (SessionObservation::Keeper, SessionAccess::Keeper),
            (SessionObservation::Upward, SessionAccess::Upward),
        ] {
            if observe(observation, target)? {
                return Ok(grant);
            }
        }
    }
    Ok(SessionAccess::Denied)
}

#[derive(Default)]
pub struct BoardFlags {
    pub edit_issues: Option<bool>,
    pub manage_board: Option<bool>,
    pub manage_decisions: Option<bool>,
}

#[derive(Default)]
pub struct BoardPermissions {
    pub edit_issues: bool,
    pub manage_board: bool,
    pub manage_decisions: bool,
}

pub fn board_permissions(employee: Option<BoardFlags>, coordinator: bool) -> BoardPermissions {
    let Some(flags) = employee else {
        return BoardPermissions::default();
    };
    let manage_board = flags.manage_board.unwrap_or(coordinator);
    BoardPermissions {
        edit_issues: manage_board || flags.edit_issues.unwrap_or(true),
        manage_board,
        manage_decisions: flags.manage_decisions.unwrap_or(coordinator),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    #[test]
    fn only_recorded_ancestors_authorize_terminal_control() {
        let parent = |id: &str| Ok::<_, Infallible>((id == "former").then(|| "root".to_owned()));
        let predecessor =
            |id: &str| Ok::<_, Infallible>((id == "restart").then(|| "former".to_owned()));
        assert!(!related("root", "restart", parent).unwrap());
        assert!(related("root", "former", parent).unwrap());
        assert!(
            upward("restart", "root", parent, predecessor, || panic!(
                "direct proof must not read rooms"
            ))
            .unwrap()
        );
    }

    #[test]
    fn only_the_first_coordinator_seat_can_grant_outbound_input() {
        let seats = [
            Seat {
                session_id: "leader",
                role: "coordinator",
                agent_added: true,
            },
            Seat {
                session_id: "leader",
                role: "coordinator",
                agent_added: false,
            },
            Seat {
                session_id: "member",
                role: "agent",
                agent_added: false,
            },
        ];
        assert!(!coordinated_room("leader", "member", seats.iter().copied()));
        assert!(upward_room("member", "leader", seats.iter().copied()));
        assert!(board_coordinator("leader", false, seats.iter().copied()));
        assert!(!board_coordinator("leader", true, seats.iter().copied()));
    }

    #[test]
    fn non_input_scope_never_consults_coordination_or_keeper_grants() {
        let observe = |fact, _: &str| match fact {
            SessionObservation::Known => Ok::<_, Infallible>(true),
            SessionObservation::Related => Ok(false),
            _ => panic!("input-only grant was consulted"),
        };
        assert!(
            session_access("caller", Some("target"), false, observe).unwrap()
                == SessionAccess::Denied
        );
    }

    #[test]
    fn input_precedence_stops_after_the_first_grant() {
        let observe = |fact, _: &str| {
            Ok::<_, Infallible>(match fact {
                SessionObservation::Known | SessionObservation::Coordinated => true,
                SessionObservation::Related => false,
                _ => panic!("lower-priority grant was consulted"),
            })
        };
        assert!(
            session_access("caller", Some("target"), true, observe).unwrap()
                == SessionAccess::Coordinated
        );
    }
}
