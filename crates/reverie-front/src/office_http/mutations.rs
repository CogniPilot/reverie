//! Asynchronous roster and room commands from the paired HTTP child on its inherited socket.
//!
//! Sign-in, password, second-factor and remembered-device requests do not come this way: the
//! paired Office answers their routes itself.
use super::{
    Accounts, Problem,
    account::roster::{EditCommand, InviteCommand, Invited, Reset},
    people::{self, Rooms, Roster},
    rooms::{self, Attendance, Detail, Presence, RoomId},
    run_account,
    setup::Gate,
};
use crate::{
    owner_identity::{self, CurrentStatus, Reader, browser_token},
    owner_sessions::SessionRegistry,
    owner_streams::OwnerStreams,
};
use reverie_store::chat_database::office_rooms::Member;
use reverie_store::owner_account::office_identity::roster::Cursor;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::{io, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Mutex,
    task::JoinHandle,
    time::timeout,
};

const MAX_REQUEST: usize = 24 * 1024;
const MAX_REPLY: usize = 64 * 1024;
const MAX_CATALOG_REPLY: usize = 2 * 1024 * 1024;
const MAX_ROOM_REPLY: usize = 16 * 1024 * 1024;
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct MutationLane(JoinHandle<()>);

struct Service {
    reader: Reader,
    accounts: Arc<Mutex<Accounts>>,
    sessions: SessionRegistry,
    streams: OwnerStreams,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Operation {
    ListOfficeRoster,
    ListOfficeRooms,
    ReadOfficeRoom,
    ReadOfficeAttendance,
    OfficeHeartbeat,
    InvitePerson,
    EditPerson,
    ResetPerson,
    AdvanceRosterCursor,
}

enum Command {
    Observe(Observation),
    Browser(BrowserCommand),
}

enum Observation {
    Roster,
    Rooms,
    Detail(Option<RoomId>),
    Attendance(Option<RoomId>),
    Heartbeat,
}

enum BrowserCommand {
    InvitePerson(InviteCommand),
    EditPerson(EditCommand),
    ResetPerson(String),
    AdvanceRosterCursor(Cursor),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    version: u8,
    operation: Operation,
    token: Option<Box<RawValue>>,
    input: Option<Box<RawValue>>,
    blocked_scopes: Vec<String>,
    mixed_identity: bool,
    same_origin: bool,
    #[serde(default)]
    cross_site: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Receipt {
    Roster(Roster),
    Rooms(Rooms),
    Detail(Detail<Member>),
    Attendance(Attendance),
    Presence(Presence),
    Invited(Invited),
    Reset(Reset),
    RosterSaved {
        saved: bool,
    },
    RosterCursor {
        at: f64,
    },
    Refused {
        status: u16,
        error: &'static str,
        #[serde(rename = "retryAfter", skip_serializing_if = "Option::is_none")]
        retry_after: Option<u64>,
    },
}

impl Operation {
    fn admit_origin(&self, same_origin: bool, cross_site: bool) -> Result<(), Problem> {
        if cross_site {
            return Err(Problem::ORIGIN);
        }
        match (self, same_origin) {
            (_, true)
            | (
                Self::ListOfficeRoster
                | Self::ListOfficeRooms
                | Self::ReadOfficeRoom
                | Self::ReadOfficeAttendance,
                false,
            ) => Ok(()),
            _ => Err(Problem::ORIGIN),
        }
    }

    fn command(self, input: Option<&RawValue>) -> Result<Command, Problem> {
        match (self, input) {
            (Self::ListOfficeRoster, None) => Ok(Command::Observe(Observation::Roster)),
            (Self::ListOfficeRooms, None) => Ok(Command::Observe(Observation::Rooms)),
            (Self::ReadOfficeRoom, Some(input)) => {
                Ok(Command::Observe(Observation::Detail(decode_room(input))))
            }
            (Self::ReadOfficeAttendance, input) => Ok(Command::Observe(Observation::Attendance(
                input.and_then(decode_room),
            ))),
            (Self::OfficeHeartbeat, None) => Ok(Command::Observe(Observation::Heartbeat)),
            (Self::InvitePerson, Some(input)) => Ok(Command::Browser(
                BrowserCommand::InvitePerson(decode(input)?),
            )),
            (Self::EditPerson, Some(input)) => {
                Ok(Command::Browser(BrowserCommand::EditPerson(decode(input)?)))
            }
            (Self::ResetPerson, Some(input)) => Ok(Command::Browser(BrowserCommand::ResetPerson(
                decode(input)?,
            ))),
            (Self::AdvanceRosterCursor, Some(input)) => Ok(Command::Browser(
                BrowserCommand::AdvanceRosterCursor(decode(input)?),
            )),
            _ => Err(Problem::new(400, "Invalid Office account request")),
        }
    }
}

fn decode<T: DeserializeOwned>(input: &RawValue) -> Result<T, Problem> {
    serde_json::from_str(input.get())
        .map_err(|_| Problem::new(400, "Invalid Office account request"))
}

fn decode_room(input: &RawValue) -> Option<RoomId> {
    serde_json::from_str(input.get()).ok()
}

impl From<Problem> for Receipt {
    fn from(problem: Problem) -> Self {
        Self::Refused {
            status: problem.status,
            error: problem.error,
            retry_after: problem.retry_after,
        }
    }
}

impl Service {
    async fn dispatch(&self, request: Request) -> Result<Receipt, Problem> {
        if request.version != 1 || request.blocked_scopes.len() > 24 {
            return Err(Problem::new(400, "Invalid Office account request"));
        }
        if request.mixed_identity {
            return Err(Problem::new(403, "Use your human login"));
        }
        request
            .operation
            .admit_origin(request.same_origin, request.cross_site)?;
        match request.operation.command(request.input.as_deref())? {
            Command::Observe(observation) => {
                let browser = self
                    .browser(request.token.as_deref(), &request.blocked_scopes)
                    .await?;
                self.observe(browser, observation).await
            }
            Command::Browser(command) => {
                let browser = self
                    .browser(request.token.as_deref(), &request.blocked_scopes)
                    .await?;
                self.dispatch_browser(browser, command).await
            }
        }
    }

    async fn browser(
        &self,
        token: Option<&RawValue>,
        blocked_scopes: &[String],
    ) -> Result<CurrentStatus, Problem> {
        let token = token.and_then(browser_token);
        Ok(owner_identity::mutation_status(
            &self.reader,
            &self.sessions,
            token.as_deref(),
            blocked_scopes,
        )
        .await?)
    }

    async fn observe(
        &self,
        browser: CurrentStatus,
        observation: Observation,
    ) -> Result<Receipt, Problem> {
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        match observation {
            Observation::Roster => people::roster_view(&self.reader, &self.sessions, browser)
                .await
                .map(Receipt::Roster),
            Observation::Rooms => people::room_view(&self.reader, &self.sessions, browser)
                .await
                .map(Receipt::Rooms),
            Observation::Detail(id) => rooms::detail(&self.reader, &self.sessions, browser, id)
                .await
                .map(Receipt::Detail),
            Observation::Attendance(id) => {
                rooms::attendance(&self.reader, &self.sessions, browser, id)
                    .await
                    .map(Receipt::Attendance)
            }
            Observation::Heartbeat => rooms::heartbeat(&self.sessions, browser)
                .await
                .map(Receipt::Presence),
        }
    }

    async fn dispatch_browser(
        &self,
        browser: CurrentStatus,
        command: BrowserCommand,
    ) -> Result<Receipt, Problem> {
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        let sessions = self.sessions.clone();
        let streams = self.streams.clone();
        run_account(&self.accounts, move |auth| {
            let previous = sessions.blocking_lock().revocations();
            let result = apply(auth, browser, command);
            streams.close_revoked(&sessions.blocking_lock(), previous);
            result
        })
        .await
    }
}

fn apply(
    auth: &mut Accounts,
    browser: owner_identity::CurrentStatus,
    command: BrowserCommand,
) -> Result<Receipt, Problem> {
    match command {
        BrowserCommand::InvitePerson(input) => {
            auth.invite_person(browser, input).map(Receipt::Invited)
        }
        BrowserCommand::EditPerson(input) => {
            auth.edit_person(browser, input)?;
            Ok(Receipt::RosterSaved { saved: true })
        }
        BrowserCommand::ResetPerson(scope) => auth.reset_person(browser, scope).map(Receipt::Reset),
        BrowserCommand::AdvanceRosterCursor(cursor) => auth
            .advance_roster_cursor(browser, cursor)
            .map(|at| Receipt::RosterCursor { at }),
    }
}

impl MutationLane {
    pub(crate) fn start(
        mut socket: UnixStream,
        root: PathBuf,
        sessions: SessionRegistry,
        streams: OwnerStreams,
        setup: Gate,
    ) -> Self {
        let service = Service {
            reader: Reader::for_installation(Some(root.clone()), setup.clone()),
            accounts: Arc::new(Mutex::new(Accounts::new(root, sessions.clone(), setup))),
            sessions,
            streams,
        };
        Self(tokio::spawn(async move {
            if serve(&mut socket, &service).await.is_err() {
                let _ =
                    reverie_diagnostics::stderr(b"reverie-front: owner mutation channel failed\n");
            }
        }))
    }
}

impl Drop for MutationLane {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn serve(socket: &mut UnixStream, service: &Service) -> io::Result<()> {
    let mut prefix = [0; 4];
    while socket.read(&mut prefix[..1]).await? == 1 {
        let request = timeout(FRAME_TIMEOUT, read_request(socket, &mut prefix))
            .await
            .map_err(io::Error::other)??;
        let receipt = match request {
            Ok(request) => service
                .dispatch(request)
                .await
                .unwrap_or_else(Receipt::from),
            Err(_) => Receipt::from(Problem::new(400, "Invalid Office account request")),
        };
        let reply = serialize_reply(&receipt)?;
        timeout(FRAME_TIMEOUT, async {
            socket
                .write_u32(u32::try_from(reply.len()).map_err(io::Error::other)?)
                .await?;
            socket.write_all(&reply).await
        })
        .await
        .map_err(io::Error::other)??;
    }
    Ok(())
}

fn serialize_reply(receipt: &Receipt) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    let encoded = zeroize::Zeroizing::new(serde_json::to_vec(receipt).map_err(io::Error::other)?);
    let limit = match receipt {
        Receipt::Detail(_) => MAX_ROOM_REPLY,
        Receipt::Roster(_) | Receipt::Rooms(_) => MAX_CATALOG_REPLY,
        _ => MAX_REPLY,
    };
    if encoded.len() <= limit {
        return Ok(encoded);
    }
    serde_json::to_vec(&Receipt::from(Problem::UNAVAILABLE))
        .map(zeroize::Zeroizing::new)
        .map_err(io::Error::other)
}

async fn read_request(
    socket: &mut UnixStream,
    prefix: &mut [u8; 4],
) -> io::Result<serde_json::Result<Request>> {
    socket.read_exact(&mut prefix[1..]).await?;
    let len = u32::from_be_bytes(*prefix) as usize;
    if !(1..=MAX_REQUEST).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Owner mutation request size",
        ));
    }
    let mut body = zeroize::Zeroizing::new(vec![0; len]);
    socket.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    async fn exchange(socket: &mut UnixStream, input: &[u8]) -> Value {
        socket
            .write_u32(u32::try_from(input.len()).unwrap())
            .await
            .unwrap();
        socket.write_all(input).await.unwrap();
        let size = socket.read_u32().await.unwrap();
        let mut reply = vec![0; size as usize];
        socket.read_exact(&mut reply).await.unwrap();
        serde_json::from_slice(&reply).unwrap()
    }

    #[tokio::test]
    async fn refuses_invalid_frames_without_retiring_the_channel() {
        let (mut peer, server) = UnixStream::pair().unwrap();
        let _lane = MutationLane::start(
            server,
            std::env::temp_dir(),
            SessionRegistry::default(),
            OwnerStreams::default(),
            Gate::from_environment(),
        );
        let invalid = exchange(&mut peer, b"{").await;
        assert_eq!(invalid["status"], 400);
        let mut request = json!({
            "version":1,"operation":"resetPerson","mixedIdentity":false,"sameOrigin":false,
            "blockedScopes":[],"input":"00000000-0000-4000-8000-000000000001",
        });
        assert_eq!(
            exchange(&mut peer, request.to_string().as_bytes()).await["status"],
            403
        );
        request["sameOrigin"] = json!(true);
        assert_eq!(
            exchange(&mut peer, request.to_string().as_bytes()).await["status"],
            401
        );
    }
}
