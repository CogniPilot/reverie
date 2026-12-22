use super::*;

fn seat<'a>(id: &'a str, name: &'a [u16]) -> Seat<'a> {
    Seat {
        id,
        name,
        coordinator: false,
        mentions_only: false,
        voice: false,
        post_only: false,
        running: true,
        pane_accepts_chat: true,
        polls_chat: false,
    }
}

fn message<'a>(text: &'a str, sender: Sender<'a>) -> Message<'a> {
    Message {
        sender,
        to: None,
        text: MessageText::Utf8(text),
        reply_author: None,
        deleted: false,
        poll: false,
    }
}

#[test]
fn owner_falls_back_to_live_seats_and_post_only_seats_poll_without_pane_input() {
    let mut burt = seat("burt", &[]);
    burt.coordinator = true;
    burt.running = false;
    let mut rex = seat("rex", &[]);
    rex.post_only = true;
    rex.pane_accepts_chat = false;
    rex.polls_chat = true;
    let seats = [burt, seat("ada", &[]), rex];
    let request = message(
        "Can you review?",
        Sender::User {
            verified_owner: true,
        },
    );

    let panes = select(&seats, &request, false, true, false);
    assert_eq!(panes.recipients, ["burt", "ada"]);
    assert_eq!(panes.awake, ["ada"]);
    let phones = select(&seats, &request, false, true, true);
    assert_eq!(phones.recipients, ["burt", "ada", "rex"]);
    assert_eq!(phones.awake, ["ada", "rex"]);
}

#[test]
fn broadcast_respects_personal_quiet_mode_while_a_direct_reply_wakes_it() {
    let name = "Ada".encode_utf16().collect::<Vec<_>>();
    let mut ada = seat("ada", &name);
    ada.mentions_only = true;
    let seats = [ada, seat("rex", &[]), seat("burt", &[])];
    let mut request = message("@everyone", Sender::Agent("rex"));
    let broadcast = select(&seats, &request, false, true, false);
    assert_eq!(broadcast.recipients, ["ada", "burt"]);
    assert_eq!(broadcast.awake, ["burt"]);
    request.reply_author = Some("ada");
    assert_eq!(
        select(&seats, &request, false, true, false).awake,
        ["ada", "burt"]
    );
}

#[test]
fn ambiguous_voice_names_require_an_explicit_target() {
    let first = "Ada".encode_utf16().collect::<Vec<_>>();
    let second = "aDA".encode_utf16().collect::<Vec<_>>();
    let mut voice = seat("voice", &first);
    voice.voice = true;
    let seats = [voice, seat("other", &second)];
    let mut request = message("@Ada", Sender::Other);
    assert!(!voice_turn(&request, &seats, "voice"));
    request.reply_author = Some("voice");
    assert!(voice_turn(&request, &seats, "voice"));
    request.deleted = true;
    assert!(!voice_turn(&request, &seats, "voice"));
}

#[test]
fn silent_phone_requires_a_verified_owner_and_vibrate_takes_a_direct_bot_call() {
    let name = "Ada".encode_utf16().collect::<Vec<_>>();
    let mut request = message(
        "@Ada",
        Sender::User {
            verified_owner: false,
        },
    );
    assert!(!phone_decision(AlertMode::Silent, Some(&request), "ada", &name, true).allows);
    request.sender = Sender::User {
        verified_owner: true,
    };
    assert!(phone_decision(AlertMode::Silent, Some(&request), "ada", &name, true).forces_wake);
    let to = ["ada".to_owned()];
    let mut call = message("Assignment status?", Sender::Bot);
    call.to = Some(&to);
    assert!(phone_decision(AlertMode::Vibrate, Some(&call), "ada", &name, true).forces_wake);
    call.sender = Sender::Agent("burt");
    assert!(!phone_decision(AlertMode::Vibrate, Some(&call), "ada", &name, true).allows);
}
