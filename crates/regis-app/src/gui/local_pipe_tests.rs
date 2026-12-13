//! Opt-in tests: a process-private, remote-rejected Win32 pipe, no TCP,
//! no system registry backend, no native window and no external clients.
use super::*;
use crate::{
    backend::BackendRouter,
    controller::ControllerOptions,
    stdio::pipe::{self, PipeService},
    wake::Wake,
};
use regis_backend::MemoryBackend;
use regis_core::{CanonicalRoot, RegPath};
use regis_d2d::anim::{AnimFrame, FrameScheduler};
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::PathBuf,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING},
    System::Pipes::GetNamedPipeServerProcessId,
};

const PING: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n";

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let path = self.0.canonicalize().unwrap();
        assert_eq!(path.parent(), Some(root.as_path()));
        assert_eq!(path.file_name(), self.0.file_name());
        assert!(!self.0.is_symlink());
        std::fs::remove_dir_all(path).unwrap();
    }
}

fn with_host(test: impl FnOnce(&mut RegisAppHost<'_>) + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    let run = std::thread::spawn(move || {
        let path = std::env::temp_dir().join(format!(
            "regis-local-pipe-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let sid = "S-1-5-21-111-222-333-1001";
        let memory = Arc::new(MemoryBackend::new());
        memory.mount_root(CanonicalRoot::Hku(sid.into())).unwrap();
        let router = Arc::new(BackendRouter::new(memory));
        let options = ControllerOptions {
            directory: scratch.0.clone(),
            initial: GuiOptions {
                path: Some(RegPath::parse("HKCU").unwrap()),
                ..Default::default()
            },
            sid: sid.into(),
            start_http: false,
            windows_watch: false,
            auto_index: false,
            ..Default::default()
        };
        let (controller, state) = AppController::new(&router, options).unwrap();
        let mut host = RegisAppHost::new(controller, RegisView::new(state));
        assert!(host.view.state.mcp_enabled);
        assert!(!host.view.state.mcp_connected);
        host.connected = true;
        test(&mut host);
        if host.connected {
            host.on_event(InputEvent::Close);
        }
        assert!(host.exit_error.lock().unwrap().is_none());
        drop(host);
        drop(scratch);
        let _ = tx.send(());
    });
    if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_secs(10)) {
        panic!("local pipe did not finish in time");
    }
    run.join().unwrap();
}

fn client() -> File {
    let name = pipe::name().unwrap();
    let start = Instant::now();
    loop {
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            let file = unsafe { File::from_raw_handle(handle) };
            let mut pid = 0;
            assert_ne!(
                unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) },
                0
            );
            assert_eq!(pid, std::process::id());
            return file;
        }
        let error = std::io::Error::last_os_error();
        assert!(
            error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                && start.elapsed() < Duration::from_secs(3),
            "private pipe not available: {error}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ping(file: &mut File) {
    file.write_all(PING).unwrap();
    let mut reply = String::new();
    BufReader::new(file).read_line(&mut reply).unwrap();
    let response: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(response["id"], 7);
    assert!(response["result"].is_object(), "{response}");
}

#[test]
#[ignore = "private local Win32 pipe only"]
fn gui_close_finishes_with_idle_or_pending_client() {
    for partial in [false, true] {
        with_host(move |host| {
            host.pump(true);
            assert!(host.view.state.mcp_pipe_running);
            let mut file = client();
            ping(&mut file);
            if partial {
                file.write_all(&PING[..PING.len() / 2]).unwrap();
            }
            std::thread::sleep(Duration::from_millis(30));
            let start = Instant::now();
            host.on_event(InputEvent::Close);
            eprintln!("close partial={partial}: {:?}", start.elapsed());
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(!host.view.state.mcp_pipe_running);
            assert!(host.pipe.is_none() && host.audit_wake.is_none());
            drop(file);
        });
    }
}

#[test]
#[ignore = "private local Win32 pipe only"]
fn peer_closing_before_reply_keeps_next_session_available() {
    with_host(|host| {
        let wake = Wake::default();
        let armed = Arc::new(AtomicBool::new(false));
        let flag = armed.clone();
        let (called, ready) = mpsc::channel();
        let (resume, go) = mpsc::channel();
        let go = Mutex::new(go);
        wake.connect(move || {
            if flag.swap(false, Ordering::AcqRel) {
                called.send(()).unwrap();
                go.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            Ok(())
        })
        .unwrap();
        let mut service = PipeService::start(host.controller.mcp_server(), wake).unwrap();
        let mut file = client();
        armed.store(true, Ordering::Release);
        file.write_all(PING).unwrap();
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(file);
        resume.send(()).unwrap();
        let mut next = client();
        ping(&mut next);
        assert!(!service.is_finished());
        service.stop().unwrap();
    });
}

#[test]
#[ignore = "private local Win32 pipe only"]
fn quiet_host_retries_after_its_own_pipe_is_released() {
    with_host(|host| {
        let mut first = PipeService::start(host.controller.mcp_server(), Wake::default()).unwrap();
        host.pump(true);
        assert!(host.pipe.is_none());
        assert!(!host.view.state.mcp_pipe_running);
        assert!(host.pipe_retry_after.is_some());
        let frame = AnimFrame {
            elapsed: Duration::from_secs(5),
            delta: Duration::ZERO,
            animations_enabled: false,
        };
        let scheduler = FrameScheduler::new(Duration::from_millis(16));
        let deadline = scheduler
            .deadline(frame.elapsed, host.frame_request(frame))
            .unwrap();
        assert!(deadline <= frame.elapsed + Duration::from_secs(3));
        first.stop().unwrap();
        host.on_frame(frame);
        assert!(host.pipe.is_none(), "unexpected immediate retry");
        host.pipe_retry_after = Some(Instant::now());
        host.on_frame(frame);
        assert!(host.view.state.mcp_pipe_running);
        assert!(host.pipe_retry_after.is_none());
        ping(&mut client());
    });
}

#[test]
#[ignore = "private local Win32 pipe only"]
fn expert_boundary_stops_pipe_and_return_does_not_opt_in() {
    with_host(|host| {
        host.pump(true);
        let mut file = client();
        ping(&mut file);
        // Exercise the real boundary transition without initializing a native reader.
        host.view.state.pro_mode = true;
        host.controller
            .sync_expert_boundary(&mut host.view.state)
            .unwrap();
        host.pump(true);
        assert!(!host.view.state.mcp_enabled);
        assert!(!host.view.state.mcp_pipe_running);
        assert!(host.pipe.is_none() && host.audit_wake.is_none());
        drop(file);
        host.controller
            .dispatch(&mut host.view.state, regis_d2d::ui::UiCommand::TogglePro);
        host.pump(true);
        assert!(!host.view.state.pro_mode);
        assert!(!host.view.state.mcp_enabled);
        assert!(!host.view.state.mcp_pipe_running);
        assert!(!host.view.state.mcp_connected);
        assert!(host.pipe_retry_after.is_none());
        let state = host
            .controller
            .mcp_server()
            .tools()
            .boundary_state()
            .unwrap();
        assert!(!state.enabled && !state.admin_mcp_active);
    });
}
