//! A failed accept or a full control queue costs one connection, never the generation.
use super::*;

async fn accepting_state(maximum: usize) -> State {
    let mut state = State::new(NonZeroU64::new(1).unwrap(), maximum, 64).unwrap();
    state.listeners[0] = Some(Bound {
        socket: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        accepting: true,
        tls: None,
        epoch: 1,
        resume: None,
    });
    state
}

#[test]
fn a_failed_accept_pauses_the_listener_and_the_generation_keeps_running() {
    runtime().block_on(qualify_accept_error());
}
async fn qualify_accept_error() {
    let mut state = accepting_state(2).await;
    let (events, _network) = mpsc::channel(4);
    let (_signals_tx, mut signals) = watch::channel(None);
    let mut control = Control {
        shutdown: None,
        signals_open: true,
    };
    let failed = Event::Accepted(
        Listener::Main,
        Err(io::Error::from_raw_os_error(libc::EMFILE)),
    );
    let before = Instant::now();
    let outcome = handle_event(&mut state, &mut signals, &events, &mut control, failed).await;
    assert!(matches!(outcome, Ok(None)), "{outcome:?}");
    let resume = state.listeners[0].as_ref().unwrap().resume.unwrap();
    assert!(resume >= before + ACCEPT_PAUSE);
    // The listener accepts again once the pause is over, and the next client opens as id 1.
    let port = state.listeners[0]
        .as_ref()
        .unwrap()
        .socket
        .local_addr()
        .unwrap()
        .port();
    let _client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let socket = accept(&state.listeners[0]).await;
    assert!(Instant::now() >= resume);
    let accepted = Event::Accepted(Listener::Main, socket);
    let outcome = handle_event(&mut state, &mut signals, &events, &mut control, accepted).await;
    assert!(matches!(outcome, Ok(None)), "{outcome:?}");
    assert!(state.listeners[0].as_ref().unwrap().resume.is_none());
    let open = state.outbox.pop().unwrap();
    assert_eq!(open.frame().id, 1);
    assert!(matches!(open.frame().body, Body::ConnOpen { .. }));
}

#[test]
fn a_full_control_queue_refuses_one_connection_without_using_its_id() {
    runtime().block_on(qualify_control_full());
}
async fn qualify_control_full() {
    let mut state = accepting_state(2).await;
    let (events, _network) = mpsc::channel(4);
    let port = state.listeners[0]
        .as_ref()
        .unwrap()
        .socket
        .local_addr()
        .unwrap()
        .port();
    let full = Outbox::new(NonZeroU64::new(1).unwrap(), 0);
    let roomy = std::mem::replace(&mut state.outbox, full);
    let mut refused = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let socket = accept(&state.listeners[0]).await.unwrap();
    state
        .accepted(Listener::Main, socket, &events)
        .await
        .unwrap();
    assert_eq!(refused.read(&mut [0]).await.unwrap(), 0);
    assert!(state.clients.is_empty());
    state.outbox = roomy;
    let _client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let socket = accept(&state.listeners[0]).await.unwrap();
    state
        .accepted(Listener::Main, socket, &events)
        .await
        .unwrap();
    assert_eq!(state.outbox.pop().unwrap().frame().id, 1);
}
