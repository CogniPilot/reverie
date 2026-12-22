//! Who may change the Board, and what another writer of the same file learns.
use super::*;
use reverie_contracts::{
    board_issues::BoardError,
    board_state::{
        Author,
        cards::{Command, Kind},
    },
};
use std::cell::{Cell, RefCell};

/// A caller whose credential and authority the test moves while a change is being saved.
struct Caller<'a> {
    live: &'a dyn Fn() -> bool,
    author: &'a dyn Fn() -> Author,
}

impl Writer for Caller<'_> {
    type Credential = ();

    fn admit(&self) -> Option<()> {
        Some(())
    }

    fn live(&self, (): &()) -> bool {
        (self.live)()
    }

    fn author(&self, _: &Path) -> Result<Author> {
        Ok((self.author)())
    }

    fn lost(&self) -> BoardError {
        BoardError::new(401, "Sign in first")
    }
}

fn owner() -> Author {
    Author::owner("Pat".encode_utf16().collect())
}

fn member(id: &str, lead: bool) -> Author {
    Author {
        owner: false,
        by: id.into(),
        name: "Casey".encode_utf16().collect(),
        session: Some(format!("session-{id}")),
        member: Some(id.into()),
        current: true,
        may_edit: true,
        may_plan: lead,
        may_decide: false,
    }
}

fn card(kind: Kind, wire: &str, lead: bool) -> Command {
    Command::parse(kind, wire, lead).unwrap()
}

fn write(
    tree: &Tree,
    command: &Command,
    target: Option<&str>,
    author: &dyn Fn() -> Author,
) -> std::result::Result<String, BoardError> {
    let caller = Caller {
        live: &|| true,
        author,
    };
    write_change(&tree.0, Change::Card(command), target, 5, &caller).unwrap()
}

fn audit(tree: &Tree) -> Vec<String> {
    fs::read_to_string(tree.0.join("chatrooms.json.audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn owner_card_rechecks_revocation_after_auditing_and_fences_a_prior_paired_writer() {
    let tree = Tree::new();
    let file = tree.0.join(FILE);
    let old = Revision::load(&file).unwrap().revision;
    let create = card(Kind::Create, r#"{"ifRev":0,"title":"A \ud800 card"}"#, true);
    let checks = Cell::new(0);
    let revoked = Caller {
        live: &|| {
            checks.set(checks.get() + 1);
            checks.get() == 1
        },
        author: &owner,
    };
    let result = write_change(&tree.0, Change::Card(&create), None, 1, &revoked).unwrap();
    assert_eq!(result.unwrap_err().status, 401);
    assert_eq!(checks.get(), 2);
    assert!(!file.exists());

    let receipt = write(&tree, &create, None, &owner).unwrap();
    assert!(receipt.contains(r#"A \ud800 card"#));
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains(r#"A \ud800 card"#)
    );
    assert_eq!(
        old.publish(&draft("1")).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert_eq!(Revision::load(&file).unwrap().revision.rev(), 1);
}

#[test]
fn a_kept_revision_learns_of_every_other_writer_and_of_nothing_else() {
    let tree = Tree::new();
    let file = tree.0.join(FILE);
    let kept = Revision::load(&file).unwrap().revision;
    assert!(kept.current().unwrap());
    let create = card(Kind::Create, r#"{"title":"From the Office"}"#, true);
    // A refused change leaves the file, and so the kept revision, as it was.
    let nobody = || Author {
        current: false,
        ..member("employee-casey", false)
    };
    assert_eq!(
        write(&tree, &create, None, &nobody).unwrap_err().status,
        403
    );
    assert!(kept.current().unwrap());
    // A saved change replaces the file: the kept revision is no longer the Board.
    write(&tree, &create, None, &owner).unwrap();
    assert!(!kept.current().unwrap());
    let fresh = Revision::load(&file).unwrap().revision;
    assert_eq!(fresh.rev(), 1);
    assert!(fresh.current().unwrap());
    // The revision a writer gets back for its own change is the Board until the next one.
    let mine = fresh.publish(&draft("2")).unwrap();
    assert!(mine.current().unwrap());
    assert!(!fresh.current().unwrap());
    write(&tree, &create, None, &owner).unwrap();
    assert!(!mine.current().unwrap());
}

/// The console's store keeps one revision, publishes over exactly that file, and loads again
/// when the file was replaced. Neither writer may undo the other's change.
#[test]
fn a_console_style_writer_and_the_office_keep_each_others_changes() {
    let tree = Tree::new();
    let file = tree.0.join(FILE);
    let console = Revision::load(&file).unwrap().revision;
    let first = card(Kind::Create, r#"{"title":"Office card"}"#, true);
    let receipt = write(&tree, &first, None, &owner).unwrap();
    assert!(receipt.starts_with(r#"{"rev":1,"#));

    // The console's change was made on the Board before the Office wrote: it is not saved.
    assert!(!console.current().unwrap());
    assert_eq!(
        console.publish(&draft("1")).err().unwrap().code(),
        StoreFault::Changed.code()
    );
    assert!(fs::read_to_string(&file).unwrap().contains("Office card"));

    // It loads the Office's Board, makes its change on that, and publishes revision 2.
    let reloaded = Revision::load(&file).unwrap();
    let mut board: serde_json::Value = serde_json::from_str(&reloaded.view.unwrap()).unwrap();
    board["rev"] = 2.into();
    board["wins"] = serde_json::json!([{"id":"w-1","at":1,"who":"owner","text":"Console win"}]);
    let console = reloaded
        .revision
        .publish(&Draft::parse(board.to_string()).unwrap())
        .unwrap();
    assert!(console.current().unwrap());

    // The Office refuses a change made against the revision the console replaced.
    let stale = card(Kind::Create, r#"{"ifRev":1,"title":"Late"}"#, true);
    let refused = write(&tree, &stale, None, &owner).unwrap_err();
    assert_eq!(refused.status, 409);
    assert_eq!(
        refused.message,
        "The board changed (rev 2, you sent 1); reload and try again"
    );
    assert!(console.current().unwrap());

    // Its next change lands on the console's Board and keeps the console's win.
    let next = card(Kind::Create, r#"{"ifRev":2,"title":"Second card"}"#, true);
    assert!(write(&tree, &next, None, &owner).is_ok());
    assert!(!console.current().unwrap());
    let saved = fs::read_to_string(&file).unwrap();
    for kept in ["Office card", "Console win", "Second card", r#""rev":3"#] {
        assert!(saved.contains(kept), "{kept} is missing from {saved}");
    }
}

#[test]
fn a_member_files_and_edits_its_own_cards_and_a_lead_plans() {
    let tree = Tree::new();
    let casey = || member("employee-casey", false);
    let lead = || member("employee-lee", true);

    // A member's new card is filed for triage whatever status it asks for.
    let filed = card(Kind::Create, r#"{"title":"Look at this"}"#, false);
    let receipt = write(&tree, &filed, None, &casey).unwrap();
    assert!(receipt.contains(r#""status":"triage""#), "{receipt}");
    assert!(receipt.contains(r#""requester":"employee-casey""#));
    let planned = card(Kind::Create, r#"{"title":"Planned","status":"todo"}"#, true);
    let refused = write(&tree, &planned, None, &casey).unwrap_err();
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (403, "Board management permission required to plan an issue")
    );

    // A lead plans a card and assigns it; only then may its assignee edit it.
    let assigned = card(
        Kind::Create,
        r#"{"title":"Casey's work","status":"todo","owner":"employee-casey"}"#,
        true,
    );
    let receipt = write(&tree, &assigned, None, &lead).unwrap();
    let id = receipt
        .split(r#""id":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .to_owned();
    let start = card(Kind::Edit, r#"{"status":"doing"}"#, false);
    assert!(write(&tree, &start, Some(&id), &casey).is_ok());
    let other = || member("employee-robin", false);
    let refused = write(&tree, &start, Some(&id), &other).unwrap_err();
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (403, "A member edits only its own assigned issues")
    );
    let handed = card(Kind::Edit, r#"{"owner":"employee-robin"}"#, false);
    assert_eq!(
        write(&tree, &handed, Some(&id), &casey).unwrap_err().status,
        403
    );
    assert!(write(&tree, &handed, Some(&id), &lead).is_ok());

    // An agent that is not its employee's current session changes nothing.
    let unbound = || Author {
        current: false,
        ..member("employee-casey", false)
    };
    let refused = write(&tree, &filed, None, &unbound).unwrap_err();
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (403, "Current employee session required")
    );

    // Every saved change has one audit line, written by its author with its session.
    let lines = audit(&tree);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].starts_with(
        r#"{"at":5,"action":"board-issue-add","by":"employee-casey","session":"session-employee-casey","id":"i-"#
    ));
    assert!(lines[2].starts_with(&format!(
        r#"{{"at":5,"action":"board-issue-update","by":"employee-casey","session":"session-employee-casey","id":"{id}","status":"doing"}}"#
    )));
}

#[test]
fn a_grant_withdrawn_while_the_change_is_audited_stops_the_save() {
    let tree = Tree::new();
    let file = tree.0.join(FILE);
    let reads = Cell::new(0);
    let seen = RefCell::new(Vec::new());
    // The lead's grant is gone when the Office looks again after the audit line.
    let demoted = || {
        reads.set(reads.get() + 1);
        let author = member("employee-lee", reads.get() == 1);
        seen.borrow_mut().push(author.may_plan);
        author
    };
    let planned = card(Kind::Create, r#"{"title":"Planned","status":"todo"}"#, true);
    let refused = write(&tree, &planned, None, &demoted).unwrap_err();
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (403, "Board management permission required to plan an issue")
    );
    assert_eq!(*seen.borrow(), [true, false]);
    assert!(!file.exists());
    assert_eq!(audit(&tree).len(), 1);
}
