//! Cross-room mention matching and pagination.
mod matching;
pub use matching::{Matcher, MessageFacts, MessageText, Reason};

/// Stable order of messages in the office database.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cursor {
    pub at: u64,
    pub id: String,
}

pub struct Scan {
    pub last: Cursor,
    pub capped: bool,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Latest,
    Forward,
}

pub struct Page {
    pub indices: Vec<usize>,
    pub next: Option<Cursor>,
    pub complete: bool,
    pub older_omitted: bool,
}

/// The earliest capped room limits forward reads. A reverse scan instead
/// omits older history and resumes forward after the newest message scanned.
pub fn select(
    direction: Direction,
    after: &Cursor,
    limit: usize,
    scans: &[Scan],
    matches: &[Cursor],
) -> Option<Page> {
    if !(1..=200).contains(&limit) {
        return None;
    }
    let latest = scans.iter().map(|s| &s.last).max();
    let cap = scans.iter().filter(|s| s.capped).map(|s| &s.last).min();
    let recent = matches!(direction, Direction::Latest);
    let boundary = if recent { latest } else { cap.or(latest) };
    let mut indices: Vec<_> = matches
        .iter()
        .enumerate()
        .filter(|(_, key)| *key > after && boundary.is_some_and(|end| *key <= end))
        .map(|(index, _)| index)
        .collect();
    indices.sort_by_key(|&i| &matches[i]);
    let truncated = indices.len() > limit;
    if recent && truncated {
        indices.drain(..indices.len() - limit);
    } else {
        indices.truncate(limit);
    }
    let next = if truncated && !recent {
        indices.last().map(|&i| &matches[i])
    } else {
        boundary.filter(|key| *key > after)
    };
    Some(Page {
        indices,
        next: next.cloned(),
        complete: recent || (!truncated && cap.is_none()),
        older_omitted: recent && (truncated || cap.is_some()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(id: &str) -> Cursor {
        Cursor {
            at: 10,
            id: id.into(),
        }
    }

    #[test]
    fn latest_page_skips_old_history_and_resumes_after_non_matching_tail() {
        let scans = [
            Scan {
                last: key("b"),
                capped: true,
            },
            Scan {
                last: key("e"),
                capped: false,
            },
        ];
        let hits = [key("d"), key("a"), key("c")];
        let page = select(Direction::Latest, &key(""), 2, &scans, &hits).unwrap();
        assert_eq!(page.indices, [2, 0]);
        assert_eq!(page.next, Some(key("e")));
        assert!(page.complete && page.older_omitted);
        let forward = select(Direction::Forward, &key(""), 2, &scans, &hits).unwrap();
        assert_eq!(forward.indices, [1]);
        assert_eq!(forward.next, Some(key("b")));
        assert!(!forward.complete && !forward.older_omitted);
    }

    #[test]
    fn limit_and_equal_timestamps_never_skip_an_unreturned_hit() {
        let scans = [Scan {
            last: key("z"),
            capped: false,
        }];
        let hits = [key("d"), key("b"), key("c")];
        let page = select(Direction::Forward, &key("b"), 1, &scans, &hits).unwrap();
        assert_eq!(page.indices, [2]);
        assert_eq!(page.next, Some(key("c")));
        assert!(!page.complete);
        for invalid in [0, 201] {
            assert!(select(Direction::Latest, &key(""), invalid, &scans, &hits).is_none());
        }
    }
}
