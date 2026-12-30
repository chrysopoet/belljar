//! Pathname Unix streams and in-guest loopback TCP streams (`AF_INET` / `AF_INET6`). Link numbers
//! name both bound sockets and the two ends of a connection. A queued end owns its pipes before
//! accept.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::layer::{Flow, PathBuf};
use crate::{Memory, Sentry, Slot, Step, errno, flags, nr};

pub(crate) const LOCAL_PEERS: usize = 256;

const AF_UNIX: u8 = 1;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

const SOL_SOCKET: u64 = 1;
const SO_ACCEPTCONN: u64 = 30;
const IPPROTO_IPV6: u64 = 41;
const IPV6_V6ONLY: u64 = 26;

const EAFNOSUPPORT: i64 = 97;
const EADDRINUSE: i64 = 98;
const EADDRNOTAVAIL: i64 = 99;
const ECONNREFUSED: i64 = 111;
const NAME_MAX: usize = 108;

const IPV6_UNSPECIFIED: [u8; 16] = [0; 16];
const IPV6_LOOPBACK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
const EPHEMERAL_START: u16 = 49_152;
const EPHEMERAL_COUNT: u16 = 11_848; // 49152..=60999

#[derive(Clone, Copy, PartialEq, Eq)]
struct Name {
    path: [u8; NAME_MAX],
    len: u8,
}

impl Name {
    const EMPTY: Self = Self {
        path: [0; NAME_MAX],
        len: 0,
    };

    fn bytes(&self) -> &[u8] {
        &self.path[..self.len as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Addr {
    None,
    Unix(Name),
    Inet4 { ip: [u8; 4], port: u16 },
    Inet6 { ip: [u8; 16], port: u16 },
}

fn v4_mapped(ip: [u8; 16]) -> Option<[u8; 4]> {
    if ip[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff] {
        Some([ip[12], ip[13], ip[14], ip[15]])
    } else {
        None
    }
}

fn to_v4_mapped(ip: [u8; 4]) -> [u8; 16] {
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, ip[0], ip[1], ip[2], ip[3],
    ]
}

fn is_loopback_or_any_v4(ip: [u8; 4]) -> bool {
    ip == [0, 0, 0, 0] || ip[0] == 127
}

fn is_loopback_or_any_v6(ip: [u8; 16]) -> bool {
    ip == IPV6_UNSPECIFIED
        || ip == IPV6_LOOPBACK
        || v4_mapped(ip).is_some_and(is_loopback_or_any_v4)
}

fn is_loopback_or_any(addr: Addr) -> bool {
    match addr {
        Addr::Inet4 { ip, .. } => is_loopback_or_any_v4(ip),
        Addr::Inet6 { ip, .. } => is_loopback_or_any_v6(ip),
        _ => false,
    }
}

fn concrete_v4(ip: [u8; 4]) -> [u8; 4] {
    if ip == [0, 0, 0, 0] {
        [127, 0, 0, 1]
    } else {
        ip
    }
}

fn concrete_v6(ip: [u8; 16]) -> [u8; 16] {
    if ip == IPV6_UNSPECIFIED {
        IPV6_LOOPBACK
    } else if let Some(v4) = v4_mapped(ip) {
        to_v4_mapped(concrete_v4(v4))
    } else {
        ip
    }
}

fn v4_matches(listener: [u8; 4], target: [u8; 4]) -> bool {
    listener == [0, 0, 0, 0] || listener == target || (target == [0, 0, 0, 0] && listener[0] == 127)
}

fn inet_listener_matches(listener: Addr, v6only: bool, target: Addr) -> bool {
    match (listener, target) {
        (Addr::Inet4 { ip: lip, port: lp }, Addr::Inet4 { ip: tip, port: tp }) => {
            lp != 0 && lp == tp && v4_matches(lip, tip)
        }
        (Addr::Inet6 { ip: lip, port: lp }, Addr::Inet6 { ip: tip, port: tp }) => {
            if lp == 0 || lp != tp {
                return false;
            }
            if lip == IPV6_UNSPECIFIED {
                // `::` with `IPV6_V6ONLY` refuses IPv4-mapped targets.
                return !v6only || v4_mapped(tip).is_none();
            }
            lip == tip
                || (tip == IPV6_UNSPECIFIED && lip == IPV6_LOOPBACK)
                || match (v4_mapped(lip), v4_mapped(tip)) {
                    (Some(l4), Some(t4)) => v4_matches(l4, t4),
                    _ => false,
                }
        }
        (Addr::Inet6 { ip: lip, port: lp }, Addr::Inet4 { ip: tip, port: tp }) => {
            if lp == 0 || lp != tp || v6only {
                return false;
            }
            lip == IPV6_UNSPECIFIED || v4_mapped(lip).is_some_and(|l4| v4_matches(l4, tip))
        }
        (Addr::Inet4 { ip: lip, port: lp }, Addr::Inet6 { ip: tip, port: tp }) => {
            lp != 0 && lp == tp && v4_mapped(tip).is_some_and(|t4| v4_matches(lip, t4))
        }
        _ => false,
    }
}

fn inet_binds_conflict(
    existing: Addr,
    existing_v6only: bool,
    candidate: Addr,
    cand_v6only: bool,
) -> bool {
    match (existing, candidate) {
        (Addr::Inet4 { ip: a, port: pa }, Addr::Inet4 { ip: b, port: pb }) => {
            pa == pb && (a == [0, 0, 0, 0] || b == [0, 0, 0, 0] || a == b)
        }
        (Addr::Inet6 { ip: a, port: pa }, Addr::Inet6 { ip: b, port: pb }) => {
            pa == pb && (a == IPV6_UNSPECIFIED || b == IPV6_UNSPECIFIED || a == b)
        }
        (Addr::Inet6 { ip: a, port: pa }, Addr::Inet4 { ip: b, port: pb }) => {
            pa == pb
                && !existing_v6only
                && (a == IPV6_UNSPECIFIED
                    || v4_mapped(a)
                        .is_some_and(|a4| a4 == [0, 0, 0, 0] || b == [0, 0, 0, 0] || a4 == b))
        }
        (Addr::Inet4 { ip: a, port: pa }, Addr::Inet6 { ip: b, port: pb }) => {
            pa == pb
                && !cand_v6only
                && (b == IPV6_UNSPECIFIED
                    || v4_mapped(b)
                        .is_some_and(|b4| a == [0, 0, 0, 0] || b4 == [0, 0, 0, 0] || a == b4))
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Endpoint {
    domain: u8,
    name: Addr,
    node: Option<belljar_image::Number>,
    owns_bind: bool,
    v6only: bool,
    limit: u16,
    count: u16,
    // The listener points at the first queued Peer index in `self.peers`.
    next: Option<u8>,
}

impl Endpoint {
    pub(crate) const EMPTY: Self = Self {
        domain: 0,
        name: Addr::None,
        node: None,
        owns_bind: false,
        v6only: false,
        limit: 0,
        count: 0,
        next: None,
    };

    pub(crate) fn for_domain(domain: u8) -> Self {
        Self {
            domain,
            ..Self::EMPTY
        }
    }

    pub(crate) fn bound(&self) -> bool {
        self.node.is_some() || matches!(self.name, Addr::Inet4 { .. } | Addr::Inet6 { .. })
    }

    pub(crate) fn pending(&self) -> Option<bool> {
        (self.limit != 0).then_some(self.next.is_some())
    }
}

/// One end of a connected local stream (Unix or in-guest loopback TCP), stored outside the
/// 64-slot host link table so up to 128 concurrent local connections may stay open at once.
#[derive(Clone, Copy)]
pub(crate) struct Peer {
    domain: u8,
    name: Addr,
    peer: Addr,
    // Next queued Peer on the listener before accept.
    next: Option<u8>,
    rx: u16,
    tx: u16,
}

impl Peer {
    pub(crate) const EMPTY: Self = Self {
        domain: 0,
        name: Addr::None,
        peer: Addr::None,
        next: None,
        rx: 0,
        tx: 0,
    };

    pub(crate) fn domain(&self) -> u8 {
        self.domain
    }

    fn stream(&self, id: u8) -> Slot {
        Slot::Socket {
            local: Some(id),
            rx: self.rx,
            tx: self.tx,
            shut: 0,
        }
    }
}

impl<M: Memory> Sentry<'_, M> {
    fn unix_address(&self, addr: u64, len: u64) -> Result<Name, i64> {
        if !(3..=110).contains(&len) {
            return Err(errno::EINVAL);
        }
        let bytes = self.mem.bytes(addr, len as usize).ok_or(errno::EFAULT)?;
        if bytes[..2] != [1, 0] {
            return Err(errno::EINVAL);
        }
        let raw = &bytes[2..];
        let n = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        if n == 0 {
            return Err(errno::ENOTSUP);
        }
        let mut name = Name::EMPTY;
        name.path[..n].copy_from_slice(&raw[..n]);
        name.len = n as u8;
        Ok(name)
    }

    fn inet_address(&self, domain: u8, addr: u64, len: u64) -> Result<Addr, i64> {
        match domain {
            AF_INET => {
                if len < 16 {
                    return Err(errno::EINVAL);
                }
                let bytes = self.mem.bytes(addr, 16).ok_or(errno::EFAULT)?;
                let family = u16::from_le_bytes([bytes[0], bytes[1]]);
                if family != u16::from(AF_INET) {
                    return Err(EAFNOSUPPORT);
                }
                let port = u16::from_be_bytes([bytes[2], bytes[3]]);
                let ip = [bytes[4], bytes[5], bytes[6], bytes[7]];
                Ok(Addr::Inet4 { ip, port })
            }
            AF_INET6 => {
                if len < 28 {
                    return Err(errno::EINVAL);
                }
                let bytes = self.mem.bytes(addr, 28).ok_or(errno::EFAULT)?;
                let family = u16::from_le_bytes([bytes[0], bytes[1]]);
                if family != u16::from(AF_INET6) {
                    return Err(EAFNOSUPPORT);
                }
                let port = u16::from_be_bytes([bytes[2], bytes[3]]);
                let mut ip = [0u8; 16];
                ip.copy_from_slice(&bytes[8..24]);
                Ok(Addr::Inet6 { ip, port })
            }
            _ => Err(EAFNOSUPPORT),
        }
    }

    fn peer_used(&self, id: usize) -> bool {
        self.links.peer_used[id >> 6] & (1u64 << (id & 63)) != 0
    }

    fn alloc_two_peers(&mut self) -> Option<(u8, u8)> {
        let mut first = None;
        for (word_idx, &word) in self.links.peer_used.iter().enumerate() {
            let mut free = !word;
            while free != 0 {
                let bit = free.trailing_zeros() as usize;
                let id = (word_idx * 64 + bit) as u8;
                if let Some(a) = first {
                    self.links.peer_used[(a as usize) >> 6] |= 1u64 << ((a as usize) & 63);
                    self.links.peer_used[word_idx] |= 1u64 << bit;
                    return Some((a, id));
                }
                first = Some(id);
                free &= free - 1;
            }
        }
        None
    }

    fn free_peer(&mut self, id: u8) {
        let idx = id as usize;
        self.links.peer_used[idx >> 6] &= !(1u64 << (idx & 63));
        self.peers[idx] = Peer::EMPTY;
    }

    fn port_in_use(&self, port: u16) -> bool {
        let has_port = |addr: Addr| {
            matches!(
                addr,
                Addr::Inet4 { port: p, .. } | Addr::Inet6 { port: p, .. } if p == port
            )
        };
        if self
            .unix
            .iter()
            .enumerate()
            .any(|(i, e)| self.links.used & (1 << i) != 0 && has_port(e.name))
        {
            return true;
        }
        self.peers
            .iter()
            .enumerate()
            .any(|(i, p)| self.peer_used(i) && has_port(p.name))
    }

    fn pick_ephemeral_port(&mut self) -> Result<u16, i64> {
        let start = self.links.next_port;
        for offset in 0..EPHEMERAL_COUNT {
            let candidate = EPHEMERAL_START + ((start.wrapping_add(offset)) % EPHEMERAL_COUNT);
            if !self.port_in_use(candidate) {
                self.links.next_port =
                    (start.wrapping_add(offset).wrapping_add(1)) % EPHEMERAL_COUNT;
                return Ok(candidate);
            }
        }
        Err(EADDRINUSE)
    }

    pub(crate) fn local_name(&mut self, id: u8, addr: u64, len: u64) -> i64 {
        let endpoint = self.unix[id as usize];
        self.write_local_addr(endpoint.domain, endpoint.name, addr, len)
    }

    pub(crate) fn peer_name(&mut self, id: u8, peer: bool, addr: u64, len: u64) -> i64 {
        let entry = self.peers[id as usize];
        let selected = if peer { entry.peer } else { entry.name };
        self.write_local_addr(entry.domain, selected, addr, len)
    }

    fn write_local_addr(&mut self, domain: u8, selected: Addr, addr: u64, len: u64) -> i64 {
        let Some(given) = self.mem.bytes(len, 4) else {
            return -errno::EFAULT;
        };
        let room = i32::from_le_bytes(given.try_into().unwrap_or_default());
        if room < 0 {
            return -errno::EINVAL;
        }
        let mut bytes = [0u8; NAME_MAX + 3];
        let size = match selected {
            Addr::Unix(name) => {
                bytes[0] = AF_UNIX;
                let end = 2 + name.len as usize;
                bytes[2..end].copy_from_slice(name.bytes());
                end + usize::from(name.len != 0)
            }
            Addr::Inet4 { ip, port } => {
                bytes[0..2].copy_from_slice(&u16::from(AF_INET).to_le_bytes());
                bytes[2..4].copy_from_slice(&port.to_be_bytes());
                bytes[4..8].copy_from_slice(&ip);
                16
            }
            Addr::Inet6 { ip, port } => {
                bytes[0..2].copy_from_slice(&u16::from(AF_INET6).to_le_bytes());
                bytes[2..4].copy_from_slice(&port.to_be_bytes());
                bytes[8..24].copy_from_slice(&ip);
                28
            }
            Addr::None => match domain {
                AF_INET => {
                    bytes[0..2].copy_from_slice(&u16::from(AF_INET).to_le_bytes());
                    16
                }
                AF_INET6 => {
                    bytes[0..2].copy_from_slice(&u16::from(AF_INET6).to_le_bytes());
                    28
                }
                _ => {
                    bytes[0] = AF_UNIX;
                    2
                }
            },
        };
        let n = size.min(room as usize);
        if n != 0 {
            let Some(out) = self.mem.bytes_mut(addr, n) else {
                return -errno::EFAULT;
            };
            out.copy_from_slice(&bytes[..n]);
        }
        let Some(out) = self.mem.bytes_mut(len, 4) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&(size as u32).to_le_bytes());
        0
    }

    pub(crate) fn local_call(
        &mut self,
        id: u8,
        domain: u8,
        d: usize,
        nonblock: bool,
        call: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        let i = id as usize;
        Some(match call {
            nr::BIND if self.unix[i].bound() => Step::Return(-errno::EINVAL),
            nr::BIND if domain == AF_UNIX => {
                let name = match self.unix_address(a[1], a[2]) {
                    Ok(n) => n,
                    Err(e) => return Some(Step::Return(-e)),
                };
                match self.bind_node(name.bytes()) {
                    Ok(node) => {
                        self.unix[i].node = Some(node);
                        self.unix[i].name = Addr::Unix(name);
                        self.unix[i].owns_bind = true;
                        Step::Return(0)
                    }
                    Err(Flow::Err(e)) => Step::Return(-e),
                    Err(Flow::Spill { first, count }) => Step::Spill { first, count },
                    Err(Flow::Fifo(_)) => Step::Return(-errno::EINVAL),
                }
            }
            nr::BIND => {
                let parsed = match self.inet_address(domain, a[1], a[2]) {
                    Ok(addr) => addr,
                    Err(e) => return Some(Step::Return(-e)),
                };
                if !is_loopback_or_any(parsed) {
                    return Some(Step::Return(-EADDRNOTAVAIL));
                }
                let bound = match parsed {
                    Addr::Inet4 { ip, port } => {
                        let port = if port == 0 {
                            match self.pick_ephemeral_port() {
                                Ok(p) => p,
                                Err(e) => return Some(Step::Return(-e)),
                            }
                        } else {
                            port
                        };
                        Addr::Inet4 { ip, port }
                    }
                    Addr::Inet6 { ip, port } => {
                        let port = if port == 0 {
                            match self.pick_ephemeral_port() {
                                Ok(p) => p,
                                Err(e) => return Some(Step::Return(-e)),
                            }
                        } else {
                            port
                        };
                        Addr::Inet6 { ip, port }
                    }
                    _ => return Some(Step::Return(-errno::EINVAL)),
                };
                let v6only = self.unix[i].v6only;
                let conflict = self.unix.iter().enumerate().any(|(j, e)| {
                    j != i
                        && self.links.used & (1 << j) != 0
                        && e.owns_bind
                        && inet_binds_conflict(e.name, e.v6only, bound, v6only)
                });
                if conflict {
                    return Some(Step::Return(-EADDRINUSE));
                }
                self.unix[i].name = bound;
                self.unix[i].owns_bind = true;
                Step::Return(0)
            }
            nr::LISTEN if !self.unix[i].bound() && domain == AF_UNIX => {
                Step::Return(-errno::EINVAL)
            }
            nr::LISTEN => {
                if !self.unix[i].bound() {
                    let port = match self.pick_ephemeral_port() {
                        Ok(p) => p,
                        Err(e) => return Some(Step::Return(-e)),
                    };
                    self.unix[i].name = match domain {
                        AF_INET => Addr::Inet4 {
                            ip: [0, 0, 0, 0],
                            port,
                        },
                        AF_INET6 => Addr::Inet6 {
                            ip: IPV6_UNSPECIFIED,
                            port,
                        },
                        _ => return Some(Step::Return(-errno::EINVAL)),
                    };
                    self.unix[i].owns_bind = true;
                }
                // Linux permits one connection beyond the requested backlog.
                self.unix[i].limit = (a[1] as u32).min(LOCAL_PEERS as u32) as u16 + 1;
                self.any_changed();
                Step::Return(0)
            }
            nr::ACCEPT | nr::ACCEPT4 => {
                let flags = if call == nr::ACCEPT { 0 } else { a[3] };
                self.accept_local(i, nonblock, a[1], a[2], flags)
            }
            nr::CONNECT if self.unix[i].limit != 0 => Step::Return(-errno::EINVAL),
            nr::CONNECT if domain == AF_UNIX => {
                let target = match self.unix_address(a[1], a[2]) {
                    Ok(name) => self.local_listener(name.bytes()),
                    Err(e) => Err(e),
                };
                match target {
                    Ok(listener) => self.connect_local(id, d, listener, nonblock),
                    // Only an absent name or an abstract address may use the existing port.
                    Err(errno::ENOENT | errno::ENOTSUP)
                        if self.mem.boundary_open() && !self.unix[i].bound() =>
                    {
                        return None;
                    }
                    Err(e) => Step::Return(-e),
                }
            }
            nr::CONNECT => {
                let target = match self.inet_address(domain, a[1], a[2]) {
                    Ok(addr) => addr,
                    Err(e) => return Some(Step::Return(-e)),
                };
                if let Some(listener) = self.local_inet_listener(target) {
                    self.connect_local_inet(id, d, listener, target, nonblock)
                } else if self.mem.boundary_open() && !self.unix[i].bound() {
                    return None;
                } else if is_loopback_or_any(target) {
                    Step::Return(-ECONNREFUSED)
                } else {
                    Step::Return(-errno::EACCES)
                }
            }
            nr::GETSOCKNAME => Step::Return(self.local_name(id, a[1], a[2])),
            nr::SETSOCKOPT if domain == AF_INET6 && a[1] == IPPROTO_IPV6 && a[2] == IPV6_V6ONLY => {
                if a[4] < 4 {
                    return Some(Step::Return(-errno::EINVAL));
                }
                let Some(val) = self.mem.bytes(a[3], 4) else {
                    return Some(Step::Return(-errno::EFAULT));
                };
                let flag = i32::from_le_bytes([val[0], val[1], val[2], val[3]]);
                self.unix[i].v6only = flag != 0;
                Step::Return(0)
            }
            nr::GETSOCKOPT if a[1] == SOL_SOCKET && a[2] == SO_ACCEPTCONN => {
                let value = u32::from(self.unix[i].limit != 0);
                Step::Return(self.write_sockopt_u32(value, a[3], a[4]))
            }
            nr::GETSOCKOPT if domain == AF_INET6 && a[1] == IPPROTO_IPV6 && a[2] == IPV6_V6ONLY => {
                let value = u32::from(self.unix[i].v6only);
                Step::Return(self.write_sockopt_u32(value, a[3], a[4]))
            }
            _ => return None,
        })
    }

    fn write_sockopt_u32(&mut self, value: u32, out: u64, lenp: u64) -> i64 {
        let Some(len) = self
            .mem
            .bytes(lenp, 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        else {
            return -errno::EFAULT;
        };
        if len < 4 {
            return -errno::EINVAL;
        }
        match self.mem.bytes_mut(out, 4) {
            Some(at) => at.copy_from_slice(&value.to_le_bytes()),
            None => return -errno::EFAULT,
        }
        match self.mem.bytes_mut(lenp, 4) {
            Some(at) => at.copy_from_slice(&4u32.to_le_bytes()),
            None => return -errno::EFAULT,
        }
        0
    }

    fn local_listener(&self, raw: &[u8]) -> Result<usize, i64> {
        let mut path = PathBuf::root();
        let found = self.lookup_raw_in_layer(flags::AT_FDCWD, raw, true, &mut path)?;
        let node = found.stat.ok_or(errno::ENOENT)?.number;
        self.unix
            .iter()
            .enumerate()
            .position(|(i, e)| {
                self.links.used & (1 << i) != 0 && e.node == Some(node) && e.limit != 0
            })
            .ok_or(ECONNREFUSED)
    }

    fn local_inet_listener(&self, target: Addr) -> Option<usize> {
        self.unix.iter().enumerate().position(|(i, e)| {
            self.links.used & (1 << i) != 0
                && e.limit != 0
                && inet_listener_matches(e.name, e.v6only, target)
        })
    }

    fn queue_changed(&mut self, listener: usize) {
        self.links.seq[listener] = self.links.seq[listener].wrapping_add(1);
        self.any_changed();
    }

    fn connect_local(&mut self, id: u8, d: usize, listener: usize, nonblock: bool) -> Step {
        let client_name = self.unix[id as usize].name;
        let server_name = self.unix[listener].name;
        self.connect_local_pair(
            id,
            d,
            listener,
            nonblock,
            client_name,
            server_name,
            server_name,
            client_name,
        )
    }

    fn connect_local_inet(
        &mut self,
        id: u8,
        d: usize,
        listener: usize,
        target: Addr,
        nonblock: bool,
    ) -> Step {
        let i = id as usize;
        let client_domain = self.unix[i].domain;
        let listener_domain = self.unix[listener].domain;

        // Concrete peer address as seen by the client (in the client's family).
        let client_peer = match target {
            Addr::Inet4 { ip, port } => Addr::Inet4 {
                ip: concrete_v4(ip),
                port,
            },
            Addr::Inet6 { ip, port } => Addr::Inet6 {
                ip: concrete_v6(ip),
                port,
            },
            other => other,
        };

        // Ensure the client has a concrete local address with an ephemeral port.
        let client_name = match self.unix[i].name {
            Addr::Inet4 { ip, port } => Addr::Inet4 {
                ip: concrete_v4(ip),
                port,
            },
            Addr::Inet6 { ip, port } => Addr::Inet6 {
                ip: concrete_v6(ip),
                port,
            },
            _ => {
                let port = match self.pick_ephemeral_port() {
                    Ok(p) => p,
                    Err(e) => return Step::Return(-e),
                };
                match client_domain {
                    AF_INET => Addr::Inet4 {
                        ip: [127, 0, 0, 1],
                        port,
                    },
                    AF_INET6 => Addr::Inet6 {
                        ip: match client_peer {
                            Addr::Inet6 { ip, .. } if v4_mapped(ip).is_some() => {
                                to_v4_mapped([127, 0, 0, 1])
                            }
                            _ => IPV6_LOOPBACK,
                        },
                        port,
                    },
                    _ => Addr::None,
                }
            }
        };

        // Convert local/peer addresses to the listener's address family for the accepted socket.
        let convert = |addr: Addr, family: u8| match (addr, family) {
            (Addr::Inet4 { ip, port }, AF_INET6) => Addr::Inet6 {
                ip: to_v4_mapped(ip),
                port,
            },
            (Addr::Inet6 { ip, port }, AF_INET) => Addr::Inet4 {
                ip: v4_mapped(ip).unwrap_or([127, 0, 0, 1]),
                port,
            },
            (other, _) => other,
        };
        let server_name = convert(client_peer, listener_domain);
        let server_peer = convert(client_name, listener_domain);

        self.connect_local_pair(
            id,
            d,
            listener,
            nonblock,
            client_name,
            client_peer,
            server_name,
            server_peer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_local_pair(
        &mut self,
        id: u8,
        d: usize,
        listener: usize,
        nonblock: bool,
        client_name: Addr,
        client_peer: Addr,
        server_name: Addr,
        server_peer: Addr,
    ) -> Step {
        let i = id as usize;
        if self.unix[listener].count >= self.unix[listener].limit {
            return self.wait_local(nonblock);
        }
        let Some((rx, tx)) = self.two_free_pipes() else {
            return Step::Return(-23);
        };
        let Some((cli_id, srv_id)) = self.alloc_two_peers() else {
            return Step::Return(-errno::EMFILE);
        };
        if !self.mem.back_pipe(rx) || !self.mem.back_pipe(tx) {
            self.free_peer(cli_id);
            self.free_peer(srv_id);
            return Step::Return(-errno::ENOMEM);
        }
        self.start_pipe(rx);
        self.start_pipe(tx);
        let client_domain = self.unix[i].domain;
        let server_domain = self.unix[listener].domain;
        self.peers[cli_id as usize] = Peer {
            domain: client_domain,
            name: client_name,
            peer: client_peer,
            next: None,
            rx: rx as u16,
            tx: tx as u16,
        };
        self.peers[srv_id as usize] = Peer {
            domain: server_domain,
            name: server_name,
            peer: server_peer,
            next: None,
            rx: tx as u16,
            tx: rx as u16,
        };
        // Connected local streams no longer occupy a host link slot.
        self.links.used &= !(1 << id);
        self.unix[i] = Endpoint::EMPTY;
        self.descs[d].slot = self.peers[cli_id as usize].stream(cli_id);
        if let Some(mut tail) = self.unix[listener].next {
            while let Some(next) = self.peers[tail as usize].next {
                tail = next;
            }
            self.peers[tail as usize].next = Some(srv_id);
        } else {
            self.unix[listener].next = Some(srv_id);
        }
        self.unix[listener].count += 1;
        self.queue_changed(listener);
        Step::Return(0)
    }

    fn wait_local(&mut self, nonblock: bool) -> Step {
        if nonblock {
            Step::Return(-errno::EAGAIN)
        } else {
            self.poll_wait(None)
        }
    }

    fn accept_local(&mut self, i: usize, nonblock: bool, addr: u64, len: u64, flags: u64) -> Step {
        if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 || self.unix[i].limit == 0 {
            return Step::Return(-errno::EINVAL);
        }
        let Some(peer_id) = self.unix[i].next else {
            return self.wait_local(nonblock);
        };
        let Ok((fd, d)) = self.reserve(0) else {
            return Step::Return(-errno::EMFILE);
        };
        if addr != 0 {
            let result = self.peer_name(peer_id, true, addr, len);
            if result != 0 {
                return Step::Return(result);
            }
        }
        self.unix[i].next = self.peers[peer_id as usize].next.take();
        self.unix[i].count -= 1;
        self.place(fd, d, self.peers[peer_id as usize].stream(peer_id));
        self.descs[d].nonblock = flags & O_NONBLOCK != 0;
        self.mark_cloexec(fd as i64, flags & O_CLOEXEC != 0);
        self.queue_changed(i);
        Step::Return(fd as i64)
    }

    pub(crate) fn release_local(&mut self, id: u8) {
        let mut pending = self.unix[id as usize].next;
        while let Some(queued) = pending {
            let end = self.peers[queued as usize];
            self.socket_closed(end.rx, end.tx, 0);
            self.free_peer(queued);
            pending = end.next;
        }
        self.links.used &= !(1 << id);
        self.unix[id as usize] = Endpoint::EMPTY;
        self.any_changed();
    }

    pub(crate) fn release_local_peer(&mut self, id: u8) {
        self.free_peer(id);
        self.any_changed();
    }
}
