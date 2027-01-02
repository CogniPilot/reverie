use super::*;
use serde_json::{Value, json};

fn generation(value: u64) -> Generation {
    Generation::try_new(value).unwrap()
}

fn id(value: u64) -> RequestId {
    RequestId::try_new(value).unwrap()
}

fn pane(name: &str, pid: i32) -> Pane {
    Pane {
        mux_name: MuxName::parse(name).unwrap(),
        pid: PanePid::try_new(pid).unwrap(),
    }
}

fn request(document: Value) -> Result<Request, Malformed> {
    Request::decode(document.to_string().as_bytes())
}

#[test]
fn requests_keep_the_documented_wire_shape() {
    let start = request(json!({"version":1,"id":1,"op":{"statsStart":{"intervalMs":2000}}}));
    assert_eq!(
        start.unwrap().operation,
        Operation::StatsStart {
            interval_ms: Interval::from_millis(2000).unwrap()
        }
    );
    let stop = request(json!({"version":1,"id":2,"op":"statsStop"})).unwrap();
    assert_eq!((stop.id, stop.operation), (id(2), Operation::StatsStop));
    let read = Request {
        id: id(JS_SAFE_MAX),
        operation: Operation::StatsRead {
            panes: Panes::try_new(vec![pane("reverie-abcd1234", 4242)]).unwrap(),
        },
    };
    let encoded = read.encode().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&encoded).unwrap(),
        json!({"version":1,"id":JS_SAFE_MAX,"op":{"statsRead":{"panes":[
            {"muxName":"reverie-abcd1234","pid":4242}
        ]}}})
    );
    assert_eq!(Request::decode(&encoded), Ok(read));
}

#[test]
fn asynchronous_pane_documents_use_the_existing_bounded_transfer_contract() {
    let operation = json!({"sessionPane":{"request":{"kind":"append","handle":7,"offset":0,"units":[0xd800,13]}}});
    let frame = json!({"version":1,"id":9,"op":operation});
    let decoded = request(frame.clone()).unwrap();
    assert_eq!(
        decoded.operation,
        Operation::SessionPane {
            request: document::Transfer::Append {
                handle: id(7),
                offset: 0,
                units: vec![0xd800, 13]
            },
        }
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&decoded.encode().unwrap()).unwrap(),
        frame
    );
    for bad in [
        json!({"sessionPane":{"request":{"kind":"append","handle":7,"offset":0,"units":[65536]}}}),
        json!({"sessionPane":{"request":{"kind":"commit","handle":7,"replay":true}}}),
    ] {
        assert_eq!(
            request(json!({"version":1,"id":9,"op":bad})),
            Err(Malformed::Operation(id(9)))
        );
    }
}

#[test]
fn an_unsound_envelope_ends_the_lane_and_an_unserved_operation_is_refused_by_id() {
    for envelope in [
        json!({"version":2,"id":1,"op":"statsStop"}),
        json!({"version":1,"id":0,"op":"statsStop"}),
        json!({"version":1,"id":JS_SAFE_MAX + 1,"op":"statsStop"}),
        json!({"version":1,"id":1.5,"op":"statsStop"}),
        json!({"version":1,"op":"statsStop"}),
        json!({"version":1,"id":1}),
        json!({"version":1,"id":1,"op":"statsStop","token":"extra"}),
        json!([1]),
    ] {
        assert_eq!(
            request(envelope.clone()),
            Err(Malformed::Frame),
            "{envelope}"
        );
    }
    assert_eq!(Request::<Operation>::decode(b"{"), Err(Malformed::Frame));
    for operation in [
        json!("inputPrepare"),
        json!({"statsStart":{"intervalMs":499}}),
        json!({"statsStart":{"intervalMs":60001}}),
        json!({"statsStart":{"intervalMs":2000,"panes":[]}}),
        json!({"statsStart":{}}),
        json!({"statsStop":{"now":true}}),
        json!({"statsRead":{"panes":[{"muxName":"reverie-ab","pid":1}]}}),
        json!({"statsRead":{"panes":[{"muxName":"reverie-AB","pid":7}]}}),
        json!({"statsRead":{"panes":[{"muxName":"other-ab","pid":7}]}}),
        json!({"statsRead":{"panes":[{"muxName":"reverie-ab","pid":7,"sessionId":"x"}]}}),
        json!({"statsRead":{"panes":[{"muxName":format!("reverie-{}", "a".repeat(57)),"pid":7}]}}),
    ] {
        let refused = request(json!({"version":1,"id":9,"op":operation}));
        assert_eq!(refused, Err(Malformed::Operation(id(9))), "{operation}");
    }
    let many = vec![json!({"muxName":"reverie-ab","pid":7}); MAX_PANES + 1];
    assert_eq!(
        request(json!({"version":1,"id":9,"op":{"statsRead":{"panes":many}}})),
        Err(Malformed::Operation(id(9)))
    );
}

#[test]
fn owner_frames_carry_the_generation_and_exactly_one_body() {
    let row = Row::try_new(pane("reverie-ab", 7), 12.5, 0.3, 2, 1_700_000_000_000).unwrap();
    let rows = Rows::bounded([row]);
    let stats = json!({"rows":[{
        "muxName":"reverie-ab","pid":7,"memoryMB":12.5,"cpuPercent":0.3,"childCount":2,
        "updatedAt":1_700_000_000_000_u64
    }]});
    let cases = [
        (
            Frame::Reply {
                id: id(3),
                generation: generation(4),
                reply: Reply::Stats { rows: rows.clone() },
            },
            json!({"version":1,"id":3,"generation":4,"reply":{"stats":stats}}),
        ),
        (
            Frame::Reply {
                id: id(5),
                generation: generation(6),
                reply: Reply::StatsStopped,
            },
            json!({"version":1,"id":5,"generation":6,"reply":"statsStopped"}),
        ),
        (
            Frame::Refused {
                id: id(3),
                generation: generation(4),
                refusal: Refusal::BUSY,
            },
            json!({"version":1,"id":3,"generation":4,
                "refused":{"status":429,"error":"Wait before trying again"}}),
        ),
        (
            Frame::Event {
                generation: generation(8),
                event: Event::Stats { rows },
            },
            json!({"version":1,"generation":8,"event":{"stats":stats}}),
        ),
    ];
    for (frame, document) in cases {
        assert_eq!(
            Frame::decode(document.to_string().as_bytes()).as_ref(),
            Some(&frame)
        );
        let encoded = frame.encode().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&encoded).unwrap(), document);
    }
    for document in [
        json!({"version":1,"generation":0,"event":{"stats":{"rows":[]}}}),
        json!({"version":1,"id":3,"generation":4}),
        json!({"version":1,"id":3,"generation":4,"event":{"stats":{"rows":[]}}}),
        json!({"version":1,"generation":4,"reply":"statsStopped"}),
        json!({"version":1,"id":3,"generation":4,"reply":"statsStopped",
            "refused":{"status":503,"error":"x"}}),
        json!({"version":1,"id":3,"generation":4,"refused":{"status":200,"error":"x"}}),
        json!({"version":1,"generation":4,"event":{"stats":{"rows":[],"truncated":true}}}),
        json!({"version":1,"generation":4,"event":{"stats":{"rows":[{
            "muxName":"reverie-ab","pid":7,"memoryMB":-1.0,"cpuPercent":0.0,"childCount":0,
            "updatedAt":1
        }]}}}),
    ] {
        assert_eq!(
            Frame::decode(document.to_string().as_bytes()),
            None,
            "{document}"
        );
    }
}

#[test]
fn a_full_sample_of_the_longest_rows_fits_one_frame() {
    let name = format!(
        "reverie-{}",
        "f".repeat(MuxName::MAX_BYTES - "reverie-".len())
    );
    let longest = Row::try_new(
        pane(&name, i32::MAX),
        f64::MAX,
        f64::MIN_POSITIVE,
        u32::MAX,
        JS_SAFE_MAX,
    )
    .unwrap();
    let rows = Rows::bounded(vec![longest; MAX_PANES + 9]);
    assert_eq!(rows.as_slice().len(), MAX_PANES);
    let encoded = Frame::Event {
        generation: generation(JS_SAFE_MAX),
        event: Event::Stats { rows },
    }
    .encode()
    .unwrap();
    assert!(encoded.len() <= MAX_FRAME, "{}", encoded.len());
    assert_eq!(announced(prefix(&encoded).unwrap()), Ok(encoded.len()));
    assert_eq!(prefix(&[]), Err(Oversize));
    assert_eq!(prefix(&vec![b' '; MAX_FRAME + 1]), Err(Oversize));
    assert_eq!(announced([0; 4]), Err(Oversize));
    assert_eq!(
        announced(((MAX_FRAME + 1) as u32).to_be_bytes()),
        Err(Oversize)
    );
}

#[test]
fn the_synchronous_lane_takes_reads_only_and_answers_in_the_same_envelope() {
    let read = Request::<Read>::decode(br#"{"version":1,"id":3,"op":"status"}"#).unwrap();
    assert_eq!((read.id, &read.operation), (id(3), &Read::Status));
    assert_eq!(
        read.encode().unwrap(),
        br#"{"version":1,"id":3,"op":"status"}"#
    );
    // A command of the asynchronous lane is not a read: it is refused by id, never run.
    for operation in [
        json!("statsStop"),
        json!({"statsStart":{"intervalMs":2000}}),
        json!({"status":{}}),
    ] {
        let document = json!({"version":1,"id":4,"op":operation}).to_string();
        assert_eq!(
            Request::<Read>::decode(document.as_bytes()),
            Err(Malformed::Operation(id(4))),
            "{document}"
        );
    }
    assert_eq!(
        Request::<Read>::decode(br#"{"version":2,"id":4,"op":"status"}"#),
        Err(Malformed::Frame)
    );
    for (sampling, wire) in [
        (None, json!(null)),
        (Interval::from_millis(2000), json!(2000)),
    ] {
        let frame = Frame::Reply {
            id: id(3),
            generation: generation(2),
            reply: Reply::Status { sampling },
        };
        let encoded = frame.encode().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&encoded).unwrap(),
            json!({"version":1,"id":3,"generation":2,"reply":{"status":{"sampling":wire}}})
        );
        assert!(Frame::decode(&encoded).is_some());
    }
}

#[test]
fn a_state_header_round_trips_and_an_unwritten_file_has_none() {
    let header = Header {
        sequence: 0x0102_0304_0506_0708,
        length: 77,
        slot: 1,
    };
    let encoded = header.encode();
    assert_eq!(Header::decode(encoded), Some(header));
    assert_eq!(header.offset(), SLOTS[1]);
    assert_eq!(Header::decode([0; Header::BYTES]), None, "never written");
    for (at, flip) in [(12, 0xff), (15, 0x02), (16, 0x01), (23, 0x80)] {
        let mut bytes = encoded;
        bytes[at] ^= flip;
        assert_eq!(Header::decode(bytes), None, "byte {at}");
    }
    let oversize = Header {
        sequence: 1,
        length: u32::try_from(MAX_DOCUMENT + 1).unwrap(),
        slot: 0,
    };
    assert_eq!(Header::decode(oversize.encode()), None);
}

#[test]
fn the_published_state_keeps_its_wire_shape() {
    let state = State::new(generation(3), Interval::from_millis(2000));
    let document = state.encode().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&document).unwrap(),
        json!({"version":1,"generation":3,"sampling":2000})
    );
    assert_eq!(State::decode(&document), Some(state));
    assert_eq!(
        State::new(generation(1), None).encode().unwrap(),
        br#"{"version":1,"generation":1,"sampling":null}"#
    );
    for other in [
        json!({"version":2,"generation":3,"sampling":null}),
        json!({"version":1,"generation":0,"sampling":null}),
        json!({"version":1,"generation":3,"sampling":null,"sessions":[]}),
    ] {
        assert_eq!(State::decode(other.to_string().as_bytes()), None, "{other}");
    }
}

#[test]
fn the_mux_registry_keeps_its_wire_shape_and_a_row_its_text() {
    // A row crosses as the text the console wrote: its property order is the console's.
    let row = r#"{"sessionId":"s-1","pid":7,"muxName":"reverie-ab","z":null,"a":[1,2.5]}"#;
    let published = format!(
        r#"{{"version":1,"generation":4,"sampling":null,"mux":{{"sessions":[{{"sessionId":"s-1","generation":3,"born":2,"row":{row}}}],"mutations":[{{"sessionId":"s-2","serial":9}}],"exits":[{{"muxName":"reverie-ab","status":0.0,"signal":null,"at":12.0,"reads":2}}],"ended":[{{"sessionId":"s-0","generation":1}}],"metadata":{{"resourceId":"r","status":{{"version":1,"writerId":"w","kind":"no-hold-observed"}}}}}}}}"#
    );
    let state = State::decode(published.as_bytes()).unwrap();
    let mux = state.mux.as_ref().unwrap();
    assert_eq!(mux.sessions[0].row.get(), row);
    assert_eq!(mux.sessions[0].registration.generation, generation(3));
    assert_eq!(mux.sessions[0].born, generation(2));
    assert_eq!(mux.mutations[0].serial, 9);
    assert_eq!(
        String::from_utf8(state.encode().unwrap()).unwrap(),
        published
    );
    // A row is one object, and a session is never born after its registration.
    assert!(Document::parse("[]".into()).is_none());
    assert!(Document::parse("{".into()).is_none());
    let unborn = published.replace(r#""born":2"#, r#""born":4"#);
    assert_eq!(State::decode(unborn.as_bytes()), None);

    let request = Request::<Read>::decode(
        format!(r#"{{"version":1,"id":5,"op":{{"muxPut":{{"registration":{{"sessionId":"s-1","generation":3}},"row":{row}}}}}}}"#)
            .as_bytes(),
    )
    .unwrap();
    let Read::MuxPut {
        registration,
        row: put,
    } = &request.operation
    else {
        panic!("a put");
    };
    assert_eq!((registration.session_id.as_str(), put.get()), ("s-1", row));
    assert_eq!(
        Request::<Read>::decode(br#"{"version":1,"id":5,"op":{"muxRegister":{"row":[1]}}}"#),
        Err(Malformed::Operation(RequestId::try_new(5).unwrap()))
    );
    let reply = Frame::answered(
        RequestId::try_new(5).unwrap(),
        generation(4),
        Ok(Reply::MuxRepaired {
            outcome: Repaired::Reconciled {
                receipt: Document::parse(r#"{"kind":"reconciled"}"#.into()).unwrap(),
            },
        }),
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&reply.encode().unwrap()).unwrap(),
        json!({"version":1,"id":5,"generation":4,"reply":{"muxRepaired":{"outcome":{"reconciled":{"receipt":{"kind":"reconciled"}}}}}})
    );
    let refused = Frame::answered(
        RequestId::try_new(6).unwrap(),
        generation(4),
        Err(Refusal::OWNED),
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&refused.encode().unwrap()).unwrap(),
        json!({"version":1,"id":6,"generation":4,"refused":{"status":409,"error":"Another operation owns this terminal"}})
    );
    let event = Frame::Event {
        generation: generation(4),
        event: Event::PaneExits,
    };
    assert_eq!(
        serde_json::from_slice::<Value>(&event.encode().unwrap()).unwrap(),
        json!({"version":1,"generation":4,"event":"paneExits"})
    );
}
