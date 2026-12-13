use crate::{
    audit::{AuditStatus, McpAuditEntry},
    error::{McpError, McpResult, lock_error},
    protocol::{McpServer, PROTOCOL_VERSION},
    random::random_hex,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_HEADERS: usize = 16 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_SESSIONS: usize = 64;
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub fn run_stdio(server: &McpServer, reader: impl BufRead, writer: impl Write) -> McpResult<()> {
    server.tools().policy().read()?.ensure_active()?;
    thread::scope(|scope| {
        let (stop, receiver) = mpsc::channel::<()>();
        let worker = scope.spawn(move || -> McpResult<()> {
            loop {
                match receiver.recv_timeout(Duration::from_secs(1)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        server.tools().approval_hub().expire()?
                    }
                }
            }
        });
        let result = stdio_loop(server, reader, writer);
        drop(stop);
        worker
            .join()
            .map_err(|_| McpError::Internal("approval expiry worker panicked".into()))??;
        result
    })
}

fn stdio_loop(
    server: &McpServer,
    mut reader: impl BufRead,
    mut writer: impl Write,
) -> McpResult<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .by_ref()
            .take((MAX_MESSAGE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        if line.len() > MAX_MESSAGE_BYTES {
            server.tools().audit().append(&McpAuditEntry::new(
                "stdio",
                "oversized_message",
                AuditStatus::Rejected,
            ))?;
            return Err(McpError::Limit("stdio message exceeds 1 MiB".into()));
        }
        if let Some(response) = server.handle_bytes(&line)? {
            serde_json::to_writer(&mut writer, &response)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
}

struct HttpSession {
    server: Arc<McpServer>,
    last_used: Instant,
}

#[derive(Clone)]
pub struct HttpShutdown(Arc<HttpStop>);

struct HttpStop {
    stopped: AtomicBool,
    wake: mio::Waker,
}

impl HttpShutdown {
    pub fn stop(&self) -> io::Result<()> {
        self.0.stopped.store(true, Ordering::Release);
        self.0.wake.wake()
    }
}

pub struct StreamableHttpServer {
    listener: mio::net::TcpListener,
    poll: mio::Poll,
    shutdown: HttpShutdown,
    peer: Arc<HttpPeer>,
}

struct HttpPeer {
    server: Arc<McpServer>,
    authority: String,
    token: String,
    sessions: Mutex<BTreeMap<String, HttpSession>>,
}

impl StreamableHttpServer {
    pub fn bind(server: Arc<McpServer>, address: SocketAddr) -> McpResult<Self> {
        server.tools().policy().read()?.ensure_active()?;
        if address.ip() != Ipv4Addr::LOCALHOST {
            return Err(McpError::InvalidParams(
                "MCP HTTP may bind only to 127.0.0.1".into(),
            ));
        }
        let token = random_hex()?;
        let listener = TcpListener::bind(address)?;
        let authority = listener.local_addr()?.to_string();
        listener.set_nonblocking(true)?;
        let mut listener = mio::net::TcpListener::from_std(listener);
        let poll = mio::Poll::new()?;
        poll.registry()
            .register(&mut listener, mio::Token(0), mio::Interest::READABLE)?;
        let shutdown = HttpShutdown(Arc::new(HttpStop {
            stopped: AtomicBool::new(false),
            wake: mio::Waker::new(poll.registry(), mio::Token(1))?,
        }));
        Ok(Self {
            listener,
            poll,
            shutdown,
            peer: Arc::new(HttpPeer {
                server,
                authority,
                token,
                sessions: Mutex::new(BTreeMap::new()),
            }),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    pub fn endpoint(&self) -> String {
        format!("http://{}/mcp", self.peer.authority)
    }

    /// Host-only secret: display locally, never log or return it through MCP.
    pub fn bearer_token(&self) -> &str {
        &self.peer.token
    }

    pub fn shutdown_handle(&self) -> HttpShutdown {
        self.shutdown.clone()
    }

    pub fn run(mut self) -> McpResult<()> {
        let mut workers: Vec<thread::JoinHandle<McpResult<()>>> = Vec::new();
        let result = self.accept_connections(&mut workers);
        self.shutdown.0.stopped.store(true, Ordering::Release);
        let mut joined = Ok(());
        for worker in workers {
            let outcome = join_peer(worker);
            if joined.is_ok() {
                joined = outcome;
            }
        }
        result.and(joined)
    }

    fn accept_connections(
        &mut self,
        workers: &mut Vec<thread::JoinHandle<McpResult<()>>>,
    ) -> McpResult<()> {
        let mut events = mio::Events::with_capacity(2);
        while !self.shutdown.0.stopped.load(Ordering::Acquire) {
            let approvals = self.peer.server.tools().approval_hub();
            approvals.expire()?;
            let timeout = approvals
                .next_deadline()?
                .map(|at| at.saturating_duration_since(Instant::now()));
            self.poll.poll(&mut events, timeout)?;
            for event in &events {
                if event.token() != mio::Token(0) {
                    continue;
                }
                while !self.shutdown.0.stopped.load(Ordering::Acquire) {
                    let stream = match self.listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(error) => return Err(error.into()),
                    };
                    let stream: TcpStream = stream.into();
                    stream.set_nonblocking(false)?;
                    while let Some(i) = workers.iter().position(thread::JoinHandle::is_finished) {
                        join_peer(workers.swap_remove(i))?;
                    }
                    if workers.len() == 4 {
                        // Bound both worker count and open requests. A client may reconnect.
                        drop(stream);
                        continue;
                    }
                    let peer = self.peer.clone();
                    let shutdown = self.shutdown.clone();
                    workers.push(
                        thread::Builder::new()
                            .name("regis-mcp-request".into())
                            .spawn(move || {
                                let result = peer.serve(stream, &shutdown);
                                if result.is_err() {
                                    let _ = shutdown.stop();
                                }
                                result
                            })?,
                    );
                }
            }
        }
        Ok(())
    }
}

fn join_peer(worker: thread::JoinHandle<McpResult<()>>) -> McpResult<()> {
    worker
        .join()
        .map_err(|_| McpError::Internal("HTTP request worker panicked".into()))?
}

// A timeout per individual socket call does not bound an entire request.
// Check the same absolute deadline and the host's stop flag on all retries.
struct RequestIo<'a> {
    stream: TcpStream,
    deadline: Instant,
    stopped: &'a AtomicBool,
}

fn time_left(deadline: Instant, stopped: &AtomicBool) -> io::Result<Duration> {
    if stopped.load(Ordering::Acquire) {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(remaining.min(Duration::from_millis(150)))
}

impl Read for RequestIo<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.stream
                .set_read_timeout(Some(time_left(self.deadline, self.stopped)?))?;
            match self.stream.read(buf) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}
impl Write for RequestIo<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            self.stream
                .set_write_timeout(Some(time_left(self.deadline, self.stopped)?))?;
            match self.stream.write(buf) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl HttpPeer {
    fn serve(&self, stream: TcpStream, shutdown: &HttpShutdown) -> McpResult<()> {
        let result = self.handle_connection(RequestIo {
            stream,
            deadline: Instant::now() + Duration::from_secs(5),
            stopped: &shutdown.0.stopped,
        });
        match result {
            Err(McpError::Io(_)) if shutdown.0.stopped.load(Ordering::Acquire) => Ok(()),
            Err(McpError::Io(_)) => self.server.tools().audit().append(&McpAuditEntry::new(
                "http",
                "connection",
                AuditStatus::Error,
            )),
            other => other,
        }
    }

    fn handle_connection(&self, mut stream: RequestIo<'_>) -> McpResult<()> {
        let request = match read_request(&mut stream) {
            Ok(request) => request,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                self.server.tools().audit().append(&McpAuditEntry::new(
                    "http",
                    "invalid_http",
                    AuditStatus::Rejected,
                ))?;
                return respond(
                    &mut stream,
                    Status::BadRequest,
                    &[],
                    b"Invalid or incomplete HTTP request",
                );
            }
            Err(error) => return Err(error.into()),
        };
        time_left(stream.deadline, stream.stopped)?;
        let result = self.dispatch_http(request)?;
        let mut entry = McpAuditEntry::new(
            "http",
            "request",
            if (result.status as u16) < 400 {
                AuditStatus::Completed
            } else {
                AuditStatus::Rejected
            },
        );
        entry.admin_mcp_active = self.server.tools().boundary_state()?.admin_mcp_active;
        self.server.tools().audit().append(&entry)?;
        respond(
            &mut stream,
            result.status,
            &result
                .headers
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>(),
            &result.body,
        )
    }

    fn dispatch_http(&self, request: HttpRequest) -> McpResult<HttpResponse> {
        let header = |name: &str| request.headers.get(name).map(String::as_str);
        if header("host") != Some(self.authority.as_str())
            || header("origin").is_some_and(|origin| origin != format!("http://{}", self.authority))
        {
            return Ok(HttpResponse::error(
                Status::Forbidden,
                "Host or Origin is not this server",
            ));
        }
        if !header("authorization").is_some_and(|auth| {
            auth.strip_prefix("Bearer ")
                .is_some_and(|token| constant_time_equal(token.as_bytes(), self.token.as_bytes()))
        }) {
            return Ok(
                HttpResponse::error(Status::Unauthorized, "Bearer authentication required")
                    .with_header("WWW-Authenticate", "Bearer"),
            );
        }
        if !self.server.tools().boundary_state()?.enabled {
            self.sessions.lock().map_err(lock_error)?.clear();
            return Ok(HttpResponse::error(
                Status::Forbidden,
                "MCP is disabled by the host security boundary",
            ));
        }
        if request.target != "/mcp" {
            return Ok(HttpResponse::error(Status::NotFound, "Unknown endpoint"));
        }
        if request.method == "GET" {
            return Ok(HttpResponse::error(
                Status::MethodNotAllowed,
                "This Streamable HTTP server uses JSON responses, not server streams",
            )
            .with_header("Allow", "POST, DELETE"));
        }
        if request.method != "POST" && request.method != "DELETE" {
            return Ok(
                HttpResponse::error(Status::MethodNotAllowed, "Use POST or DELETE")
                    .with_header("Allow", "POST, DELETE"),
            );
        }
        let mut sessions = self.sessions.lock().map_err(lock_error)?;
        sessions.retain(|_, session| session.last_used.elapsed() < SESSION_IDLE_TIMEOUT);
        if request.method == "DELETE" {
            if !request.body.is_empty() {
                return Ok(HttpResponse::error(
                    Status::BadRequest,
                    "DELETE must not have a body",
                ));
            }
            if header("mcp-protocol-version") != Some(PROTOCOL_VERSION) {
                return Ok(HttpResponse::error(
                    Status::BadRequest,
                    "Unsupported or missing MCP-Protocol-Version",
                ));
            }
            let Some(id) = header("mcp-session-id") else {
                return Ok(HttpResponse::error(
                    Status::BadRequest,
                    "Mcp-Session-Id required",
                ));
            };
            return Ok(if sessions.remove(id).is_some() {
                HttpResponse::empty(Status::NoContent)
            } else {
                HttpResponse::error(Status::NotFound, "Unknown session")
            });
        }
        if !header("content-type").is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        }) {
            return Ok(HttpResponse::error(
                Status::UnsupportedMediaType,
                "Use Content-Type: application/json",
            ));
        }
        if !header("accept").is_some_and(|value| {
            accepts(value, "application/json") && accepts(value, "text/event-stream")
        }) {
            return Ok(HttpResponse::error(
                Status::NotAcceptable,
                "Accept must include application/json and text/event-stream",
            ));
        }
        let body: Value = match serde_json::from_slice(&request.body) {
            Ok(body) => body,
            Err(_) => {
                drop(sessions);
                let reply = self.server.handle_bytes(&request.body)?;
                return HttpResponse::json(Status::BadRequest, &reply);
            }
        };
        let initializing = body.get("method").and_then(Value::as_str) == Some("initialize");
        if initializing {
            if header("mcp-session-id").is_some() {
                return Ok(HttpResponse::error(
                    Status::BadRequest,
                    "Initialize must not supply a session ID",
                ));
            }
            if sessions.len() == MAX_SESSIONS {
                return Ok(HttpResponse::error(
                    Status::TooManyRequests,
                    "Session limit reached",
                ));
            }
            if header("mcp-protocol-version").is_some_and(|version| version != PROTOCOL_VERSION) {
                return Ok(HttpResponse::error(
                    Status::BadRequest,
                    "Unsupported protocol version",
                ));
            }
            let server = Arc::new(self.server.new_session());
            let reply = server.handle_value(body)?;
            let successful = reply.as_ref().is_some_and(|r| r.get("result").is_some());
            let mut response = HttpResponse::json(Status::Ok, &reply)?;
            if successful {
                let id = random_hex()?;
                sessions.insert(
                    id.clone(),
                    HttpSession {
                        server,
                        last_used: Instant::now(),
                    },
                );
                response = response.with_header("Mcp-Session-Id", &id);
            } else if reply.is_none() {
                response = HttpResponse::empty(Status::Accepted);
            }
            return Ok(response);
        }
        if header("mcp-protocol-version") != Some(PROTOCOL_VERSION) {
            return Ok(HttpResponse::error(
                Status::BadRequest,
                "Unsupported or missing MCP-Protocol-Version",
            ));
        }
        let Some(id) = header("mcp-session-id") else {
            return Ok(HttpResponse::error(
                Status::BadRequest,
                "Mcp-Session-Id required",
            ));
        };
        let Some(session) = sessions.get_mut(id) else {
            return Ok(HttpResponse::error(Status::NotFound, "Unknown session"));
        };
        session.last_used = Instant::now();
        let server = session.server.clone();
        drop(sessions);
        Ok(match server.handle_value(body)? {
            Some(reply) => HttpResponse::json(Status::Ok, &reply)?,
            None => HttpResponse::empty(Status::Accepted),
        })
    }
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

fn accepts(header: &str, expected: &str) -> bool {
    header.split(',').any(|part| {
        let mut fields = part.trim().split(';');
        fields
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(expected))
            && fields.all(|param| {
                let Some((name, value)) = param.trim().split_once('=') else {
                    return false;
                };
                name.trim() != "q"
                    || value
                        .trim()
                        .parse::<f32>()
                        .is_ok_and(|q| q > 0.0 && q <= 1.0)
            })
    })
}

struct HttpRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_request(stream: impl Read) -> io::Result<HttpRequest> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP framing");
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    let mut total = 0;
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take((MAX_HEADERS - total + 1) as u64)
            .read_until(b'\n', &mut line)?;
        total += read;
        if read == 0 || total > MAX_HEADERS || !line.ends_with(b"\r\n") {
            return Err(invalid());
        }
        if line == b"\r\n" {
            break;
        }
        line.truncate(line.len() - 2);
        lines.push(String::from_utf8(line).map_err(|_| invalid())?);
    }
    let first = lines.first().ok_or_else(invalid)?;
    let parts: Vec<_> = first.split(' ').collect();
    if parts.len() != 3 || parts[2] != "HTTP/1.1" || parts[0].is_empty() {
        return Err(invalid());
    }
    let mut headers = BTreeMap::new();
    for line in &lines[1..] {
        let (name, value) = line.split_once(':').ok_or_else(invalid)?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.bytes().any(|b| b < 32 && b != b'\t' || b == 127)
            || headers
                .insert(name.to_ascii_lowercase(), value.trim().to_owned())
                .is_some()
        {
            return Err(invalid());
        }
    }
    if headers.contains_key("transfer-encoding") {
        return Err(invalid());
    }
    let length = match headers.get("content-length") {
        Some(length) if !length.is_empty() && length.bytes().all(|b| b.is_ascii_digit()) => {
            length.parse::<usize>().map_err(|_| invalid())?
        }
        Some(_) => return Err(invalid()),
        None if parts[0] == "POST" => return Err(invalid()),
        None => 0,
    };
    if length > MAX_MESSAGE_BYTES {
        return Err(invalid());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(HttpRequest {
        method: parts[0].into(),
        target: parts[1].into(),
        headers,
        body,
    })
}

#[derive(Clone, Copy)]
#[repr(u16)]
enum Status {
    Ok = 200,
    Accepted = 202,
    NoContent = 204,
    BadRequest = 400,
    Unauthorized = 401,
    Forbidden = 403,
    NotFound = 404,
    MethodNotAllowed = 405,
    NotAcceptable = 406,
    UnsupportedMediaType = 415,
    TooManyRequests = 429,
}

struct HttpResponse {
    status: Status,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}
impl HttpResponse {
    fn empty(status: Status) -> Self {
        Self {
            status,
            headers: vec![],
            body: vec![],
        }
    }
    fn error(status: Status, message: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())],
            body: message.as_bytes().to_vec(),
        }
    }
    fn json(status: Status, value: &impl serde::Serialize) -> McpResult<Self> {
        Ok(Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: serde_json::to_vec(value)?,
        })
    }
    fn with_header(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }
}

fn respond(
    stream: &mut impl Write,
    status: Status,
    headers: &[(&str, &str)],
    body: &[u8],
) -> McpResult<()> {
    let reason = match status {
        Status::Ok => "OK",
        Status::Accepted => "Accepted",
        Status::NoContent => "No Content",
        Status::BadRequest => "Bad Request",
        Status::Unauthorized => "Unauthorized",
        Status::Forbidden => "Forbidden",
        Status::NotFound => "Not Found",
        Status::MethodNotAllowed => "Method Not Allowed",
        Status::NotAcceptable => "Not Acceptable",
        Status::UnsupportedMediaType => "Unsupported Media Type",
        Status::TooManyRequests => "Too Many Requests",
    };
    let status = status as u16;
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
        body.len()
    )?;
    for (key, value) in headers {
        write!(stream, "{key}: {value}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_deadline_and_stop_are_absolute_without_network() {
        let stopped = AtomicBool::new(false);
        assert_eq!(
            time_left(Instant::now(), &stopped).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        let later = Instant::now() + Duration::from_secs(5);
        assert!(time_left(later, &stopped).unwrap() <= Duration::from_millis(150));
        stopped.store(true, Ordering::Release);
        assert_eq!(
            time_left(later, &stopped).unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        let request =
            read_request(b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}".as_slice()).unwrap();
        assert_eq!(request.body, b"{}");
    }

    struct FailingJson;
    impl serde::Serialize for FailingJson {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("injected serialization failure"))
        }
    }

    #[test]
    fn http_json_serialization_errors_propagate() {
        assert!(matches!(
            HttpResponse::json(Status::Ok, &FailingJson),
            Err(McpError::Json(_))
        ));
    }
}
