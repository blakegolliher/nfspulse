//! The messages that flow from every other thread to the main thread.
//!
//! All state lives in the main thread. The probing threads own nothing but
//! their sockets, and report what happens by sending an [`Event`] over a
//! channel. That is the only communication between threads, so there are no
//! locks and no shared data.

use crate::endpoint::EndpointId;
use crate::sample::Sample;

/// One thing the main thread needs to hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A probe reached its outcome.
    Sample(Sample),
    /// Something worth telling the user happened on an endpoint, such as a
    /// lost connection.
    Note {
        /// The endpoint concerned.
        endpoint: EndpointId,
        /// A sentence for the user.
        text: String,
    },
    /// An endpoint cannot be probed at all, and the run should stop.
    Fatal {
        /// The endpoint concerned.
        endpoint: EndpointId,
        /// What is wrong and what to do about it.
        message: String,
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
