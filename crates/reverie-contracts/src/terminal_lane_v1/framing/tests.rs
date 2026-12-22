use super::*;
use crate::terminal_lane_v1::{MAX_FRAME, prefix};

fn frame(document: &[u8]) -> Vec<u8> {
    [&prefix(document).unwrap()[..], document].concat()
}

fn all(reader: &mut Deframer, now: Instant) -> Vec<Taken> {
    std::iter::from_fn(|| reader.take(now)).collect()
}

fn document(text: &str) -> Taken {
    Taken::Document(text.as_bytes().to_vec())
}

#[test]
fn whole_frames_come_out_in_order_however_the_bytes_arrive() {
    let stream = [frame(b"{\"a\":1}"), frame(b"[2]"), frame(b"3")].concat();
    for chunk in [1, 2, 3, 5, stream.len()] {
        let mut reader = Deframer::default();
        let now = Instant::now();
        let mut taken = Vec::new();
        for bytes in stream.chunks(chunk) {
            reader.received().extend_from_slice(bytes);
            taken.extend(all(&mut reader, now));
        }
        assert_eq!(
            taken,
            [document("{\"a\":1}"), document("[2]"), document("3")],
            "{chunk}"
        );
        assert_eq!(reader.deadline(), None);
        assert!(!reader.lost());
    }
}

#[test]
fn a_signal_never_occurs_in_a_frame() {
    // The largest prefix begins with a zero byte, and UTF-8 has no 0xFF.
    assert_eq!(prefix(&vec![b' '; MAX_FRAME]).unwrap()[0], 0);
    for signal in [ASK, MARK] {
        assert!(String::from_utf8(signal.to_vec()).is_err());
    }
    assert!(announced([0xFF; 4]).is_err());
}

#[test]
fn a_length_no_frame_may_have_loses_the_place_until_the_peers_mark() {
    let mut reader = Deframer::default();
    let now = Instant::now();
    reader.received().extend_from_slice(&frame(b"1"));
    reader.received().extend_from_slice(&[0, 0, 0, 0]);
    reader
        .received()
        .extend_from_slice(b"what follows cannot be framed");
    assert_eq!(all(&mut reader, now), [document("1"), Taken::Lost]);
    assert!(reader.lost());
    // More of the same is discarded without a second report.
    reader.received().extend_from_slice(&frame(b"2"));
    reader.received().extend_from_slice(&[0xFF, 0xFF, 0xFF]);
    assert_eq!(all(&mut reader, now), []);
    assert!(reader.received().len() <= 3);
    // The mark may arrive in pieces, and frames follow it at once.
    reader.received().extend_from_slice(&[0xFF, 2]);
    reader.received().extend_from_slice(&frame(b"3"));
    assert_eq!(all(&mut reader, now), [Taken::Found, document("3")]);
    assert!(!reader.lost());
}

#[test]
fn an_ask_is_answered_at_a_frame_boundary_and_while_lost() {
    let mut reader = Deframer::default();
    let now = Instant::now();
    reader.received().extend_from_slice(&frame(b"1"));
    reader.received().extend_from_slice(&ASK);
    reader.received().extend_from_slice(&frame(b"2"));
    assert_eq!(
        all(&mut reader, now),
        [document("1"), Taken::Asked, document("2")]
    );
    // Both sides lost at once: each answers the other's ask on the way to its mark.
    let mut reader = Deframer::adrift();
    reader.received().extend_from_slice(b"\xFF\xFFtorn");
    reader.received().extend_from_slice(&ASK);
    reader
        .received()
        .extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 9]);
    reader.received().extend_from_slice(&MARK);
    reader.received().extend_from_slice(&frame(b"3"));
    assert_eq!(
        all(&mut reader, now),
        [Taken::Asked, Taken::Found, document("3")]
    );
}

#[test]
fn a_mark_nobody_waits_for_is_skipped_and_an_unknown_signal_loses_the_place() {
    let mut reader = Deframer::default();
    let now = Instant::now();
    reader.received().extend_from_slice(&MARK);
    reader.received().extend_from_slice(&MARK);
    reader.received().extend_from_slice(&frame(b"1"));
    assert_eq!(all(&mut reader, now), [document("1")]);
    reader
        .received()
        .extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(all(&mut reader, now), []);
    reader.received().push(7);
    assert_eq!(all(&mut reader, now), [Taken::Lost]);
}

#[test]
fn an_unfinished_frame_loses_the_place_only_past_its_deadline() {
    let mut reader = Deframer::default();
    let began = Instant::now();
    let whole = frame(b"{\"slow\":true}");
    reader.received().extend_from_slice(&whole[..6]);
    assert_eq!(all(&mut reader, began), []);
    assert_eq!(reader.deadline(), Some(began + FRAME_DEADLINE));
    // Later bytes of the same frame do not move its deadline.
    reader.received().extend_from_slice(&whole[6..8]);
    let later = began + FRAME_DEADLINE - Duration::from_millis(1);
    assert_eq!(all(&mut reader, later), []);
    assert_eq!(reader.deadline(), Some(began + FRAME_DEADLINE));
    assert_eq!(all(&mut reader, began + FRAME_DEADLINE), [Taken::Lost]);
    assert_eq!(reader.deadline(), None);

    // A frame finished in time clears it, and the next frame gets its own.
    let mut reader = Deframer::default();
    reader.received().extend_from_slice(&whole[..6]);
    assert_eq!(all(&mut reader, began), []);
    reader.received().extend_from_slice(&whole[6..]);
    reader.received().push(0);
    assert_eq!(all(&mut reader, later), [document("{\"slow\":true}")]);
    assert_eq!(reader.deadline(), Some(later + FRAME_DEADLINE));
}

#[test]
fn a_frame_that_swallowed_an_ask_still_ends_in_a_found_place() {
    // The peer restarted in the middle of a frame: its ask lands inside the frame this reader
    // was still waiting for, so this reader loses its place only at the next head.
    let mut reader = Deframer::default();
    let now = Instant::now();
    let torn = frame(b"{\"rows\":[1,2,3,4,5,6,7,8]}");
    reader.received().extend_from_slice(&torn[..torn.len() - 9]);
    reader.received().extend_from_slice(&ASK);
    assert_eq!(all(&mut reader, now), []);
    // The peer asks again, as a side that is still lost does.
    reader.received().extend_from_slice(&ASK);
    // The frame is complete, of bytes that are no document, and one stray byte is left.
    let taken = all(&mut reader, now);
    assert!(matches!(taken[..], [Taken::Document(_)]), "{taken:?}");
    reader.received().extend_from_slice(&ASK);
    reader.received().extend_from_slice(&MARK);
    reader.received().extend_from_slice(&frame(b"1"));
    assert_eq!(
        all(&mut reader, now),
        [Taken::Lost, Taken::Asked, Taken::Found, document("1")]
    );
}
