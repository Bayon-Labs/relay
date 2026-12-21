//! Whether TikTok can be reached, for Jobs waiting on the connection after a
//! fetch found it down.

use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::Duration;

const HOST: &str = "www.tiktok.com:443";
const TIMEOUT: Duration = Duration::from_secs(5);

/// Whether TikTok's address resolves and accepts a connection. Blocks for
/// up to a few seconds, so call it from a background task.
pub fn is_online() -> bool {
    let Ok(addresses) = HOST.to_socket_addrs() else {
        return false;
    };
    addresses
        .into_iter()
        .any(|address| TcpStream::connect_timeout(&address, TIMEOUT).is_ok())
}
