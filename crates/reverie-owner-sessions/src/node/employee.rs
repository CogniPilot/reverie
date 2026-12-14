//! Adapt current employee session and company observations from the installed Office.
use napi_derive::napi;
use reverie_core::office_access::employee::{self, Employee, Request, Session, Workspace};

#[napi(object)]
pub struct OfficeEmployeeRequest {
    pub session: Option<String>,
    pub parent: Option<String>,
    pub service_present: bool,
    pub owner: Option<String>,
    pub separate_workspace: bool,
    pub username: String,
    pub admin: bool,
}

#[napi(object)]
pub struct OfficeEmployeeTerminal {
    pub id: String,
    pub owner: Option<String>,
    pub pid: Option<f64>,
    pub exited: bool,
}

#[napi(object)]
pub struct OfficeEmployeeRow {
    pub id: String,
    pub session: String,
    pub owner: Option<String>,
    pub stopped: bool,
    pub vacation: bool,
    pub migrating: bool,
}

#[napi]
pub struct OfficeEmployeeCaller {
    pub(super) selected: employee::Caller,
    index: u32,
}

#[napi]
impl OfficeEmployeeCaller {
    #[napi(getter)]
    pub fn index(&self) -> u32 {
        self.index
    }
}

#[napi]
pub fn office_admit_employee(
    request: OfficeEmployeeRequest,
    terminal: OfficeEmployeeTerminal,
    company: Vec<OfficeEmployeeRow>,
) -> Option<OfficeEmployeeCaller> {
    let workspace = if request.separate_workspace {
        Workspace::Separate {
            username: &request.username,
            admin: request.admin,
        }
    } else {
        Workspace::Shared
    };
    let request = Request {
        session: request.session.as_deref(),
        parent: request.parent.as_deref(),
        service_present: request.service_present,
        owner: request.owner.as_deref(),
        workspace,
    };
    let terminal = Session {
        id: &terminal.id,
        owner: terminal.owner.as_deref(),
        pid: terminal.pid,
        exited: terminal.exited,
    };
    let candidates = company.iter().map(|row| Employee {
        id: &row.id,
        session: &row.session,
        owner: row.owner.as_deref(),
        stopped: row.stopped,
        vacation: row.vacation,
        migrating: row.migrating,
    });
    let (index, selected) = request.admit(terminal, candidates)?;
    Some(OfficeEmployeeCaller {
        selected,
        index: u32::try_from(index).ok()?,
    })
}
