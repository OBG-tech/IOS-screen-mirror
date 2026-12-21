//! Named-pipe IPC server for the settings window (§8.5).
//!
//! One thread accepts connections; each connection gets its own thread that
//! performs the `hello` handshake and then either becomes a push-only
//! subscriber (`subscribe`) or forwards requests to the UI thread via
//! `UiEvent::Ipc` and writes back the reply.

use super::events::{EventSender, UiEvent};
use crossbeam_channel::bounded;
use ism_common::ipc::{self, ErrorCode, Request, Response, PROTOCOL_VERSION};
use ism_common::status::Status;
use parking_lot::Mutex;
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use win_platform::pipe::PipeServer;

/// Reply timeout for a forwarded request (elevated operations wait on UAC).
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Subscribers {
    list: Mutex<Vec<File>>,
    write: Mutex<()>,
}

pub struct IpcServer {
    subs: Arc<Subscribers>,
    stopping: Arc<AtomicBool>,
    name: String,
}

impl IpcServer {
    pub fn start(user_sid: &str, events: EventSender) -> win_platform::Result<IpcServer> {
        let name = ipc::pipe_name(user_sid);
        let mut server = PipeServer::new(&name, user_sid)?;
        let subs = Arc::new(Subscribers::default());
        let stopping = Arc::new(AtomicBool::new(false));
        let (s2, st2) = (subs.clone(), stopping.clone());
        std::thread::Builder::new()
            .name("ipc-accept".into())
            .spawn(move || loop {
                let conn = server.accept();
                if st2.load(Ordering::Acquire) {
                    break;
                }
                match conn {
                    Ok(f) => {
                        let (ev, subs) = (events.clone(), s2.clone());
                        let _ = std::thread::Builder::new()
                            .name("ipc-conn".into())
                            .spawn(move || serve(f, ev, subs));
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "IPC accept failed");
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            })
            .map_err(win_platform::PlatformError::Io)?;
        Ok(IpcServer {
            subs,
            stopping,
            name,
        })
    }

    /// Push a status update to every subscriber; drops dead connections.
    pub fn push_status(&self, status: &Status) {
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        let _write = self.subs.write.lock();
        let msg = Response::StatusChanged {
            status: status.clone(),
        };
        self.subs
            .list
            .lock()
            .retain_mut(|f| ipc::write_message(f, &msg).is_ok());
    }

    pub fn stop(&self) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        // Unblock the accept loop.
        let _ = win_platform::pipe::connect(&self.name);
        let _write = self.subs.write.lock();
        self.subs.list.lock().clear();
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(mut f: File, events: EventSender, subs: Arc<Subscribers>) {
    // Handshake.
    match ipc::read_message::<_, Request>(&mut f) {
        Ok(Request::Hello {
            protocol_version,
            app_version,
        }) => {
            if protocol_version != PROTOCOL_VERSION {
                tracing::warn!(protocol_version, %app_version, "IPC version mismatch");
                let _ = ipc::write_message(
                    &mut f,
                    &Response::Error {
                        code: ErrorCode::VersionMismatch,
                        message: format!("expected protocol {PROTOCOL_VERSION}"),
                    },
                );
                return;
            }
            if ipc::write_message(
                &mut f,
                &Response::HelloOk {
                    app_version: ism_common::VERSION.into(),
                },
            )
            .is_err()
            {
                return;
            }
        }
        _ => return,
    }
    loop {
        let req = match ipc::read_message::<_, Request>(&mut f) {
            Ok(r) => r,
            Err(_) => return,
        };
        match req {
            Request::Subscribe => {
                // Send the current status first via the UI thread, then hand
                // the handle to the subscriber list (push-only from now on).
                let (tx, rx) = bounded(1);
                events.send(UiEvent::Ipc {
                    req: Request::GetStatus,
                    reply: tx,
                });
                if let Ok(Response::Status { status }) = rx.recv_timeout(Duration::from_secs(5)) {
                    if ipc::write_message(&mut f, &Response::StatusChanged { status }).is_err() {
                        return;
                    }
                }
                subs.list.lock().push(f);
                return;
            }
            Request::Hello { .. } => {
                let _ = ipc::write_message(
                    &mut f,
                    &Response::Error {
                        code: ErrorCode::InvalidRequest,
                        message: "duplicate hello".into(),
                    },
                );
            }
            req => {
                let (tx, rx) = bounded(1);
                events.send(UiEvent::Ipc { req, reply: tx });
                let resp = rx.recv_timeout(REPLY_TIMEOUT).unwrap_or(Response::Error {
                    code: ErrorCode::Failed,
                    message: "no reply from main thread".into(),
                });
                if ipc::write_message(&mut f, &resp).is_err() {
                    return;
                }
            }
        }
    }
}
