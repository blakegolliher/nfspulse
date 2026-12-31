//! Fetching the file handle of an export's root directory.
//!
//! A GETATTR probe needs a file handle to ask about, and the MOUNT service is
//! where a client gets its first one. This module holds that short
//! conversation with a server: ask the port mapper where the MOUNT service
//! listens, ask the MOUNT service for the handle with MNT, and take the
//! client off the server's mount list again with UMNT.
//!
//! All of it happens before an endpoint is probed, so nothing here is timed,
//! and the simple blocking [`RpcClient`] does the job.

use std::error::Error;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use crate::connection::{ConnectError, ConnectStep, SourcePort};
use crate::mount;
use crate::mount::{ExportPath, MntOutcome, MountError, MountStatus};
use crate::nfs3::FileHandle;
use crate::portmap;
use crate::portmap::PortmapError;
use crate::rpc::Credential;
use crate::rpc_client::{CallError, RpcClient};

/// What to fetch and how. It is the same for every endpoint of a run.
#[derive(Debug, Clone)]
pub struct ExportSettings {
    /// The export whose root directory the GETATTR probes read.
    pub path: ExportPath,
    /// How to find the MOUNT service.
    pub mount_port: MountPort,
    /// The credential to present. The MOUNT service does not accept
    /// AUTH_NONE, so this is an AUTH_SYS credential.
    pub credential: Credential,
    /// The kind of local port to call the MOUNT service from.
    pub source_port: SourcePort,
}

/// How to find the port of the MOUNT service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountPort {
    /// The service listens on this port. The user said so with
    /// `--mount-port`.
    Fixed(u16),
    /// Ask the server's port mapper, which listens on the given port. On a
    /// real server that is always [`portmap::PORT`]. The tests run a port
    /// mapper of their own on another port.
    AskPortMapper {
        /// TCP port of the port mapper.
        port: u16,
    },
}

/// The outcome of a successful [`fetch`].
#[derive(Debug, Clone)]
pub struct RootHandle {
    /// The file handle of the export's root directory.
    pub handle: FileHandle,
    /// If the client could not be taken off the server's mount list again,
    /// the reason. The handle is good all the same.
    pub unmount_failure: Option<String>,
}

/// Fetches the file handle of the root of an export from the server at
/// `server`. Each step of the conversation may take up to `timeout`.
///
/// The port of `server` plays no part: the conversation goes to the ports of
/// the port mapper and the MOUNT service. The rest of the address is used
/// as it is, including the scope that an IPv6 link-local address needs.
///
/// # Errors
///
/// Returns a [`FetchError`] if the port mapper or the MOUNT service cannot be
/// reached, answers with something other than the protocol describes, or
/// refuses the request.
pub fn fetch(
    server: SocketAddr,
    export: &ExportSettings,
    timeout: Duration,
) -> Result<RootHandle, FetchError> {
    let mount_port = match export.mount_port {
        MountPort::Fixed(port) => port,
        MountPort::AskPortMapper { port } => ask_port_mapper(at_port(server, port), timeout)?,
    };
    let address = at_port(server, mount_port);
    let mut client = RpcClient::try_new(address, timeout, export.source_port)
        .map_err(FetchError::MountUnreachable)?;

    let handle = mount_export(&mut client, address, export)?;
    // The handle is good whether or not the server takes the client off its
    // mount list again, so a failure of that is passed on as a sentence for
    // the user and not as an error.
    let unmount_failure = match unmount_export(&mut client, export) {
        Ok(()) => None,
        Err(error) => Some(error.to_string()),
    };
    Ok(RootHandle {
        handle,
        unmount_failure,
    })
}

/// Returns the address of another port on the same server.
///
/// Building the address anew from the server's IP address would drop the
/// scope of an IPv6 link-local address, and a connection to it would fail.
fn at_port(mut server: SocketAddr, port: u16) -> SocketAddr {
    server.set_port(port);
    server
}

/// Asks the port mapper at `address` for the TCP port of the MOUNT service.
fn ask_port_mapper(address: SocketAddr, timeout: Duration) -> Result<u16, FetchError> {
    // The port mapper answers anyone, so an ordinary source port will do even
    // when the MOUNT service insists on a reserved one.
    let mut client = RpcClient::try_new(address, timeout, SourcePort::Ephemeral)
        .map_err(FetchError::PortMapperUnreachable)?;
    let arguments = portmap::encode_getport_arguments(mount::PROGRAM, mount::VERSION);
    let results = client
        .call(portmap::GETPORT, &Credential::None, &arguments)
        .map_err(|source| FetchError::PortMapperCall { address, source })?;
    let port = portmap::decode_getport_result(&results)
        .map_err(|source| FetchError::PortMapperReply { address, source })?;
    port.ok_or(FetchError::MountNotRegistered {
        port_mapper: address,
    })
}

/// Sends MNT and returns the file handle of the export's root.
fn mount_export(
    client: &mut RpcClient,
    address: SocketAddr,
    export: &ExportSettings,
) -> Result<FileHandle, FetchError> {
    let arguments = mount::encode_path_argument(&export.path);
    let results = client
        .call(mount::MNT, &export.credential, &arguments)
        .map_err(|source| FetchError::MountCall {
            address,
            source,
            source_port: export.source_port,
        })?;
    let outcome = mount::decode_mnt_result(&results)
        .map_err(|source| FetchError::MountReply { address, source })?;
    match outcome {
        MntOutcome::Granted(handle) => Ok(handle),
        MntOutcome::Refused(status) => Err(FetchError::Refused {
            path: export.path.clone(),
            status,
            source_port: export.source_port,
        }),
    }
}

/// Sends UMNT, so that the server's mount list does not keep an entry for a
/// client that has mounted nothing.
///
/// The mount list is a courtesy to administrators and plays no part in
/// access control. A failure here costs a stale line in `showmount -a` and
/// nothing else, which is why it does not fail the fetch.
fn unmount_export(client: &mut RpcClient, export: &ExportSettings) -> Result<(), UnmountError> {
    let arguments = mount::encode_path_argument(&export.path);
    let results = client
        .call(mount::UMNT, &export.credential, &arguments)
        .map_err(UnmountError::Call)?;
    mount::decode_umnt_result(&results).map_err(UnmountError::Reply)
}

/// Why the client may still be on the server's mount list.
#[derive(Debug)]
enum UnmountError {
    /// The UMNT call brought back no results: it failed on the way, or the
    /// server refused it.
    Call(CallError),
    /// The reply to UMNT was not what the protocol describes.
    Reply(MountError),
}

impl fmt::Display for UnmountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "could not take this client off the server's mount list again: "
        )?;
        match self {
            UnmountError::Call(error) => write!(formatter, "{error}")?,
            UnmountError::Reply(error) => write!(formatter, "{error}")?,
        }
        write!(formatter, "; the stale entry is harmless")
    }
}

/// Why the file handle of an export's root could not be fetched.
#[derive(Debug)]
pub enum FetchError {
    /// The port mapper does not accept connections.
    PortMapperUnreachable(ConnectError),
    /// The port mapper did not answer the question for the MOUNT port.
    PortMapperCall {
        /// Address of the port mapper.
        address: SocketAddr,
        /// What went wrong with the call.
        source: CallError,
    },
    /// The port mapper's answer was not what the protocol describes.
    PortMapperReply {
        /// Address of the port mapper.
        address: SocketAddr,
        /// What is wrong with the answer.
        source: PortmapError,
    },
    /// The port mapper has no MOUNT version 3 service over TCP on record.
    MountNotRegistered {
        /// Address of the port mapper.
        port_mapper: SocketAddr,
    },
    /// The MOUNT service does not accept connections.
    MountUnreachable(ConnectError),
    /// The MOUNT service did not answer the request for the file handle.
    MountCall {
        /// Address of the MOUNT service.
        address: SocketAddr,
        /// What went wrong with the call.
        source: CallError,
        /// The kind of local port the call was made from.
        source_port: SourcePort,
    },
    /// The MOUNT service's answer was not what the protocol describes.
    MountReply {
        /// Address of the MOUNT service.
        address: SocketAddr,
        /// What is wrong with the answer.
        source: MountError,
    },
    /// The MOUNT service refused to hand out the file handle.
    Refused {
        /// The export that was asked for.
        path: ExportPath,
        /// The status the server gave.
        status: MountStatus,
        /// The kind of local port the call was made from.
        source_port: SourcePort,
    },
}

impl FetchError {
    /// Returns true if the port mapper or the MOUNT service could not be
    /// asked at all: it was out of reach, or it gave no answer. Such a
    /// failure says nothing about the export or the options, and asking
    /// again later may succeed.
    ///
    /// In every other case a server answered, and it would give the same
    /// answer again.
    pub fn is_out_of_reach(&self) -> bool {
        match self {
            FetchError::PortMapperUnreachable(error) | FetchError::MountUnreachable(error) => {
                // A socket that cannot be set up is a problem on this
                // machine, and not on the way to the server.
                error.step == ConnectStep::Connect
            }
            FetchError::PortMapperCall { source, .. } | FetchError::MountCall { source, .. } => {
                match source {
                    CallError::Io(_) | CallError::TimedOut { .. } | CallError::ConnectionClosed => {
                        true
                    }
                    CallError::Malformed(_) | CallError::Rejected(_) => false,
                }
            }
            FetchError::PortMapperReply { .. }
            | FetchError::MountNotRegistered { .. }
            | FetchError::MountReply { .. }
            | FetchError::Refused { .. } => false,
        }
    }
}

/// Advice for a refusal that may be about who is asking. Servers refuse a
/// client that is not on the export's list in the same way as one that calls
/// from a port of 1024 or above, so the advice depends on which of the two
/// can still be the cause.
fn access_advice(source_port: SourcePort) -> &'static str {
    match source_port {
        SourcePort::Ephemeral => {
            "The export may require a reserved source port: run nfspulse as root with \
             --reserved-port. If that changes nothing, check that the export's client list \
             includes this host"
        }
        SourcePort::Reserved => "Check that the export's client list includes this host",
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::PortMapperUnreachable(error) => write!(
                formatter,
                "{error}. That is the port mapper, which nfspulse asks for the port of the \
                 MOUNT service. If it cannot be reached, give the port with --mount-port"
            ),
            FetchError::PortMapperCall { address, source } => write!(
                formatter,
                "the port mapper at {address} did not say where the MOUNT service listens: \
                 {source}. Give the port with --mount-port; servers often need that for an \
                 IPv6 address"
            ),
            FetchError::PortMapperReply { address, source } => write!(
                formatter,
                "{source}, from {address}. Give the port of the MOUNT service with --mount-port"
            ),
            FetchError::MountNotRegistered { port_mapper } => write!(
                formatter,
                "the port mapper at {port_mapper} knows of no MOUNT version 3 service over TCP. \
                 Check that the server offers NFS version 3, or give the port with --mount-port"
            ),
            FetchError::MountUnreachable(error) => write!(
                formatter,
                "{error}. That is the MOUNT service, which hands out the export's file handle. \
                 Check the port given with --mount-port, if any, and firewalls on the way"
            ),
            FetchError::MountCall {
                address,
                source,
                source_port,
            } => {
                write!(
                    formatter,
                    "the MOUNT service at {address} did not hand out the export's file handle: \
                     {source}"
                )?;
                match source {
                    CallError::Rejected(rejection) if rejection.may_need_reserved_port() => {
                        write!(formatter, ". {}", access_advice(*source_port))
                    }
                    _ => Ok(()),
                }
            }
            FetchError::MountReply { address, source } => {
                write!(formatter, "{source}, from {address}")
            }
            FetchError::Refused {
                path,
                status,
                source_port,
            } => {
                write!(
                    formatter,
                    "the server refused the export '{path}': {status}. "
                )?;
                if status.is_access_error() {
                    write!(formatter, "{}", access_advice(*source_port))
                } else {
                    write!(
                        formatter,
                        "Check the path given with --export against the server's exports, \
                         which 'showmount -e SERVER' lists"
                    )
                }
            }
        }
    }
}

impl Error for FetchError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            FetchError::PortMapperUnreachable(error) => Some(error),
            FetchError::PortMapperCall { source, .. } => Some(source),
            FetchError::PortMapperReply { source, .. } => Some(source),
            FetchError::MountNotRegistered { .. } => None,
            FetchError::MountUnreachable(error) => Some(error),
            FetchError::MountCall { source, .. } => Some(source),
            FetchError::MountReply { source, .. } => Some(source),
            FetchError::Refused { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::net::{Ipv6Addr, SocketAddrV6};

    use super::*;
    use crate::connection::ConnectFailure;
    use crate::rpc::Rejection;

    #[test]
    fn another_port_of_a_link_local_address_keeps_its_scope() {
        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1);
        let scope_id = 3;
        let nfs_port = SocketAddr::V6(SocketAddrV6::new(link_local, 2049, 0, scope_id));

        let SocketAddr::V6(port_mapper) = at_port(nfs_port, 111) else {
            panic!("the address is still an IPv6 address");
        };

        assert_eq!(port_mapper.ip(), &link_local);
        assert_eq!(port_mapper.port(), 111);
        assert_eq!(port_mapper.scope_id(), scope_id);
    }

    fn refusal(status: u32, source_port: SourcePort) -> String {
        let error = FetchError::Refused {
            path: ExportPath::try_new("/data").unwrap(),
            status: MountStatus(status),
            source_port,
        };
        error.to_string()
    }

    #[test]
    fn an_access_error_suggests_a_reserved_port() {
        let message = refusal(13, SourcePort::Ephemeral);
        assert!(message.contains("'/data'"), "{message}");
        assert!(message.contains("MNT3ERR_ACCES"), "{message}");
        assert!(message.contains("--reserved-port"), "{message}");
    }

    #[test]
    fn an_access_error_from_a_reserved_port_does_not_suggest_one_again() {
        let message = refusal(13, SourcePort::Reserved);
        assert!(!message.contains("--reserved-port"), "{message}");
        assert!(message.contains("client list"), "{message}");
    }

    #[test]
    fn a_missing_export_points_at_the_list_of_exports() {
        let message = refusal(2, SourcePort::Ephemeral);
        assert!(message.contains("MNT3ERR_NOENT"), "{message}");
        assert!(message.contains("showmount -e"), "{message}");
        assert!(!message.contains("--reserved-port"), "{message}");
    }

    #[test]
    fn a_refused_credential_suggests_a_reserved_port() {
        let address: SocketAddr = "192.0.2.1:20048".parse().unwrap();
        let too_weak = Rejection::AuthenticationError { status: 5 };
        let error = FetchError::MountCall {
            address,
            source: CallError::Rejected(too_weak),
            source_port: SourcePort::Ephemeral,
        };
        let message = error.to_string();
        assert!(message.contains("192.0.2.1:20048"), "{message}");
        assert!(message.contains("--reserved-port"), "{message}");
    }

    #[test]
    fn a_timeout_does_not_suggest_a_reserved_port() {
        let address: SocketAddr = "192.0.2.1:20048".parse().unwrap();
        let error = FetchError::MountCall {
            address,
            source: CallError::TimedOut {
                timeout: Duration::from_secs(2),
            },
            source_port: SourcePort::Ephemeral,
        };
        assert!(!error.to_string().contains("--reserved-port"));
    }

    fn mount_call_failure(source: CallError) -> FetchError {
        FetchError::MountCall {
            address: "192.0.2.1:20048".parse().unwrap(),
            source,
            source_port: SourcePort::Ephemeral,
        }
    }

    #[test]
    fn a_service_that_gives_no_answer_is_out_of_reach() {
        let timeout = Duration::from_secs(2);
        assert!(mount_call_failure(CallError::TimedOut { timeout }).is_out_of_reach());
        assert!(mount_call_failure(CallError::ConnectionClosed).is_out_of_reach());
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert!(mount_call_failure(CallError::Io(reset)).is_out_of_reach());

        let refused = ConnectError {
            address: "192.0.2.1:111".parse().unwrap(),
            step: ConnectStep::Connect,
            cause: ConnectFailure::Io(io::Error::from(io::ErrorKind::ConnectionRefused)),
        };
        assert!(FetchError::PortMapperUnreachable(refused).is_out_of_reach());
    }

    #[test]
    fn a_server_that_answers_with_a_refusal_is_not_out_of_reach() {
        let too_weak = Rejection::AuthenticationError { status: 5 };
        assert!(!mount_call_failure(CallError::Rejected(too_weak)).is_out_of_reach());

        let no_such_export = FetchError::Refused {
            path: ExportPath::try_new("/data").unwrap(),
            status: MountStatus(2),
            source_port: SourcePort::Ephemeral,
        };
        assert!(!no_such_export.is_out_of_reach());

        let port_mapper: SocketAddr = "192.0.2.1:111".parse().unwrap();
        assert!(!FetchError::MountNotRegistered { port_mapper }.is_out_of_reach());
    }

    #[test]
    fn a_socket_that_cannot_be_set_up_here_is_not_the_server_out_of_reach() {
        let denied = ConnectError {
            address: "192.0.2.1:20048".parse().unwrap(),
            step: ConnectStep::PrepareSocket,
            cause: ConnectFailure::ReservedPortDenied,
        };
        assert!(!FetchError::MountUnreachable(denied).is_out_of_reach());
    }

    #[test]
    fn a_failed_unmount_is_explained_as_harmless() {
        let error = UnmountError::Call(CallError::ConnectionClosed);
        let message = error.to_string();
        assert!(message.contains("mount list"), "{message}");
        assert!(message.contains("closed the connection"), "{message}");
        assert!(message.contains("harmless"), "{message}");
    }

    #[test]
    fn an_unregistered_mount_service_suggests_the_mount_port_option() {
        let port_mapper: SocketAddr = "192.0.2.1:111".parse().unwrap();
        let message = FetchError::MountNotRegistered { port_mapper }.to_string();
        assert!(message.contains("192.0.2.1:111"), "{message}");
        assert!(message.contains("--mount-port"), "{message}");
    }
}
