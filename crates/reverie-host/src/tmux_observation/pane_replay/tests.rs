use super::*;

fn size(cols: u32, rows: u32, cursor_x: u32, cursor_y: u32) -> PaneGeometry {
    PaneGeometry {
        cols,
        rows,
        cursor_x,
        cursor_y,
        history_lines: None,
        alternate_on: None,
    }
}

#[test]
fn visible_repaint_keeps_the_last_column_and_addresses_each_row() {
    for (text, geometry, expected) in [
        (
            "xxxxxxxxxx\nnext line\n",
            size(10, 4, 2, 1),
            "\x1b[1;1Hxxxxxxxxxx\x1b[2;1Hnext line\x1b[2;3H",
        ),
        ("abcd", size(4, 1, 0, 0), "\x1b[1;1Habcd\x1b[1;1H"),
        ("abc界def", size(5, 1, 0, 0), "\x1b[1;1Habc界\x1b[1;1H"),
        ("abc界def", size(4, 1, 0, 0), "\x1b[1;1Habc\x1b[1;1H"),
        (
            "a\u{301}bc",
            size(4, 1, 0, 0),
            "\x1b[1;1Ha\u{301}bc\x1b[1;1H",
        ),
        ("a👩‍🔧b", size(3, 1, 9, 9), "\x1b[1;1Ha👩‍🔧\x1b[1;3H"),
    ] {
        assert_eq!(visible_frame(text, Some(&geometry)), expected, "{text:?}");
    }
    let lines = (1..=50)
        .map(|row| format!("row-{row}\n"))
        .collect::<String>();
    let snapshot = visible_frame(&lines, Some(&size(100, 50, 5, 49)));
    assert_eq!(snapshot.matches(";1Hrow-").count(), 50);
    assert!(snapshot.ends_with("\x1b[50;1Hrow-50\x1b[50;6H"));
}

#[test]
fn visible_repaint_limits_styled_text_by_cells_and_discards_other_controls() {
    assert_eq!(
        visible_frame("\x1b[31mabcdef\x1b[0m", Some(&size(4, 1, 0, 0))),
        "\x1b[1;1H\x1b[31mabcd\x1b[0m\x1b[1;1H"
    );
    assert_eq!(
        visible_frame(
            "\x1b[32mgreen\x1b[0m\x1b[2K\x1b[10;20H\x1b]0;ignored\x07tail",
            Some(&size(40, 2, 0, 0)),
        ),
        "\x1b[1;1H\x1b[32mgreen\x1b[0mtail\x1b[0m\x1b[1;1H"
    );
}

#[test]
fn history_preserves_blank_rows_only_with_a_cursor_and_normalizes_line_endings() {
    for (raw, normalized) in [
        ("one\ntwo\nthree", "one\r\ntwo\r\nthree"),
        ("one\r\ntwo\r\nthree", "one\r\ntwo\r\nthree"),
        (
            "crlf\r\nbare\ncrlf2\r\nbare2",
            "crlf\r\nbare\r\ncrlf2\r\nbare2",
        ),
        ("progress\rdone", "progress\rdone"),
        ("single frame", "single frame"),
        ("", ""),
    ] {
        assert_eq!(normalize_eol(raw), normalized);
    }
    assert_eq!(history_frame("row\n\n\n", None), "row");
    assert_eq!(visible_frame("one\ntwo\n", None), "one\r\ntwo");
    assert_eq!(
        history_frame("row\n\n\n", Some(&size(80, 24, 2, 20))),
        "row\r\n\r\n\x1b[3A\r\x1b[2C"
    );
    assert_eq!(
        history_frame("row\n", Some(&size(80, 24, 5, 23))),
        "row\r\x1b[5C"
    );
    assert_eq!(
        history_frame("row\n", Some(&size(80, 10, 0, 0))),
        "row\x1b[9A\r"
    );
}

#[test]
fn blank_or_styled_blank_history_keeps_the_existing_recording() {
    let styled_blank = "\x1b[m   \x1b[0m\n\x1b[m   \x1b[0m";
    let geometry = size(80, 24, 0, 0);
    for blank in ["\n\n\n", styled_blank] {
        assert_eq!(history_frame(blank, Some(&geometry)), "");
    }
    assert!(has_visible_content("\x1b[m   \x1b[0m\n\x1b[m x \x1b[0m"));
}

#[test]
fn separate_captures_keep_their_own_styles() {
    for (history, frame, expected) in [
        (
            "old 1\nold 2\n",
            "frame 1\nframe 2\n",
            "old 1\nold 2\x1b[0m\nframe 1\nframe 2\n",
        ),
        ("old 1", "frame 1", "old 1\x1b[0m\nframe 1"),
        (
            "\x1b[41mRED ROW\n",
            "plain\n",
            "\x1b[41mRED ROW\x1b[0m\nplain\n",
        ),
        ("", "frame\n", "frame\n"),
        ("\n", "frame\n", "\x1b[0m\nframe\n"),
    ] {
        let remote = RemotePaneHistory {
            scrollback: history.into(),
            screen: None,
        };
        assert_eq!(join_history(&remote, frame), expected);
    }
    let remote = RemotePaneHistory {
        scrollback: "old\n\x1b[41mRED\n".into(),
        screen: Some("s1\ns2\ns3\ns4\n$ \n".into()),
    };
    let frame = "s2\ns3\ns4\n$ \nnew\n";
    assert_eq!(
        join_history(&remote, frame),
        format!("old\n\x1b[41mRED\x1b[0m\ns1\x1b[0m\n{frame}")
    );
}

#[test]
fn remote_history_keeps_only_screen_rows_above_a_reliable_overlap() {
    for (screen, frame, prefix) in [
        ("s1\ns2\ns3\n$ \n\n\n", "s1\ns2\ns3\n$ \n\n\n", ""),
        (
            "s1\ns2\ns3\ns4\ns5\ns6\ns7\n$ make\n",
            "s4\ns5\ns6\ns7\n$ make\nout 1\nout 2\nout 3\n",
            "s1\ns2\ns3\x1b[0m\n",
        ),
        (
            "t1\nt2\ns1\ns2\ns3\n$ \n",
            "s1\ns2\ns3\n$ \n",
            "t1\nt2\x1b[0m\n",
        ),
        (
            "s1\ns2\ns3\ns4\n$ par\n",
            "s2\ns3\ns4\n$ partial line done\nnext\n",
            "s1\x1b[0m\n",
        ),
        (
            "\x1b[38;5;1ms1\x1b[39m\ns2  \ns3\ns4\n$ \n",
            "s2\n\x1b[1ms3\x1b[0m\ns4\n$ \nnew\n",
            "\x1b[38;5;1ms1\x1b[39m\x1b[0m\n",
        ),
        ("s1\ns2\n$ \n", "x1\nx2\nx3\n", ""),
        ("s1\n\n\n$ \n", "\n\nother\nrows\n", ""),
        ("a\nb\na\nb\n$ \n", "a\nb\na\nb\n$ x\n", ""),
        (
            "s1\nspin |\ns3\n$\nout\n$ \n",
            "spin /\ns3\n$\nout\n$ \nnew\n",
            "",
        ),
    ] {
        let remote = RemotePaneHistory {
            scrollback: "h1\nh2\n".into(),
            screen: Some(screen.into()),
        };
        assert_eq!(
            join_history(&remote, frame),
            format!("h1\nh2\x1b[0m\n{prefix}{frame}"),
            "{screen:?}"
        );
    }
}

#[test]
fn overlap_requires_three_rows_with_at_least_two_nonblank() {
    for (screen, frame, index) in [
        ("a\nb\nc\nd\n$\n", "b\nc\nd\n$\ne\n", Some(1)),
        ("a\nx\n\n\nz\n", "x\n\n\nz\nq\n", None),
        ("a\nb\nc\n$\n", "z\n", None),
        ("", "a\n", None),
        ("only row\n", "only row\n", None),
    ] {
        assert_eq!(
            frame_start(&rows(screen).collect::<Vec<_>>(), rows(frame)),
            index
        );
    }
}
