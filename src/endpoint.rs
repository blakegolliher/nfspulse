//! Turning the targets on the command line into the endpoints to probe.
//!
//! An endpoint is one IP address. A DNS name that resolves to several
//! addresses, as the name of an NFS cluster usually does, becomes one endpoint
//! per address, so that each one can be measured and compared on its own.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};

/// Identifies an endpoint for the length of a run. It is the endpoint's index
/// in the list returned by [`resolve_targets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EndpointId(pub usize);

/// One server address to probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Position of this endpoint in the list of all endpoints.
    pub id: EndpointId,
    /// The target as the user typed it.
    pub name: String,
    /// The resolved address. Its port is zero. It is kept as a socket address
    /// instead of a bare IP address because an IPv6 link-local address is
    /// only usable together with its scope, which `SocketAddr` carries.
    address: SocketAddr,
}

impl Endpoint {
    /// Returns the address of the given TCP port on this endpoint.
    pub fn socket_address(&self, port: u16) -> SocketAddr {
        let mut address = self.address;
        address.set_port(port);
        address
    }

    /// Returns the IP address of this endpoint, for showing it to the user.
    ///
    /// The scope of an IPv6 link-local address is not part of it, so it is
    /// not enough to connect with. [`Endpoint::socket_address`] is for that.
    pub fn ip(&self) -> IpAddr {
        self.address.ip()
    }

    /// Returns the text that identifies this endpoint to the user: the name
    /// with its address, or the address alone, as it was typed, if the user
    /// typed an address.
    pub fn label(&self) -> String {
        if is_address(&self.name) {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.address.ip())
        }
    }
}

/// Returns true if `target` is an IP address and not a name to look up.
///
/// An IPv6 link-local address is typed with its scope, as in `fe80::1%eth0`.
/// The scope is no part of the IP address, so it is set aside here.
fn is_address(target: &str) -> bool {
    let host = without_brackets(target);
    let address = match host.split_once('%') {
        Some((address, _scope)) => address,
        None => host,
    };
    address.parse::<IpAddr>().is_ok()
}

/// Returns `target` without the brackets that URLs put around an IPv6
/// address. People often paste such an address as a target.
fn without_brackets(target: &str) -> &str {
    target
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(target)
}

/// Resolves every target and returns one endpoint per distinct address.
/// Targets keep the order they were given in, and the addresses of one name
/// are in numeric order.
///
/// # Errors
///
/// Returns a [`ResolveError`] if a target cannot be resolved or resolves to
/// no address.
pub fn resolve_targets(targets: &[String]) -> Result<Vec<Endpoint>, ResolveError> {
    let mut resolved_targets = Vec::with_capacity(targets.len());
    for target in targets {
        let addresses = resolve_target(target)?;
        resolved_targets.push(ResolvedTarget {
            name: target.clone(),
            addresses,
        });
    }
    Ok(build_endpoints(resolved_targets))
}

/// A target and the addresses it resolved to.
struct ResolvedTarget {
    name: String,
    addresses: Vec<SocketAddr>,
}

fn resolve_target(target: &str) -> Result<Vec<SocketAddr>, ResolveError> {
    use std::net::ToSocketAddrs;

    let host = without_brackets(target);

    // The resolver needs some port, and zero marks it as not yet chosen.
    let addresses: Vec<SocketAddr> = (host, 0)
        .to_socket_addrs()
        .map_err(|source| ResolveError::Lookup {
            target: target.to_string(),
            source,
        })?
        .collect();
    if addresses.is_empty() {
        return Err(ResolveError::NoAddress {
            target: target.to_string(),
        });
    }
    Ok(addresses)
}

/// Assigns identifiers and removes addresses that appear more than once, for
/// example because two names point at the same server. Probing one address
/// twice would double the load on it and show the same line twice.
fn build_endpoints(resolved_targets: Vec<ResolvedTarget>) -> Vec<Endpoint> {
    let mut endpoints: Vec<Endpoint> = Vec::new();
    for resolved_target in resolved_targets {
        // A name server that balances load hands out a name's addresses in a
        // different order every time. Sorting them keeps each endpoint in the
        // same place from one run to the next, so two runs can be compared
        // line by line.
        let mut addresses = resolved_target.addresses;
        addresses.sort_unstable();
        for address in addresses {
            let is_duplicate = endpoints.iter().any(|endpoint| endpoint.address == address);
            if is_duplicate {
                continue;
            }
            endpoints.push(Endpoint {
                id: EndpointId(endpoints.len()),
                name: resolved_target.name.clone(),
                address,
            });
        }
    }
    endpoints
}

/// Why a target on the command line could not be turned into an endpoint.
#[derive(Debug)]
pub enum ResolveError {
    /// The name lookup failed.
    Lookup {
        /// The target as the user typed it.
        target: String,
        /// What the resolver reported.
        source: io::Error,
    },
    /// The name exists but has no address.
    NoAddress {
        /// The target as the user typed it.
        target: String,
    },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Lookup { target, source } => write!(
                formatter,
                "cannot resolve '{target}': {source}; check the spelling, or use an IP address"
            ),
            ResolveError::NoAddress { target } => {
                write!(
                    formatter,
                    "'{target}' has no IP address; use an IP address instead"
                )
            }
        }
    }
}

impl Error for ResolveError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            ResolveError::Lookup { source, .. } => Some(source),
            ResolveError::NoAddress { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> SocketAddr {
        let ip: IpAddr = text.parse().unwrap();
        SocketAddr::new(ip, 0)
    }

    fn resolved(name: &str, addresses: &[&str]) -> ResolvedTarget {
        ResolvedTarget {
            name: name.to_string(),
            addresses: addresses.iter().map(|text| address(text)).collect(),
        }
    }

    #[test]
    fn a_name_with_several_addresses_becomes_one_endpoint_per_address() {
        let endpoints = build_endpoints(vec![resolved(
            "cluster",
            &["10.0.0.1", "10.0.0.2", "10.0.0.3"],
        )]);
        let labels: Vec<String> = endpoints.iter().map(Endpoint::label).collect();
        assert_eq!(
            labels,
            [
                "cluster (10.0.0.1)",
                "cluster (10.0.0.2)",
                "cluster (10.0.0.3)"
            ]
        );
        let ids: Vec<EndpointId> = endpoints.iter().map(|endpoint| endpoint.id).collect();
        assert_eq!(ids, [EndpointId(0), EndpointId(1), EndpointId(2)]);
    }

    #[test]
    fn the_addresses_of_one_name_are_put_in_numeric_order() {
        let endpoints = build_endpoints(vec![
            resolved("vip9", &["10.0.0.9"]),
            resolved("cluster", &["10.0.0.6", "fd00::2", "10.0.0.10", "10.0.0.4"]),
        ]);
        let labels: Vec<String> = endpoints.iter().map(Endpoint::label).collect();
        // The targets stay in the order they were given. Within "cluster",
        // 10.0.0.10 follows 10.0.0.6 because the order is numeric, not
        // alphabetical, and IPv4 comes before IPv6.
        assert_eq!(
            labels,
            [
                "vip9 (10.0.0.9)",
                "cluster (10.0.0.4)",
                "cluster (10.0.0.6)",
                "cluster (10.0.0.10)",
                "cluster (fd00::2)"
            ]
        );
    }

    #[test]
    fn duplicate_addresses_are_removed_and_the_first_name_wins() {
        let endpoints = build_endpoints(vec![
            resolved("vip1", &["10.0.0.1"]),
            resolved("cluster", &["10.0.0.2", "10.0.0.1"]),
            resolved("10.0.0.2", &["10.0.0.2"]),
        ]);
        let labels: Vec<String> = endpoints.iter().map(Endpoint::label).collect();
        assert_eq!(labels, ["vip1 (10.0.0.1)", "cluster (10.0.0.2)"]);
        assert_eq!(endpoints[1].id, EndpointId(1));
    }

    #[test]
    fn an_address_typed_as_the_target_is_not_repeated_in_the_label() {
        let endpoints = build_endpoints(vec![resolved("10.0.0.7", &["10.0.0.7"])]);
        assert_eq!(endpoints[0].label(), "10.0.0.7");
    }

    #[test]
    fn a_link_local_address_typed_with_its_scope_is_not_repeated_in_the_label() {
        let link_local: SocketAddr = "[fe80::1%3]:0".parse().unwrap();
        let endpoints = build_endpoints(vec![ResolvedTarget {
            name: "fe80::1%3".to_string(),
            addresses: vec![link_local],
        }]);
        assert_eq!(endpoints[0].label(), "fe80::1%3");
    }

    #[test]
    fn an_address_typed_in_brackets_is_not_repeated_in_the_label() {
        let endpoints = build_endpoints(vec![resolved("[::1]", &["::1"])]);
        assert_eq!(endpoints[0].label(), "[::1]");
    }

    #[test]
    fn socket_address_applies_the_port() {
        let endpoints = build_endpoints(vec![resolved("vip", &["10.0.0.7"])]);
        let expected: SocketAddr = "10.0.0.7:2049".parse().unwrap();
        assert_eq!(endpoints[0].socket_address(2049), expected);
    }

    #[test]
    fn resolves_ip_literals_without_a_name_server() {
        let targets = [
            "127.0.0.1".to_string(),
            "::1".to_string(),
            "[::1]".to_string(),
        ];
        let endpoints = resolve_targets(&targets).unwrap();
        let labels: Vec<String> = endpoints.iter().map(Endpoint::label).collect();
        // "[::1]" resolves to the same address as "::1", so it is dropped.
        assert_eq!(labels, ["127.0.0.1", "::1"]);
    }

    #[test]
    fn a_lookup_error_names_the_target() {
        // The error is built by hand so that the test never waits on a name
        // server.
        let error = ResolveError::Lookup {
            target: "vip9".to_string(),
            source: io::Error::other("name or service not known"),
        };
        let message = error.to_string();
        assert!(message.contains("'vip9'"), "{message}");
        assert!(message.contains("name or service not known"), "{message}");
    }
}
