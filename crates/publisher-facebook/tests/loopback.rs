//! The loopback redirect: the browser comes back to it after the Facebook
//! login, and it hands the redirect URL to the core.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use vidpipe_publisher_facebook::{LoopbackError, LoopbackRedirect, REDIRECT_PORT, REDIRECT_URI};

/// What a browser does: one GET, then read the whole response.
fn browser_get(address: &str, target: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: test\r\nAccept: text/html\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn the_production_redirect_uri_is_a_fixed_localhost_address() {
    assert_eq!(REDIRECT_PORT, 47863);
    assert_eq!(REDIRECT_URI, "http://localhost:47863/facebook/callback");
}

#[test]
fn the_browser_coming_back_hands_over_the_full_redirect_url() {
    let redirect = LoopbackRedirect::bind(0).unwrap();
    let port = redirect.port();
    assert_eq!(
        redirect.redirect_uri(),
        format!("http://localhost:{port}/facebook/callback")
    );
    let waiting = thread::spawn(move || redirect.wait(Duration::from_secs(10)));

    // Browsers also ask for a favicon; that's not the redirect.
    let favicon = browser_get(&format!("127.0.0.1:{port}"), "/favicon.ico");
    let page = browser_get(
        &format!("127.0.0.1:{port}"),
        "/facebook/callback?code=AQD%2Fcode&state=abc123",
    );

    assert!(favicon.starts_with("HTTP/1.1 404"), "{favicon}");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("go back to vidpipe"), "{page}");
    assert_eq!(
        waiting.join().unwrap().unwrap(),
        format!("http://localhost:{port}/facebook/callback?code=AQD%2Fcode&state=abc123")
    );
}

#[test]
fn the_redirect_is_also_reachable_over_ipv6_localhost() {
    if std::net::TcpListener::bind("[::1]:0").is_err() {
        eprintln!("skipped: no IPv6 loopback here");
        return;
    }
    let redirect = LoopbackRedirect::bind(0).unwrap();
    let port = redirect.port();
    let waiting = thread::spawn(move || redirect.wait(Duration::from_secs(10)));

    browser_get(
        &format!("[::1]:{port}"),
        "/facebook/callback?code=c&state=s",
    );

    assert!(
        waiting
            .join()
            .unwrap()
            .unwrap()
            .ends_with("?code=c&state=s")
    );
}

#[test]
fn waiting_gives_up_after_the_timeout() {
    let redirect = LoopbackRedirect::bind(0).unwrap();

    let result = redirect.wait(Duration::from_millis(200));

    assert_eq!(result, Err(LoopbackError::TimedOut));
    let failure = LoopbackError::TimedOut.failure();
    assert_eq!(failure.title, "Facebook login didn't finish");
}

#[test]
fn waiting_stops_when_cancelled() {
    let redirect = LoopbackRedirect::bind(0).unwrap();
    let cancel = redirect.cancel_handle();
    let waiting = thread::spawn(move || redirect.wait(Duration::from_secs(30)));

    thread::sleep(Duration::from_millis(100));
    cancel.cancel();

    assert_eq!(waiting.join().unwrap(), Err(LoopbackError::Cancelled));
}

#[test]
fn a_port_already_in_use_is_reported_in_plain_language() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();

    let Err(error) = LoopbackRedirect::bind(port) else {
        panic!("expected the bind to fail");
    };

    let failure = error.failure();
    assert_eq!(failure.title, "Couldn't start the Facebook login");
    assert!(
        failure.cause.contains(&port.to_string()),
        "{}",
        failure.cause
    );
    assert!(!failure.details.is_empty());
}
