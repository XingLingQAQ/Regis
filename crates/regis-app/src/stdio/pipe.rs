use crate::{AppError, AppResult, platform::wide, wake::Wake};
use regis_mcp::McpServer;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GetLastError, INVALID_HANDLE_VALUE,
        LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    },
    System::{
        IO::{GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
            GetNamedPipeServerSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateEventW, GetCurrentProcessId, INFINITE, SetEvent, WaitForMultipleObjects,
            WaitForSingleObject,
        },
    },
};

fn session_id() -> io::Result<u32> {
    let mut id = 0;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(id)
}
#[cfg(not(test))]
fn name() -> AppResult<Vec<u16>> {
    Ok(wide(OsStr::new(&format!(
        r"\\.\pipe\Regis-{}-{}",
        crate::platform::current_sid()?,
        session_id()?
    ))))
}
// Unit tests must never bind or open the installed application's endpoint.
#[cfg(test)]
pub(crate) fn name() -> AppResult<Vec<u16>> {
    use std::hash::{BuildHasher, RandomState};
    thread_local! {
        static NONCE: u64 = RandomState::new().hash_one(std::process::id());
    }
    Ok(wide(OsStr::new(&format!(
        r"\\.\pipe\Regis-LocalTest-{}-{:016x}",
        std::process::id(),
        NONCE.with(|id| *id),
    ))))
}

fn line(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    let count = reader.take(1_048_577).read_until(b'\n', &mut bytes)?;
    if count == 0 {
        return Ok(None);
    }
    if bytes.len() > 1_048_576 || bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MCP message exceeds 1 MiB or has no newline",
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn forward(output: &mut impl Write) -> AppResult<bool> {
    let handle = unsafe {
        CreateFileW(
            name()?.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = unsafe { GetLastError() };
        if error == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        return Err(io::Error::from_raw_os_error(error as i32).into());
    }
    let mut pipe = unsafe { File::from_raw_handle(handle) };
    let mut server_session = 0;
    if unsafe { GetNamedPipeServerSessionId(handle, &mut server_session) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if server_session != session_id()? {
        return Err(AppError::Operation(
            "MCP server is in a different Windows session".into(),
        ));
    }
    let mut reader = BufReader::new(pipe.try_clone()?);
    let mut input = io::stdin().lock();
    while let Some(request) = line(&mut input)? {
        pipe.write_all(request.as_bytes())?;
        pipe.flush()?;
        let mut response = String::new();
        reader.read_line(&mut response)?;
        if !response.ends_with('\n') {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "GUI pipe closed").into());
        }
        let response: Option<serde_json::Value> = serde_json::from_str(&response)?;
        if let Some(response) = response {
            serde_json::to_writer(&mut *output, &response)?;
            writeln!(output)?;
            output.flush()?;
        }
    }
    Ok(true)
}

fn event() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
enum OperationStart {
    Submitted(i32),
    AlreadyConnected,
}

#[derive(Clone)]
struct PipeIo {
    pipe: Arc<OwnedHandle>,
    stop: Arc<OwnedHandle>,
}
// Interrupted is automatically retried by both read_until and write_all.
fn stop_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "MCP pipe stopped")
}

fn peer_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::WriteZero
    ) || matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA | ERROR_BROKEN_PIPE)
    )
}

fn cancellation_result(stopping: bool, error: io::Error, cleanup: io::Result<()>) -> io::Error {
    match cleanup {
        Ok(()) => error,
        // The peer can close just before our cancellation. The operation has
        // already completed; only normalize this during an explicit shutdown.
        Err(cleanup) if stopping && peer_closed(&cleanup) => error,
        Err(cleanup) => io::Error::other(format!("{error}; cancellation: {cleanup}")),
    }
}

impl PipeIo {
    fn disconnect(&self) -> io::Result<()> {
        if unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) } == 0 {
            let error = io::Error::last_os_error();
            if !peer_closed(&error) {
                return Err(error);
            }
        }
        Ok(())
    }

    fn stopped(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.stop.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
    fn operation(
        &self,
        start: impl FnOnce(*mut OVERLAPPED) -> OperationStart,
    ) -> io::Result<usize> {
        if self.stopped()? {
            return Err(stop_error());
        }
        let ready = event()?;
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = ready.as_raw_handle();
        let OperationStart::Submitted(started) = start(&mut overlapped) else {
            return Ok(0);
        };
        if started == 0 {
            let error = unsafe { GetLastError() };
            if error == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            if error != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
        }
        let handles = [self.stop.as_raw_handle(), ready.as_raw_handle()];
        let signaled = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        let mut transferred = 0;
        if signaled != WAIT_OBJECT_0 + 1 {
            let error = if signaled == WAIT_OBJECT_0 {
                stop_error()
            } else {
                io::Error::last_os_error()
            };
            return Err(cancellation_result(
                signaled == WAIT_OBJECT_0,
                error,
                crate::platform::io::cancel(&self.pipe, &overlapped),
            ));
        }
        if unsafe {
            GetOverlappedResult(self.pipe.as_raw_handle(), &overlapped, &mut transferred, 0)
        } == 0
        {
            let error = unsafe { GetLastError() };
            if error == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(transferred as usize)
    }
    fn connect(&self) -> io::Result<()> {
        self.operation(|overlapped| {
            let connected = unsafe { ConnectNamedPipe(self.pipe.as_raw_handle(), overlapped) };
            if connected == 0 && unsafe { GetLastError() } == ERROR_PIPE_CONNECTED {
                OperationStart::AlreadyConnected
            } else {
                OperationStart::Submitted(connected)
            }
        })
        .map(|_| ())
    }
}
impl Read for PipeIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = buffer.len().min(u32::MAX as usize) as u32;
        self.operation(|overlapped| {
            OperationStart::Submitted(unsafe {
                ReadFile(
                    self.pipe.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    count,
                    ptr::null_mut(),
                    overlapped,
                )
            })
        })
    }
}
impl Write for PipeIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let count = buffer.len().min(u32::MAX as usize) as u32;
        self.operation(|overlapped| {
            OperationStart::Submitted(unsafe {
                WriteFile(
                    self.pipe.as_raw_handle(),
                    buffer.as_ptr(),
                    count,
                    ptr::null_mut(),
                    overlapped,
                )
            })
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub struct PipeService {
    stop: Arc<OwnedHandle>,
    finished: Arc<AtomicBool>,
    worker: Option<JoinHandle<AppResult<()>>>,
}
impl PipeService {
    pub fn start(server: Arc<McpServer>, wake: Wake) -> AppResult<Self> {
        let session = session_id()?;
        let name = name()?;
        let sid = crate::platform::current_sid()?;
        let sddl = wide(OsStr::new(&format!("D:P(A;;GA;;;{sid})")));
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let security = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                &security,
            )
        };
        let pipe = if raw == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
        };
        if !unsafe { LocalFree(descriptor) }.is_null() {
            let cleanup = io::Error::last_os_error();
            return Err(match pipe {
                Ok(_) => cleanup.into(),
                Err(error) => AppError::Operation(format!("{error}; LocalFree: {cleanup}")),
            });
        }
        let pipe = pipe?;
        let stop = Arc::new(event()?);
        let pipe = PipeIo {
            pipe: Arc::new(pipe),
            stop: stop.clone(),
        };
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = finished.clone();
        let worker = std::thread::Builder::new().name("regis-mcp-pipe".into()).spawn(move || {
            let serve = || -> AppResult<()> {
                loop {
                    if let Err(error) = pipe.connect() {
                        if !peer_closed(&error) { return Err(error.into()); }
                        pipe.disconnect()?;
                        continue;
                    }
                    let mut client_session = 0;
                    if unsafe { GetNamedPipeClientSessionId(pipe.pipe.as_raw_handle(), &mut client_session) } == 0 {
                        let error = io::Error::last_os_error();
                        if !peer_closed(&error) { return Err(error.into()); }
                        pipe.disconnect()?;
                        continue;
                    }
                    if client_session != session {
                        pipe.disconnect()?;
                        continue;
                    }
                    #[cfg(test)]
                    {
                        use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
                        let mut pid = 0;
                        let ok = unsafe { GetNamedPipeClientProcessId(pipe.pipe.as_raw_handle(), &mut pid) };
                        if ok == 0 || pid != std::process::id() {
                            pipe.disconnect()?;
                            continue;
                        }
                    }
                    let mut reader = BufReader::new(pipe.clone());
                    let mut writer = pipe.clone();
                    let session_server = server.new_session();
                    let result = (|| -> AppResult<()> {
                        while let Some(request) = line(&mut reader)? {
                            let response = session_server.handle_json(&request)?;
                            wake.wake()?;
                            let mut bytes = serde_json::to_vec(&response)?;
                            bytes.push(b'\n');
                            writer.write_all(&bytes)?;
                        }
                        Ok(())
                    })();
                    pipe.disconnect()?;
                    match result {
                        Err(AppError::Io(error)) if peer_closed(&error) => continue,
                        Err(AppError::Io(error)) if matches!(error.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => {
                            server.tools().audit().append(&regis_mcp::McpAuditEntry::new(
                                "stdio", "invalid_pipe_message", regis_mcp::AuditStatus::Rejected,
                            ))?;
                        }
                        other => other?,
                    }
                }
            };
            let result = serve();
            // A wake may be consumed before JoinHandle::is_finished becomes true.
            // Publish completion first so a quiet GUI still reaps and retries.
            worker_finished.store(true, Ordering::Release);
            wake.wake()?;
            if matches!(&result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::ConnectionAborted) && pipe.stopped()? { Ok(()) }
            else { result }
        })?;
        Ok(Self {
            stop,
            finished,
            worker: Some(worker),
        })
    }
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
            || self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn stop(&mut self) -> AppResult<()> {
        if unsafe { SetEvent(self.stop.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| AppError::Operation("MCP pipe worker panicked".into()))??;
        }
        Ok(())
    }
}
impl Drop for PipeService {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            eprintln!("Pipe shutdown: {e}");
        }
    }
}

#[cfg(test)]
mod stop_tests {
    use super::*;

    #[test]
    fn concurrent_peer_close_is_normal_only_during_stop() {
        let closed = || Err(io::Error::from_raw_os_error(ERROR_BROKEN_PIPE as i32));
        assert_eq!(
            cancellation_result(true, stop_error(), closed()).kind(),
            io::ErrorKind::ConnectionAborted,
        );
        assert_eq!(
            cancellation_result(false, stop_error(), closed()).kind(),
            io::ErrorKind::Other,
        );
        assert_eq!(
            cancellation_result(
                true,
                stop_error(),
                Err(io::ErrorKind::PermissionDenied.into())
            )
            .kind(),
            io::ErrorKind::Other,
        );
    }

    struct Stopped(usize);
    impl Read for Stopped {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            assert_eq!(self.0, 1, "cancel must not retry");
            Err(stop_error())
        }
    }
    impl Write for Stopped {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            self.read(&mut [])
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn stop_interrupts_partial_line_and_response_exactly_once() {
        let mut reader = BufReader::new(io::Cursor::new(b"{").chain(Stopped(0)));
        assert_eq!(
            line(&mut reader).unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(
            Stopped(0).write_all(b"response").unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert!(!peer_closed(&stop_error()));
        assert!(peer_closed(&io::ErrorKind::WriteZero.into()));
        assert!(peer_closed(&io::Error::from_raw_os_error(
            ERROR_PIPE_NOT_CONNECTED as i32
        )));
    }
}
