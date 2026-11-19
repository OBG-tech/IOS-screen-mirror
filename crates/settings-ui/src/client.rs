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

fn open_pipe() -> io::Result<File> {
    #[cfg(windows)]
    {
        let sid =
            win_platform::pipe::current_user_sid().map_err(|e| io::Error::other(e.to_string()))?;
        win_platform::pipe::connect(&ipc::pipe_name(&sid))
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
    /// each so the UI repaints.
    pub fn connect(
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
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
