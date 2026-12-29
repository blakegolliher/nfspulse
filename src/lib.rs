//! nfspulse probes NFS servers with harmless requests and reports the latency
//! of each one.
//!
//! The crate speaks the needed parts of ONC RPC and NFS version 3 itself, from
//! user space. It never mounts anything and never writes to a server.

pub mod rpc;
pub mod xdr;
