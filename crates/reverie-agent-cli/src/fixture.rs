//! A fixture of the office and of the process around a command, for tests.
use crate::{
    api::{Api, Failed, Reply, Request, Response},
    context::{Context, Environment, tests::environment},
    json::parse,
    ui::{Deps, tests::Captured},
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    thread::JoinHandle,
};

pub(crate) const SID: &str = "11111111-1111-4111-8111-111111111111";

/// An office that answers from a closure and keeps every request it was sent.
pub(crate) struct Office<'a> {
    pub(crate) calls: Vec<Request>,
    answer: Box<dyn FnMut(&Request) -> Reply + 'a>,
}

impl<'a> Office<'a> {
    pub(crate) fn new(answer: impl FnMut(&Request) -> Reply + 'a) -> Self {
        Self {
            calls: Vec::new(),
            answer: Box::new(answer),
        }
    }

    pub(crate) fn paths(&self) -> Vec<&str> {
        self.calls.iter().map(|call| call.path.as_str()).collect()
    }
}

impl Api for Office<'_> {
    fn request(&mut self, _context: &Context, request: &Request) -> Reply {
        self.calls.push(request.clone());
        (self.answer)(request)
    }
}

/// A JSON reply with this status.
pub(crate) fn json(status: u16, body: &str) -> Reply {
    Ok(Response {
        status,
        json: Some(parse(body).unwrap_or_else(|| panic!("fixture JSON: {body}"))),
        text: body.to_owned(),
        ..Response::default()
    })
}

/// `{"success":true,"data":...}` with 200.
pub(crate) fn data(body: &str) -> Reply {
    json(200, &format!(r#"{{"success":true,"data":{body}}}"#))
}

pub(crate) fn thrown(message: &str) -> Reply {
    Err(Failed(message.to_owned()))
}

/// One command run against a fixture office.
pub(crate) struct Run {
    pub(crate) context: Context,
    pub(crate) env: Environment,
    pub(crate) io: Captured,
    pub(crate) json: bool,
}

impl Run {
    pub(crate) fn new() -> Self {
        Self {
            context: Context {
                api_url: "http://fixture".into(),
                self_id: SID.into(),
                auth: None,
                worker_identity: None,
            },
            env: environment(&[]),
            io: Captured::default(),
            json: true,
        }
    }

    pub(crate) fn plain(mut self) -> Self {
        self.json = false;
        self
    }

    pub(crate) fn session(mut self, id: &str) -> Self {
        self.context.self_id = id.to_owned();
        self
    }

    pub(crate) fn env(mut self, pairs: &[(&str, &str)]) -> Self {
        self.env = environment(pairs);
        self
    }

    pub(crate) fn deps<'a>(&'a mut self, api: &'a mut dyn Api) -> Deps<'a> {
        Deps {
            context: &self.context,
            api,
            io: &mut self.io,
            json: self.json,
            paint: crate::ui::Paint::default(),
            env: &self.env,
        }
    }
}

/// A private directory for custody fixtures, removed when dropped. Custody refuses an ancestor
/// others may write; tests also trust root's sticky temporary root (`Root::shared_level`), so
/// `TMPDIR` may be `/tmp` or a private directory below it, but not a writable directory of anyone else.
pub(crate) struct Home(PathBuf);

impl Home {
    pub(crate) fn new(label: &str) -> Self {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        for ancestor in base.ancestors() {
            let info = std::fs::metadata(ancestor).unwrap();
            let mode = info.mode();
            let shared_root = info.uid() == 0 && mode & 0o1000 != 0;
            assert!(
                mode & 0o022 == 0 || shared_root,
                "custody fixtures need TMPDIR without an ancestor others may write; {} is {:o}",
                ancestor.display(),
                mode & 0o7777
            );
        }
        let mut random = [0_u8; 8];
        getrandom::getrandom(&mut random).unwrap();
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = base.join(format!("reverie-{label}-{name}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    pub(crate) fn join(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One request: its head, a blank line, then its body.
fn read_request(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    head.push_str("\r\n");
    head.push_str(&String::from_utf8_lossy(&body));
    head
}

/// A loopback HTTP server that answers each connection with the raw reply for its request and
/// returns the request heads it saw, bodies included.
pub(crate) fn serve(
    connections: usize,
    answer: impl Fn(&str) -> Vec<u8> + Send + 'static,
) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..connections {
            let (mut stream, _) = listener.accept().unwrap();
            let head = read_request(&stream);
            let _ = stream.write_all(&answer(&head));
            seen.push(head);
        }
        seen
    });
    (url, server)
}

/// A complete HTTP/1.1 reply with a JSON body.
pub(crate) fn http_json(status: u16, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}
