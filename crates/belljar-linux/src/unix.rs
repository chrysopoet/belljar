//! Pathname streams in the world's layer. Link numbers name both bound sockets
//! and the two ends of a connection. A queued end owns its pipes before accept.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::layer::{Flow, PathBuf};
use crate::{Memory, Sentry, Slot, Step, errno, flags, nr};

const ECONNREFUSED: i64 = 111;
const NAME_MAX: usize = 108;

#[derive(Clone, Copy)]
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

#[derive(Clone, Copy)]
pub(crate) struct Endpoint {
    name: Name,
    peer: Name,
    node: Option<belljar_image::Number>,
    limit: u8,
    count: u8,
    // The listener points at the first queued end, each end at the next.
    next: Option<u8>,
    rx: u16,
    tx: u16,
}

impl Endpoint {
    pub(crate) const EMPTY: Self = Self {
        name: Name::EMPTY,
        peer: Name::EMPTY,
        node: None,
        limit: 0,
        count: 0,
        next: None,
        rx: 0,
        tx: 0,
    };

    pub(crate) fn bound(&self) -> bool {
        self.node.is_some()
    }

    pub(crate) fn pending(&self) -> Option<bool> {
        (self.limit != 0).then_some(self.next.is_some())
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

    pub(crate) fn local_name(&mut self, id: u8, peer: bool, addr: u64, len: u64) -> i64 {
        let endpoint = &self.unix[id as usize];
        let name = if peer { endpoint.peer } else { endpoint.name };
        let Some(given) = self.mem.bytes(len, 4) else {
            return -errno::EFAULT;
        };
        let room = i32::from_le_bytes(given.try_into().unwrap_or_default());
        if room < 0 {
            return -errno::EINVAL;
        }
        let mut bytes = [0; NAME_MAX + 3];
        bytes[0] = 1;
        let end = 2 + name.len as usize;
        bytes[2..end].copy_from_slice(name.bytes());
        let size = end + usize::from(name.len != 0);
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
        d: usize,
        nonblock: bool,
        call: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        let i = id as usize;
        Some(match call {
            nr::BIND if self.unix[i].bound() => Step::Return(-errno::EINVAL),
            nr::BIND => {
                let name = match self.unix_address(a[1], a[2]) {
                    Ok(n) => n,
                    Err(e) => return Some(Step::Return(-e)),
                };
                match self.bind_node(name.bytes()) {
                    Ok(node) => {
                        self.unix[i].node = Some(node);
                        self.unix[i].name = name;
                        Step::Return(0)
                    }
                    Err(Flow::Err(e)) => Step::Return(-e),
                    Err(Flow::Spill { first, count }) => Step::Spill { first, count },
                    Err(Flow::Fifo(_)) => Step::Return(-errno::EINVAL),
                }
            }
            nr::LISTEN if !self.unix[i].bound() => Step::Return(-errno::EINVAL),
            nr::LISTEN => {
                // Linux permits one connection beyond the requested backlog.
                self.unix[i].limit = (a[1] as u32).min(crate::link::LINKS as u32) as u8 + 1;
                self.any_changed();
                Step::Return(0)
            }
            nr::ACCEPT | nr::ACCEPT4 => {
                let flags = if call == nr::ACCEPT { 0 } else { a[3] };
                self.accept_local(i, nonblock, a[1], a[2], flags)
            }
            nr::CONNECT if self.unix[i].limit != 0 => Step::Return(-errno::EINVAL),
            nr::CONNECT => {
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
            nr::GETSOCKNAME => Step::Return(self.local_name(id, false, a[1], a[2])),
            _ => return None,
        })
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

    fn queue_changed(&mut self, listener: usize) {
        self.links.seq[listener] = self.links.seq[listener].wrapping_add(1);
        self.any_changed();
    }

    fn connect_local(&mut self, id: u8, d: usize, listener: usize, nonblock: bool) -> Step {
        let i = id as usize;
        if self.unix[listener].count >= self.unix[listener].limit {
            return self.wait_local(nonblock);
        }
        let free = !self.links.used;
        if free == 0 {
            return Step::Return(-errno::EMFILE);
        }
        let Some((rx, tx)) = self.two_free_pipes() else {
            return Step::Return(-23);
        };
        if !self.mem.back_pipe(rx) || !self.mem.back_pipe(tx) {
            return Step::Return(-errno::ENOMEM);
        }
        self.start_pipe(rx);
        self.start_pipe(tx);
        let server = free.trailing_zeros() as u8;
        self.links.used |= 1 << server;
        self.unix[server as usize] = Endpoint {
            name: self.unix[listener].name,
            peer: self.unix[i].name,
            rx: tx as u16,
            tx: rx as u16,
            ..Endpoint::EMPTY
        };
        self.unix[i].rx = rx as u16;
        self.unix[i].tx = tx as u16;
        self.unix[i].peer = self.unix[listener].name;
        self.descs[d].slot = self.unix[i].stream(id);
        let mut tail = listener;
        while let Some(next) = self.unix[tail].next {
            tail = next as usize;
        }
        self.unix[tail].next = Some(server);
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
        let Some(id) = self.unix[i].next else {
            return self.wait_local(nonblock);
        };
        let Ok((fd, d)) = self.reserve(0) else {
            return Step::Return(-errno::EMFILE);
        };
        if addr != 0 {
            let result = self.local_name(id, true, addr, len);
            if result != 0 {
                return Step::Return(result);
            }
        }
        self.unix[i].next = self.unix[id as usize].next.take();
        self.unix[i].count -= 1;
        self.place(fd, d, self.unix[id as usize].stream(id));
        self.descs[d].nonblock = flags & O_NONBLOCK != 0;
        self.mark_cloexec(fd as i64, flags & O_CLOEXEC != 0);
        self.queue_changed(i);
        Step::Return(fd as i64)
    }

    pub(crate) fn release_local(&mut self, id: u8) {
        let mut pending = self.unix[id as usize].next;
        while let Some(queued) = pending {
            let end = self.unix[queued as usize];
            self.socket_closed(end.rx, end.tx, 0);
            self.links.used &= !(1 << queued);
            pending = end.next;
        }
        self.links.used &= !(1 << id);
        self.any_changed();
    }
}
