// Which networks a scan may search.
//
// LocalSky in Docker, started the way the guide shows first, sits on Docker's
// own network (172.17.0.x). It can open a connection to a device in the house,
// but it does not know the house's network, and broadcasts do not reach it.
// The person's browser knows: the address it opened LocalSky at, or the
// address it came from, is on the home network. So a scan looks there first.

use std::net::{IpAddr, Ipv4Addr};

use axum::http::{header, HeaderMap};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reach {
    /// The /24 networks to search one address at a time, the person's first.
    pub nets: Vec<Ipv4Addr>,
    /// The part of `nets` that is a home network, for the person to read.
    pub home: Vec<Ipv4Addr>,
    /// LocalSky sits on Docker's own network, where the broadcasts of a
    /// Tempest hub or an Ecowitt gateway never arrive.
    pub on_docker_network: bool,
}

fn net_of(ip: Ipv4Addr) -> Ipv4Addr {
    let o = ip.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 0)
}

/// Docker's own address pools: 172.17.0.0 to 172.31.255.255 for its networks,
/// and the one of the machine inside Docker Desktop.
fn dockers(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    (o[0] == 172 && (17..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168 && o[2] == 65)
}

/// `own`: LocalSky's addresses. `person`: where the browser opened LocalSky
/// and where it came from. Public and loopback addresses are never searched.
pub fn reach(own: &[Ipv4Addr], person: &[IpAddr], in_container: bool) -> Reach {
    let own: Vec<Ipv4Addr> = own.iter().copied().filter(Ipv4Addr::is_private).collect();
    let on_docker_network = in_container && !own.is_empty() && own.iter().all(|ip| dockers(*ip));
    let person = person.iter().filter_map(|ip| match ip.to_canonical() {
        IpAddr::V4(v4) if v4.is_private() => Some(v4),
        _ => None,
    });

    let mut home: Vec<Ipv4Addr> = Vec::new();
    // Docker answers for a browser on the same machine with its own address:
    // that says nothing about the house.
    let person = person.filter(|ip| !(on_docker_network && dockers(*ip)));
    for ip in person.chain(own.iter().copied().filter(|ip| !dockers(*ip))) {
        if !home.contains(&net_of(ip)) {
            home.push(net_of(ip));
        }
    }
    // A host with many containers has a network for each; they go last.
    let mut nets = home.clone();
    for ip in own {
        if !nets.contains(&net_of(ip)) {
            nets.push(net_of(ip));
        }
    }
    Reach {
        nets,
        home,
        on_docker_network,
    }
}

impl Reach {
    /// What this process and this request know about the home network.
    /// `client` is the browser's address, from the trusted-proxy rule.
    pub fn for_request(headers: &HeaderMap, client: Option<IpAddr>) -> Self {
        let own: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|i| !i.is_loopback())
            .filter_map(|i| match i.addr.ip() {
                IpAddr::V4(v4) => Some(v4),
                IpAddr::V6(_) => None,
            })
            .collect();
        let opened_at = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .and_then(host_address);
        let person: Vec<IpAddr> = opened_at.into_iter().chain(client).collect();
        let in_container = std::path::Path::new("/.dockerenv").exists();
        reach(&own, &person, in_container)
    }

    /// The home networks as a person writes them: "10.0.0.x".
    pub fn searched(&self) -> Vec<String> {
        self.home
            .iter()
            .map(|net| {
                let o = net.octets();
                format!("{}.{}.{}.x", o[0], o[1], o[2])
            })
            .collect()
    }
}

/// The address in a Host header, when it is an address and not a name.
fn host_address(host: &str) -> Option<IpAddr> {
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name.parse::<Ipv4Addr>().ok().map(IpAddr::V4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn inside_docker_the_scan_looks_where_the_person_is() {
        let r = reach(
            &[v4("172.17.0.2")],
            &[ip("10.0.0.20"), ip("10.0.0.77")],
            true,
        );
        assert_eq!(r.nets, vec![v4("10.0.0.0"), v4("172.17.0.0")]);
        assert_eq!(r.searched(), vec!["10.0.0.x"]);
        assert!(r.on_docker_network);
    }

    #[test]
    fn a_browser_on_the_same_machine_says_nothing_about_the_house() {
        // http://localhost:8090: Docker hands the request on from its own side.
        for from in [Ipv4Addr::new(172, 17, 0, 1), Ipv4Addr::new(192, 168, 65, 1)] {
            let r = reach(&[v4("172.17.0.2")], &[from.into()], true);
            assert!(r.searched().is_empty(), "{from}: {:?}", r.nets);
            assert!(r.on_docker_network);
        }
    }

    #[test]
    fn on_the_home_network_itself_nothing_changes_but_the_order() {
        let r = reach(
            &[v4("172.18.0.1"), v4("10.0.0.5"), v4("10.0.30.5")],
            &[ip("::ffff:10.0.30.40")],
            true,
        );
        assert_eq!(
            r.nets,
            vec![v4("10.0.30.0"), v4("10.0.0.0"), v4("172.18.0.0")]
        );
        assert!(!r.on_docker_network);
    }

    #[test]
    fn a_home_that_uses_dockers_range_is_a_home_outside_docker() {
        let r = reach(&[v4("172.20.1.5")], &[ip("172.20.1.9")], false);
        assert_eq!(r.searched(), vec!["172.20.1.x"]);
        assert!(!r.on_docker_network);
    }

    #[test]
    fn a_public_address_is_never_searched() {
        let r = reach(
            &[v4("203.0.113.9")],
            &[ip("198.51.100.7"), ip("2001:db8::1"), ip("127.0.0.1")],
            false,
        );
        assert_eq!(r, Reach::default());
    }

    #[test]
    fn a_host_header_counts_only_as_an_address() {
        assert_eq!(host_address("10.0.0.20:8090"), Some(ip("10.0.0.20")));
        assert_eq!(host_address("10.0.0.20"), Some(ip("10.0.0.20")));
        for name in ["localsky.lan:8090", "localhost:8090", "[fe80::1]:8090", ""] {
            assert_eq!(host_address(name), None, "{name}");
        }
    }
}
