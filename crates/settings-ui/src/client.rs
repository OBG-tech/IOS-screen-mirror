//! IPC client (§8.5): a request/response connection used synchronously from
//! the UI thread, plus a push connection read by a background thread.

use crossbeam_channel::Sender;
use ism_common::ipc::{self, Request, Response, PROTOCOL_VERSION};
use std::fs::File;
use std::io;
use std::sync::{Arc, Mutex};

pub struct Client {
    conn: Mutex<File>,
}

pub enum Event {
    Status(ism_common::status::Status),
    Disconnected,
}

/// How long to keep retrying while the main process has no free pipe
/// instance (it is starting up, or is between two `accept`s).
#[cfg(windows)]
const OPEN_RETRY: std::time::Duration = std::time::Duration::from_secs(3);

fn open_pipe() -> io::Result<File> {
    #[cfg(windows)]
    {
        const ERROR_FILE_NOT_FOUND: i32 = 2;
        const ERROR_PIPE_BUSY: i32 = 231;
        let sid =
            win_platform::pipe::current_user_sid().map_err(|e| io::Error::other(e.to_string()))?;
        let name = ipc::pipe_name(&sid);
        let deadline = std::time::Instant::now() + OPEN_RETRY;
        loop {
            match win_platform::pipe::connect(&name) {
                Err(e)
                    if matches!(
                        e.raw_os_error(),
                        Some(ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY)
                    ) && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                r => return r,
            }
        }
    }
    #[cfg(not(windows))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "named pipes are Windows-only",
        ))
    }
}

#[derive(Debug)]
pub enum ConnectError {
    Io(io::Error),
    VersionMismatch,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Io(e) => write!(f, "{e}"),
            ConnectError::VersionMismatch => f.write_str("protocol version mismatch"),
        }
    }
}

fn hello(f: &mut File) -> Result<(), ConnectError> {
    let req = Request::Hello {
        protocol_version: PROTOCOL_VERSION,
        app_version: ism_common::VERSION.into(),
    };
    ipc::write_message(f, &req).map_err(ConnectError::Io)?;
    match ipc::read_message::<_, Response>(f).map_err(ConnectError::Io)? {
        Response::HelloOk { .. } => Ok(()),
        _ => Err(ConnectError::VersionMismatch),
    }
}

impl Client {
    /// Connect both channels; pushes go to `events` and `wake` is called on
    /// each so the UI repaints. When the push connection breaks (the main
    /// process exited or crashed), `Event::Disconnected` is sent and then
    /// `on_lost` runs on the push thread.
    pub fn connect(
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
        on_lost: Box<dyn FnOnce() + Send>,
    ) -> Result<Arc<Client>, ConnectError> {
        let mut conn = open_pipe().map_err(ConnectError::Io)?;
        hello(&mut conn)?;

        let mut push = open_pipe().map_err(ConnectError::Io)?;
        hello(&mut push)?;
        ipc::write_message(&mut push, &Request::Subscribe).map_err(ConnectError::Io)?;
        std::thread::Builder::new()
            .name("ipc-push".into())
            .spawn(move || {
                loop {
                    match ipc::read_message::<_, Response>(&mut push) {
                        Ok(Response::StatusChanged { status }) => {
                            let _ = events.send(Event::Status(status));
                        }
                        Ok(_) => {}
                        Err(_) => {
                            let _ = events.send(Event::Disconnected);
                            break;
                        }
                    }
                    wake();
                }
                wake();
                on_lost();
            })
            .map_err(ConnectError::Io)?;
        Ok(Arc::new(Client {
            conn: Mutex::new(conn),
        }))
    }

    /// Send a request and wait for its reply (blocking).
    pub fn call(&self, req: Request) -> io::Result<Response> {
        let mut c = self.conn.lock().unwrap();
        ipc::write_message(&mut *c, &req)?;
        ipc::read_message(&mut *c)
    }
}
