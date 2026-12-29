//! The messages that flow from every other thread to the main thread.
//!
//! All state lives in the main thread. The probing threads own nothing but
//! their sockets, and report what happens by sending an [`Event`] over a
//! channel. That is the only communication between threads, so there are no
//! locks and no shared data.

use std::sync::mpsc::Sender;

use crate::endpoint::EndpointId;
use crate::sample::Sample;

/// One thing the main thread needs to hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A probe reached its outcome.
    Sample(Sample),
    /// The RPC connection to an endpoint was established or lost.
    Link {
        /// The endpoint concerned.
        endpoint: EndpointId,
        /// The new state of its connection.
        state: LinkState,
    },
    /// Something worth telling the user happened on an endpoint, such as the
    /// reason a connection was lost.
    Note {
        /// The endpoint concerned.
        endpoint: EndpointId,
        /// A sentence for the user.
        text: String,
    },
    /// A probing thread has sent every probe it was asked to send, and every
    /// one of them has reached its outcome.
    Finished {
        /// The endpoint the thread was probing.
        endpoint: EndpointId,
    },
    /// The user asked the program to stop, for example with Ctrl-C.
    Interrupted,
}

/// Whether an endpoint's RPC connection is usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// The connection is established.
    Up,
    /// There is no connection. Probes that come due are lost, and the prober
    /// keeps trying to reconnect.
    Down,
}

/// The error of [`send`]: the main thread has dropped its end of the channel.
/// That is how it tells the probing threads to stop, so a thread that sees
/// this error should simply return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiverGone;

/// Sends an event to the main thread.
///
/// # Errors
///
/// Returns [`ReceiverGone`] if the main thread is no longer listening.
pub fn send(events: &Sender<Event>, event: Event) -> Result<(), ReceiverGone> {
    events.send(event).map_err(|_| ReceiverGone)
}
