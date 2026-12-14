//! Synchronous observation callbacks for the Office's current domain stores.
use napi::bindgen_prelude::{FnArgs, Function};
use napi_derive::napi;
use reverie_core::office_access::relations::{
    Seat, board_coordinator, board_permissions, coordinated_room, employee_listed, related,
    session_access, upward, upward_room,
};

type ReadId<'scope> = Function<'scope, String, Option<String>>;
type ReadRooms<'scope> = Function<'scope, (), Vec<OfficeRoom>>;
type ObserveSession<'scope> = Function<'scope, FnArgs<(String, String)>, bool>;

#[napi(object)]
pub struct OfficeSeat {
    pub session_id: String,
    pub role: String,
    pub agent_added: bool,
}

impl OfficeSeat {
    fn seat(&self) -> Seat<'_> {
        Seat {
            session_id: &self.session_id,
            role: &self.role,
            agent_added: self.agent_added,
        }
    }
}

#[napi(object)]
pub struct OfficeRoom {
    pub members: Vec<OfficeSeat>,
    pub archived: bool,
}

impl OfficeRoom {
    fn seats(&self) -> impl Iterator<Item = Seat<'_>> + Clone {
        self.members.iter().map(OfficeSeat::seat)
    }
}

#[napi]
pub fn office_related(caller: String, target: String, recorded: ReadId<'_>) -> napi::Result<bool> {
    related(&caller, &target, |id| recorded.call(id.to_owned()))
}

#[napi]
pub fn office_coordinated(caller: String, target: String, rooms: Vec<OfficeRoom>) -> bool {
    rooms
        .iter()
        .any(|room| coordinated_room(&caller, &target, room.seats()))
}

#[napi]
pub fn office_upward(
    caller: String,
    target: String,
    recorded: ReadId<'_>,
    predecessor: ReadId<'_>,
    rooms: ReadRooms<'_>,
) -> napi::Result<bool> {
    upward(
        &caller,
        &target,
        |id| recorded.call(id.to_owned()),
        |id| predecessor.call(id.to_owned()),
        || {
            Ok(rooms
                .call(())?
                .iter()
                .any(|room| upward_room(&caller, &target, room.seats())))
        },
    )
}

#[napi]
pub fn office_employee_listed(employee: Option<String>, eligible: Vec<String>) -> bool {
    employee_listed(employee.as_deref(), eligible.iter())
}

#[napi]
pub fn office_session_access(
    caller: String,
    target: Option<String>,
    input: bool,
    observe: ObserveSession<'_>,
) -> napi::Result<String> {
    session_access(&caller, target.as_deref(), input, |fact, target| {
        observe.call((fact.name().to_owned(), target.to_owned()).into())
    })
    .map(|access| access.name().to_owned())
}

#[napi]
pub fn office_board_coordinator(session: String, rooms: Vec<OfficeRoom>) -> bool {
    rooms
        .iter()
        .any(|room| board_coordinator(&session, room.archived, room.seats()))
}

#[napi(object)]
pub struct BoardFlags {
    pub edit_board_issues: Option<bool>,
    pub manage_board: Option<bool>,
    pub manage_decisions: Option<bool>,
}

#[napi(object)]
pub struct EffectiveBoardPermissions {
    pub edit_board_issues: bool,
    pub manage_board: bool,
    pub manage_decisions: bool,
}

#[napi]
pub fn office_board_permissions(
    flags: Option<BoardFlags>,
    coordinator: bool,
) -> EffectiveBoardPermissions {
    let permissions = board_permissions(
        flags.map(|flags| reverie_core::office_access::relations::BoardFlags {
            edit_issues: flags.edit_board_issues,
            manage_board: flags.manage_board,
            manage_decisions: flags.manage_decisions,
        }),
        coordinator,
    );
    EffectiveBoardPermissions {
        edit_board_issues: permissions.edit_issues,
        manage_board: permissions.manage_board,
        manage_decisions: permissions.manage_decisions,
    }
}
