//! Who nfspulse says it is when a server asks.
//!
//! MOUNT and GETATTR calls carry an AUTH_SYS credential, which states the
//! Unix user and group of the caller and the name of its machine. The server
//! takes the statement on trust and decides from it whether the caller may
//! see the export.
//!
//! The standard library has no call for the current user. Linux publishes
//! the user, the group and the host name as text under `/proc`, and that is
//! where this module reads them. The other safe way would be `geteuid` and
//! `getegid` of the `rustix` crate. They sit behind its `process` feature,
//! which nfspulse has no other use for, while reading two small files needs
//! nothing beyond the standard library.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::process;

use crate::rpc::{AuthSys, Credential, MachineNameTooLong};

/// The file in which Linux describes the calling process, one fact per line.
const STATUS_PATH: &str = "/proc/self/status";

/// The file that holds the machine's host name.
const HOST_NAME_PATH: &str = "/proc/sys/kernel/hostname";

/// The label of the line of [`STATUS_PATH`] that lists the user ids.
const USER_IDS_LABEL: &str = "Uid:";

/// The label of the line of [`STATUS_PATH`] that lists the group ids.
const GROUP_IDS_LABEL: &str = "Gid:";

/// Position of the effective id on those lines. Each lists four ids: real,
/// effective, saved, and file system. The effective id is the one the kernel
/// checks permissions against, so it is the honest answer to "who is
/// calling".
const EFFECTIVE_ID_COLUMN: usize = 1;

/// Returns the AUTH_SYS credential of the current process: its effective
/// user and group and the machine's host name.
///
/// # Errors
///
/// Returns an [`IdentityError`] if the facts cannot be read from `/proc`.
pub fn current_credential() -> Result<Credential, IdentityError> {
    let status = read_file(STATUS_PATH)?;
    let uid = parse_effective_id(&status, USER_IDS_LABEL)?;
    let gid = parse_effective_id(&status, GROUP_IDS_LABEL)?;
    let host_name = read_file(HOST_NAME_PATH)?;
    // The stamp is an arbitrary number of the client's choosing. Servers do
    // not interpret it.
    let stamp = process::id();
    let auth_sys = AuthSys::try_new(stamp, host_name.trim().to_string(), uid, gid)?;
    Ok(Credential::Sys(auth_sys))
}

fn read_file(path: &'static str) -> Result<String, IdentityError> {
    fs::read_to_string(path).map_err(|source| IdentityError::Unreadable { path, source })
}

/// Finds the line of `status` that starts with `label` and returns the
/// effective id from it.
fn parse_effective_id(status: &str, label: &'static str) -> Result<u32, IdentityError> {
    for line in status.lines() {
        let Some(ids) = line.strip_prefix(label) else {
            continue;
        };
        let effective_id = ids.split_whitespace().nth(EFFECTIVE_ID_COLUMN);
        let parsed: Option<u32> = effective_id.and_then(|id| id.parse().ok());
        return parsed.ok_or(IdentityError::MissingId { label });
    }
    Err(IdentityError::MissingId { label })
}

/// Why the identity of the current process could not be determined.
#[derive(Debug)]
pub enum IdentityError {
    /// A file under `/proc` could not be read.
    Unreadable {
        /// The file.
        path: &'static str,
        /// What the operating system reported.
        source: io::Error,
    },
    /// The process status has no usable line with the given label.
    MissingId {
        /// The label of the line that was looked for.
        label: &'static str,
    },
    /// The host name does not fit in a credential.
    HostName(MachineNameTooLong),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdentityError::Unreadable { path, source } => write!(
                formatter,
                "cannot read {path}: {source}; nfspulse learns its user and group from /proc, \
                 so /proc must be mounted"
            ),
            IdentityError::MissingId { label } => write!(
                formatter,
                "{STATUS_PATH} has no '{label}' line with an effective id; nfspulse cannot tell \
                 which user it runs as"
            ),
            IdentityError::HostName(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for IdentityError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            IdentityError::Unreadable { source, .. } => Some(source),
            IdentityError::MissingId { .. } => None,
            IdentityError::HostName(error) => Some(error),
        }
    }
}

impl From<MachineNameTooLong> for IdentityError {
    fn from(error: MachineNameTooLong) -> Self {
        IdentityError::HostName(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The relevant part of a `/proc/self/status` file. The four columns are
    /// the real, effective, saved, and file system ids.
    const STATUS: &str = "Name:\tnfspulse\n\
                          Pid:\t4242\n\
                          Uid:\t1000\t1001\t1002\t1003\n\
                          Gid:\t2000\t2001\t2002\t2003\n\
                          Groups:\t2000 2005\n";

    #[test]
    fn takes_the_effective_ids_from_the_second_column() {
        assert_eq!(parse_effective_id(STATUS, "Uid:").unwrap(), 1001);
        assert_eq!(parse_effective_id(STATUS, "Gid:").unwrap(), 2001);
    }

    #[test]
    fn reports_a_missing_line() {
        let error = parse_effective_id("Name:\tnfspulse\n", "Uid:").unwrap_err();
        assert!(matches!(error, IdentityError::MissingId { label: "Uid:" }));
        assert!(error.to_string().contains("'Uid:'"));
    }

    #[test]
    fn reports_a_line_without_a_usable_effective_id() {
        for status in ["Uid:\t1000\n", "Uid:\t1000\tabc\t1000\t1000\n", "Uid:\n"] {
            let error = parse_effective_id(status, "Uid:").unwrap_err();
            assert!(matches!(error, IdentityError::MissingId { label: "Uid:" }));
        }
    }

    #[test]
    fn reads_the_identity_of_this_process() {
        // The test runs as some user on some machine. Whoever that is, the
        // credential must be an AUTH_SYS one.
        let credential = current_credential().unwrap();
        assert!(matches!(credential, Credential::Sys(_)));
    }
}
