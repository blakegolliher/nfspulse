//! nfspulse probes NFS servers with harmless requests and reports the latency
//! of each one.
//!
//! The crate speaks the needed parts of ONC RPC and NFS version 3 itself, from
//! user space. It never mounts anything and never writes to a server.
//!
//! The modules, from the wire upwards:
//!
//! - [`xdr`] and [`rpc`] encode and decode messages. They do no I/O.
//! - [`nfs3`], [`mount`] and [`portmap`] define the procedures that are
//!   called, one module per protocol.
//! - [`connection`] opens sockets, and [`rpc_client`] makes simple blocking
//!   calls over them.
//! - [`identity`] and [`root_handle`] get what a GETATTR probe needs before
//!   it can be sent: a credential and a file handle.
//! - [`schedule`], [`prober`] and [`handshake`] send the probes and time
//!   them, and [`monitor`] starts a thread for each.
//! - [`sample`] and [`event`] carry results from the probing threads to the
//!   main thread.
//! - [`statistics`] turns the samples of a whole run into numbers, and
//!   [`output`] turns the numbers into text. [`history`] keeps the samples
//!   of the last minute, second by second, for the live display.
//!   [`slowness`] decides which endpoint stands out from the others.
//! - [`options`], [`endpoint`] and [`run`] turn a command line into a
//!   running set of probes.
//! - [`headless`], [`json_lines`] and [`ui`] are the three ways to show a
//!   run: as a summary at its end, as one JSON object for each second, or
//!   live in the terminal.

pub mod connection;
pub mod endpoint;
pub mod event;
pub mod handshake;
pub mod headless;
pub mod history;
pub mod identity;
pub mod json_lines;
pub mod monitor;
pub mod mount;
pub mod nfs3;
pub mod options;
pub mod output;
pub mod portmap;
pub mod prober;
pub mod root_handle;
pub mod rpc;
pub mod rpc_client;
pub mod run;
pub mod sample;
pub mod schedule;
pub mod slowness;
pub mod statistics;
pub mod ui;
pub mod xdr;
