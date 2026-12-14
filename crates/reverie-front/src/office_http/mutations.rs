//! Asynchronous account commands from the paired HTTP child on its inherited socket.
use super::{
    Accounts, Problem,
    account::{
        factors::Changed,
        login::{Login, Password, SecondFactor},
        roster::{EditCommand, InviteCommand, Invited, Reset},
    },
    people::{self, Rooms, Roster},
    rooms::{self, Attendance, Detail, Presence, RoomId},
    run_account,
    setup::Gate,
    valid_device_id,
};
use crate::{
    owner_identity::{self, CurrentStatus, Reader, browser_token, now_ms},
    owner_sessions::SessionRegistry,
    owner_streams::OwnerStreams,
};
use reverie_store::chat_database::office_rooms::Member;
use reverie_store::owner_account::{
    credential_changes,
    manage_factor::browser::{Change, Input as FactorInput},
    office_identity::roster::Cursor,
    setup,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::{io, net::IpAddr, path::PathBuf, sync::Arc, time::Duration};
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
    FirstSetup,
    SignIn,
    CompleteSignIn,
    ChangePassword,
    LogoutEverywhere,
    ChangeAuthenticator,
    RevokeDevice,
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
    Setup(setup::Input),
    SignIn(Password, Option<String>),
    CompleteSignIn(SecondFactor),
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
    Password {
        input: credential_changes::Input,
        device_cookie: Option<String>,
    },
    LogoutEverywhere,
    Factor(FactorCommand),
    RevokeDevice(String),
    InvitePerson(InviteCommand),
    EditPerson(EditCommand),
    ResetPerson(String),
    AdvanceRosterCursor(Cursor),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FactorCommand {
    change: Change,
    input: FactorInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    version: u8,
    operation: Operation,
    token: Option<Box<RawValue>>,
    device_cookie: Option<String>,
    input: Option<Box<RawValue>>,
    blocked_scopes: Vec<String>,
    mixed_identity: bool,
    same_origin: bool,
    #[serde(default)]
    cross_site: bool,
    source: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Receipt {
    Session {
        session: String,
    },
    Login(Login),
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
    SignedOut {
        #[serde(rename = "signedOut")]
        signed_out: bool,
    },
    Factor(Changed),
    Revoked {
        revoked: bool,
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
                Self::SignIn
                | Self::CompleteSignIn
                | Self::ListOfficeRoster
                | Self::ListOfficeRooms
                | Self::ReadOfficeRoom
                | Self::ReadOfficeAttendance,
                false,
            ) => Ok(()),
            (Self::FirstSetup, false) => Err(Problem::new(
                403,
                "Setup must come from this console in your browser",
            )),
            _ => Err(Problem::ORIGIN),
        }
    }

    fn command(
        self,
        input: Option<&RawValue>,
        device_cookie: Option<String>,
    ) -> Result<Command, Problem> {
        match (self, input, device_cookie) {
            (Self::FirstSetup, Some(input), None) => decode(input).map(Command::Setup),
            (Self::SignIn, Some(input), cookie) => Ok(Command::SignIn(decode(input)?, cookie)),
            (Self::CompleteSignIn, Some(input), None) => decode(input).map(Command::CompleteSignIn),
            (Self::ListOfficeRoster, None, None) => Ok(Command::Observe(Observation::Roster)),
            (Self::ListOfficeRooms, None, None) => Ok(Command::Observe(Observation::Rooms)),
            (Self::ReadOfficeRoom, Some(input), None) => {
                Ok(Command::Observe(Observation::Detail(decode_room(input))))
            }
            (Self::ReadOfficeAttendance, input, None) => Ok(Command::Observe(
                Observation::Attendance(input.and_then(decode_room)),
            )),
            (Self::OfficeHeartbeat, None, None) => Ok(Command::Observe(Observation::Heartbeat)),
            (Self::InvitePerson, Some(input), None) => Ok(Command::Browser(
                BrowserCommand::InvitePerson(decode(input)?),
            )),
            (Self::EditPerson, Some(input), None) => {
                Ok(Command::Browser(BrowserCommand::EditPerson(decode(input)?)))
            }
            (Self::ResetPerson, Some(input), None) => Ok(Command::Browser(
                BrowserCommand::ResetPerson(decode(input)?),
            )),
            (Self::AdvanceRosterCursor, Some(input), None) => Ok(Command::Browser(
                BrowserCommand::AdvanceRosterCursor(decode(input)?),
            )),
            (Self::ChangePassword, Some(input), device_cookie) => {
                Ok(Command::Browser(BrowserCommand::Password {
                    input: decode(input)?,
                    device_cookie,
                }))
            }
            (Self::LogoutEverywhere, None, None) => {
                Ok(Command::Browser(BrowserCommand::LogoutEverywhere))
            }
            (Self::ChangeAuthenticator, Some(input), None) => {
                Ok(Command::Browser(BrowserCommand::Factor(decode(input)?)))
            }
            (Self::RevokeDevice, Some(input), None) => {
                let id: String = decode(input)?;
                if !valid_device_id(&id) {
                    return Err(Problem::new(404, "No such device"));
                }
                Ok(Command::Browser(BrowserCommand::RevokeDevice(id)))
            }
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
        let command = request
            .operation
            .command(request.input.as_deref(), request.device_cookie)?;
        let source = request
            .source
            .as_deref()
            .and_then(|value| value.parse().ok());
        match command {
            Command::Setup(input) => {
                let session =
                    run_account(&self.accounts, move |auth| auth.setup(input, source)).await?;
                Ok(Receipt::Session { session })
            }
            Command::SignIn(input, cookie) => run_account(&self.accounts, move |auth| {
                auth.password(input, cookie, source)
            })
            .await
            .map(Receipt::Login),
            Command::CompleteSignIn(input) => run_account(&self.accounts, move |auth| {
                auth.second_factor(input, source)
            })
            .await
            .map(Receipt::Login),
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
                self.dispatch_browser(browser, command, source).await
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
        source: Option<IpAddr>,
    ) -> Result<Receipt, Problem> {
        if browser.restricted && !matches!(&command, BrowserCommand::Password { .. }) {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        let sessions = self.sessions.clone();
        let streams = self.streams.clone();
        run_account(&self.accounts, move |auth| {
            let previous = sessions.blocking_lock().revocations();
            let result = apply(auth, browser, command, source);
            let sessions = sessions.blocking_lock();
            if sessions.revocations() != previous {
                let now = now_ms();
                streams.request_close(|ticket| !sessions.browser_is_live(ticket, now));
            }
            result
        })
        .await
    }
}

fn apply(
    auth: &mut Accounts,
    browser: owner_identity::CurrentStatus,
    command: BrowserCommand,
    source: Option<IpAddr>,
) -> Result<Receipt, Problem> {
    match command {
        BrowserCommand::Password {
            input,
            device_cookie,
        } => {
            let session = auth.change_password(browser, input, device_cookie, source)?;
            Ok(Receipt::Session { session })
        }
        BrowserCommand::LogoutEverywhere => {
            auth.sign_out_everywhere(browser, source)?;
            Ok(Receipt::SignedOut { signed_out: true })
        }
        BrowserCommand::Factor(factor) => auth
            .change_factor(browser, factor.change, factor.input, source)
            .map(Receipt::Factor),
        BrowserCommand::RevokeDevice(id) => {
            auth.revoke_device(browser, id, source)?;
            Ok(Receipt::Revoked { revoked: true })
        }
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
            "version":1,"operation":"changePassword","mixedIdentity":false,"sameOrigin":false,
            "blockedScopes":[],"input":{"current":"synthetic","next":"fixture"},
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
