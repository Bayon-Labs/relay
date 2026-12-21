//! Facebook adapter for the vidpipe core's [`vidpipe_core::Publisher`] port,
//! following ADR-0001: the Owner's own developer app in Development mode, a
//! login in the system browser that returns to a [`LoopbackRedirect`], and
//! Graph API calls for the token exchanges and the Page list.

mod graph;
mod loopback;
mod setup;

pub use graph::{GRAPH_API_VERSION, GraphPublisher, PERMISSIONS};
pub use loopback::{LoopbackCancel, LoopbackError, LoopbackRedirect};
pub use setup::{REDIRECT_PORT, REDIRECT_URI, setup_steps};
