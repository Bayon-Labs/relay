//! The local redirect the Facebook login returns to.
//!
//! The login runs in the system browser. When the Owner finishes, Facebook
//! sends the browser to `http://localhost:<port>/facebook/callback?code=…`,
//! where this tiny one-shot HTTP listener picks it up.

use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use vidpipe_core::Failure;

const CALLBACK_PATH: &str = "/facebook/callback";

/// A listener on the loopback redirect, ready before the browser opens.
pub struct LoopbackRedirect {
    port: u16,
    listeners: Vec<TcpListener>,
    cancelled: Arc<AtomicBool>,
}

/// Stops a [`LoopbackRedirect::wait`] from another thread.
#[derive(Clone)]
pub struct LoopbackCancel(Arc<AtomicBool>);

impl LoopbackCancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopbackError {
    /// Something else is listening on the port.
    PortUnavailable { port: u16, details: String },
    /// The browser didn't come back in time.
    TimedOut,
    /// [`LoopbackCancel::cancel`] was called.
    Cancelled,
    /// The listener failed.
    Io { details: String },
}

impl LoopbackError {
    /// The plain-language failure to show the Owner.
    pub fn failure(&self) -> Failure {
        match self {
            LoopbackError::PortUnavailable { port, details } => Failure {
                title: "Couldn't start the Facebook login".into(),
                cause: format!(
                    "vidpipe listens on port {port} for the browser to come back from Facebook, \
                     and another app is using that port."
                ),
                action: "Quit the other app, or restart your Mac, then try again".into(),
                details: details.clone(),
            },
            LoopbackError::TimedOut => Failure {
                title: "Facebook login didn't finish".into(),
                cause: "The browser didn't come back from Facebook in time.".into(),
                action: "Click Connect Facebook to try again".into(),
                details: "timed out waiting for the loopback redirect".into(),
            },
            LoopbackError::Cancelled => Failure {
                title: "Facebook login didn't finish".into(),
                cause: "The login was stopped before the browser came back.".into(),
                action: "Click Connect Facebook to try again".into(),
                details: "loopback redirect cancelled".into(),
            },
            LoopbackError::Io { details } => Failure {
                title: "Facebook login didn't finish".into(),
                cause: "vidpipe couldn't receive the browser's answer from Facebook.".into(),
                action: "Click Connect Facebook to try again".into(),
                details: details.clone(),
            },
        }
    }
}

impl LoopbackRedirect {
    /// Listens on `port` on both IPv4 and IPv6 localhost, since browsers may
    /// resolve `localhost` to either. Port 0 picks a free port (for tests).
    pub fn bind(port: u16) -> Result<Self, LoopbackError> {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|error| {
            LoopbackError::PortUnavailable {
                port,
                details: format!("binding 127.0.0.1:{port}: {error}"),
            }
        })?;
        let port = v4.local_addr().map_err(io_error)?.port();
        let mut listeners = vec![v4];
        // IPv6 is a bonus: a Mac without it still works through 127.0.0.1.
        if let Ok(v6) = TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
            listeners.push(v6);
        }
        for listener in &listeners {
            listener.set_nonblocking(true).map_err(io_error)?;
        }
        Ok(Self {
            port,
            listeners,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The URI to register with Facebook and pass to the login.
    pub fn redirect_uri(&self) -> String {
        format!("http://localhost:{}{CALLBACK_PATH}", self.port)
    }

    pub fn cancel_handle(&self) -> LoopbackCancel {
        LoopbackCancel(self.cancelled.clone())
    }

    /// Blocks until the browser comes back to the redirect, then returns the
    /// full redirect URL, query included. Other requests (like a favicon) get
    /// a 404 and waiting goes on.
    pub fn wait(self, timeout: Duration) -> Result<String, LoopbackError> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(LoopbackError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(LoopbackError::TimedOut);
            }
            for listener in &self.listeners {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Some(target) = answer(stream) {
                            return Ok(format!("http://localhost:{}{target}", self.port));
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(io_error(error)),
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

/// Reads one request and answers it. Returns the request target if it was
/// the callback.
fn answer(mut stream: TcpStream) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buffer[..n]),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut request_line = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (request_line.next(), request_line.next());
    let is_callback =
        method == Some("GET") && target.is_some_and(|t| t.split('?').next() == Some(CALLBACK_PATH));
    let (status, body) = if is_callback {
        (
            "200 OK",
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>vidpipe</title></head>\
             <body style=\"font-family: -apple-system, sans-serif; margin: 4em; text-align: center\">\
             <h2>Facebook login received</h2>\
             <p>You can close this tab and go back to vidpipe.</p></body></html>",
        )
    } else {
        ("404 Not Found", "Not found")
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
    is_callback.then(|| target.unwrap_or_default().to_owned())
}

fn io_error(error: io::Error) -> LoopbackError {
    LoopbackError::Io {
        details: error.to_string(),
    }
}
