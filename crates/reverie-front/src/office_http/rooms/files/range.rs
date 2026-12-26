//! A single `Range: bytes=` request against a file of known size.
//!
//! A `<video>` or `<audio>` element can only seek when the server answers ranges with `206`. Only one
//! range is honoured: a multi-range answer needs a multipart body no media element asks for, and a server
//! may ignore a range it does not want to honour. A malformed header is ignored the same way, and a
//! well-formed range outside the file is the one case that earns a `416`.

#[derive(Debug, PartialEq)]
pub(super) enum ByteRange {
    /// No range, another unit or a malformed header: send the whole file.
    Full,
    /// One satisfiable range, inclusive at both ends.
    Partial { start: u64, end: u64 },
    /// Well-formed, and outside the file.
    Unsatisfiable,
}

/// Digits as a position. One too long to be a position is past the end of any file.
fn position(digits: &str) -> u64 {
    if digits.len() > 15 {
        u64::MAX
    } else {
        digits.parse().unwrap_or(u64::MAX)
    }
}

/// Read a `Range` header against a file of `size` bytes. A request that repeated the header has none.
pub(super) fn parse(header: Option<&str>, size: u64) -> ByteRange {
    let Some((unit, spec)) = header.and_then(|header| header.trim().split_once('=')) else {
        return ByteRange::Full;
    };
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let Some((first, last)) = spec.trim().split_once('-') else {
        return ByteRange::Full;
    };
    if !unit.trim().eq_ignore_ascii_case("bytes")
        || !digits(first)
        || !digits(last)
        || (first.is_empty() && last.is_empty())
    {
        return ByteRange::Full;
    }
    // `bytes=-N` is the last N bytes, not "from N to the end".
    if first.is_empty() {
        let suffix = position(last);
        if suffix == 0 || size == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Partial {
            start: size.saturating_sub(suffix),
            end: size - 1,
        };
    }
    let start = position(first);
    if size == 0 || start >= size {
        return ByteRange::Unsatisfiable;
    }
    // `bytes=N-` runs to the end. Chrome opens a media element with `bytes=0-`.
    if last.is_empty() {
        return ByteRange::Partial {
            start,
            end: size - 1,
        };
    }
    let end = position(last);
    // A last position before the first is an invalid header, not an unsatisfiable range.
    if end < start {
        return ByteRange::Full;
    }
    ByteRange::Partial {
        start,
        end: end.min(size - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::{ByteRange::*, parse};

    #[test]
    fn ranges_are_read_as_the_console_reads_them() {
        for (header, size, range) in [
            (None, 1000, Full),
            (Some(""), 1000, Full),
            (Some("bytes=0-"), 1000, Partial { start: 0, end: 999 }),
            (
                Some("bytes=100-199"),
                1000,
                Partial {
                    start: 100,
                    end: 199,
                },
            ),
            (
                Some("bytes=900-5000"),
                1000,
                Partial {
                    start: 900,
                    end: 999,
                },
            ),
            (
                Some("bytes=-100"),
                1000,
                Partial {
                    start: 900,
                    end: 999,
                },
            ),
            (Some("bytes=-5000"), 1000, Partial { start: 0, end: 999 }),
            (Some("bytes=0-0"), 1000, Partial { start: 0, end: 0 }),
            (
                Some("  BYTES = 10-20 "),
                1000,
                Partial { start: 10, end: 20 },
            ),
            (Some("bytes=1000-"), 1000, Unsatisfiable),
            (Some("bytes=1500-1600"), 1000, Unsatisfiable),
            (Some("bytes=-0"), 1000, Unsatisfiable),
            (Some("bytes=0-"), 0, Unsatisfiable),
            (Some("bytes=-10"), 0, Unsatisfiable),
            (Some("bytes=500-100"), 1000, Full),
            (Some("items=0-10"), 1000, Full),
            (Some("bytes 0-10"), 1000, Full),
            (Some("bytes=0-99,200-299"), 1000, Full),
            (Some("bytes=0-99, 200-299"), 1000, Full),
            (Some("bytes="), 1000, Full),
            (Some("bytes=-"), 1000, Full),
            (Some("bytes=abc-def"), 1000, Full),
            (Some("bytes=1.5-2"), 1000, Full),
            (Some("bytes=+1-2"), 1000, Full),
            (Some("bytes=1 -2"), 1000, Full),
            (Some("bytes=1-2-3"), 1000, Full),
        ] {
            assert_eq!(parse(header, size), range, "{header:?} of {size}");
        }
    }

    #[test]
    fn an_absurdly_long_position_is_past_the_end_and_never_wraps() {
        let huge = "9".repeat(400);
        assert_eq!(parse(Some(&format!("bytes={huge}-")), 1000), Unsatisfiable);
        assert_eq!(
            parse(Some(&format!("bytes=0-{huge}")), 1000),
            Partial { start: 0, end: 999 }
        );
        assert_eq!(
            parse(Some(&format!("bytes=-{huge}")), 1000),
            Partial { start: 0, end: 999 }
        );
        assert_eq!(
            parse(Some("bytes=999999999999999-"), u64::MAX),
            Partial {
                start: 999_999_999_999_999,
                end: u64::MAX - 1
            }
        );
    }
}
