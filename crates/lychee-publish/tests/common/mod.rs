use std::collections::BTreeMap;
pub mod archives;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lychee_publish::{Outcome, PlanMode, PublishEngine, PublishPlatform, PublishRequest, Run};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

// Each route returns a 200 JSON envelope or a custom response (status, headers or body).
macro_rules! mock_routes {
    (|$req:ident, $base:pat_param| $key:expr; $($arms:tt)+) => {
        $crate::common::mock_routes!(|$req, $base| let route = $key; $($arms)+)
    };
    (|$req:ident, $base:pat_param| let $route:ident = $key:expr;
        $($pattern:pat $(if $guard:expr)? => $kind:ident $body:tt),+ $(,)?) => {
        $crate::common::Server::start(move |$req, $base| {
            let $route = $key;
            match $route {
                $($pattern $(if $guard)? => $crate::common::mock_routes!(@reply $kind $body),)+
                other => panic!("unexpected {} mock route {other:?}", $req.method),
            }
        }).await
    };
    (@reply send ($response:expr)) => { $response };
    (@reply send $response:block) => { $response };
    (@reply $kind:ident ($value:expr)) => { $crate::common::Response::$kind($value) };
    (@reply $kind:ident $json:tt) => { $crate::common::Response::$kind(serde_json::json!($json)) };
}
pub(crate) use mock_routes;

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
    pub headers: BTreeMap<String, String>,
}

impl Request {
    pub fn route(&self) -> &str {
        self.path.split('?').next().unwrap()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub async fn execute(
    engine: &PublishEngine<'_, impl PublishPlatform>,
    request: &PublishRequest,
) -> Outcome {
    let Run::Execute(outcome) = engine.run(PlanMode::Execute, request).await.unwrap() else {
        panic!("execute returned a plan");
    };
    outcome
}

pub struct Response {
    status: u16,
    body: Vec<u8>,
    delay: Duration,
    headers: Vec<(&'static str, String)>,
}

impl Response {
    pub fn ok(body: Value) -> Self {
        Self::json(200, body)
    }

    pub fn dd(result: Value) -> Self {
        Self::ok(json!({"code": 0, "result": result}))
    }

    pub fn modus(data: Value) -> Self {
        Self::ok(json!({"code": 200, "data": data}))
    }

    pub fn blackbox(result: Value) -> Self {
        Self::ok(json!({"status": "ok", "result": result}))
    }

    pub fn json(status: u16, body: Value) -> Self {
        Self::bytes(status, serde_json::to_vec(&body).unwrap())
            .header("Content-Type", "application/json".into())
    }

    pub fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            body,
            delay: Duration::ZERO,
            headers: Vec::new(),
        }
    }

    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn header(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }
}

pub struct Server {
    pub url: String,
    calls: Arc<Mutex<Vec<Request>>>,
    task: JoinHandle<()>,
}

impl Server {
    pub async fn start(
        handler: impl Fn(&Request, &str) -> Response + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let base = url.clone();
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    socket = listener.accept() => {
                        let (mut socket, _) = socket.unwrap();
                        let handler = &handler;
                        let (request, response) = match read_request(&mut socket).await {
                            Some(request) => {
                                let response = handler(&request, &base);
                                (request, response)
                            }
                            None => continue,
                        };
                        recorded.lock().unwrap().push(request);
                        clients.spawn(write_response(socket, response));
                    }
                    _ = clients.join_next(), if !clients.is_empty() => {}
                }
            }
        });
        Self { url, calls, task }
    }

    pub fn calls(&self) -> Vec<Request> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, method: &str, path: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request.method == method && request.path.split('?').next() == Some(path)
            })
            .count()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_request(socket: &mut TcpStream) -> Option<Request> {
    let mut raw = Vec::new();
    let mut buffer = [0; 8192];
    let end = loop {
        let count = socket.read(&mut buffer).await.ok()?;
        if count == 0 || raw.len() > 1024 * 1024 {
            return None;
        }
        raw.extend_from_slice(&buffer[..count]);
        if let Some(header) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break header + 4;
        }
    };
    let header = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = header.lines();
    let mut line = lines.next()?.split_whitespace();
    let method = line.next()?.to_owned();
    let path = line.next()?.to_owned();
    let headers: BTreeMap<_, _> = lines
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    while raw.len() - end < length {
        let count = socket.read(&mut buffer).await.ok()?;
        if count == 0 {
            return None;
        }
        raw.extend_from_slice(&buffer[..count]);
    }
    Some(Request {
        method,
        path,
        headers,
        body: raw[end..end + length].to_vec(),
    })
}

async fn write_response(mut socket: TcpStream, response: Response) {
    tokio::time::sleep(response.delay).await;
    let mut header = format!(
        "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in response.headers {
        header.push_str(&format!("{name}: {value}\r\n"));
    }
    header.push_str("\r\n");
    if socket.write_all(header.as_bytes()).await.is_ok() {
        let _ = socket.write_all(&response.body).await;
    }
}

pub fn archive() -> Vec<u8> {
    archives::zip(&[(
        "Fixture/Fixture.toc",
        b"## Interface: 120105\n## Version: fixture-1\n",
    )])
}
