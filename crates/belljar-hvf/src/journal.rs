//! Bounded, private socket transcripts for one guest thread.
use crate::links::{ProgramMemory, gather, write_program};
use belljar::Error;
use belljar_linux::link::op;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const MAX_CALLS: usize = 4096;
const MAX_BYTES: usize = 8 << 20;

fn mismatch() -> Error {
    Error::Host {
        call: "boundary log mismatch",
    }
}

/// Private in-memory record of a guest's socket calls. Contains potentially
/// sensitive request and response bytes. Give it only to the same workload.
/// At most 4096 calls and 8 MiB of payload per recording.
#[derive(Default)]
pub struct BoundaryLog {
    identity: Option<([u8; 32], [u8; 32])>,
    calls: Arc<Vec<Call>>,
}

impl BoundaryLog {
    pub(crate) fn replay(&self) -> Journal {
        Journal {
            log: Self {
                identity: self.identity,
                calls: self.calls.clone(),
            },
            next: Some(0),
            bytes: 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct Journal {
    log: BoundaryLog,
    next: Option<usize>,
    bytes: usize,
}

#[derive(PartialEq)]
pub(crate) struct Request {
    code: u64,
    args: [u64; 5],
    input: Vec<u8>,
}

struct Call {
    request: Request,
    answer: i64,
    output: Vec<u8>,
}

impl Request {
    pub(crate) fn read(code: u64, args: [u64; 5], mem: &dyn ProgramMemory) -> Result<Self, Error> {
        let input = match code {
            op::CONNECT | op::SEND if args[2] <= 1 << 20 => mem.read(args[1], args[2]),
            op::WRITEV => gather(args[1], args[2], mem),
            op::RECV | op::WAIT | op::SHUTDOWN | op::CLOSE | op::READY | op::WAITING => {
                Some(Vec::new())
            }
            _ => {
                return Err(Error::Host {
                    call: "unsupported boundary log operation",
                });
            }
        }
        .ok_or_else(mismatch)?;
        Ok(Self { code, args, input })
    }
}

impl Journal {
    pub(crate) fn bind(&mut self, program: &[u8], image: [u8; 32]) -> Result<(), Error> {
        let key = Some((Sha256::digest(program).into(), image));
        if self.next.is_some() && self.log.identity != key {
            return Err(mismatch());
        }
        self.log.identity = key;
        Ok(())
    }

    pub(crate) fn answer(
        &mut self,
        request: &Request,
        mem: &dyn ProgramMemory,
    ) -> Result<Option<i64>, Error> {
        let Some(next) = &mut self.next else {
            if self.log.calls.len() >= MAX_CALLS || self.bytes + request.input.len() > MAX_BYTES {
                return Err(Error::Host {
                    call: "boundary log full",
                });
            }
            return Ok(None);
        };
        let call = self.log.calls.get(*next).ok_or_else(mismatch)?;
        if call.request != *request {
            return Err(mismatch());
        }
        if !call.output.is_empty() {
            write_program(mem, request.args[1], &call.output).ok_or_else(mismatch)?;
        }
        *next += 1;
        Ok(Some(call.answer))
    }

    pub(crate) fn record(
        &mut self,
        request: Request,
        answer: i64,
        mem: &dyn ProgramMemory,
    ) -> Result<(), Error> {
        let output = if request.code == op::RECV && answer > 0 {
            mem.read(request.args[1], answer as u64)
                .ok_or_else(mismatch)?
        } else {
            Vec::new()
        };
        self.bytes += request.input.len() + output.len();
        if self.bytes > MAX_BYTES {
            return Err(Error::Host {
                call: "boundary log full",
            });
        }
        Arc::get_mut(&mut self.log.calls)
            .expect("private recording")
            .push(Call {
                request,
                answer,
                output,
            });
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<BoundaryLog, Error> {
        if self.next.is_some_and(|n| n != self.log.calls.len()) {
            return Err(mismatch());
        }
        Ok(self.log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bytes(u8);

    impl ProgramMemory for Bytes {
        fn read(&self, _: u64, len: u64) -> Option<Vec<u8>> {
            Some(vec![self.0; len as usize])
        }

        fn places(&self, _: u64, _: u64) -> Option<Vec<(*mut u8, usize)>> {
            panic!("a send must never write guest memory")
        }
    }

    #[test]
    fn replay_requires_the_bound_program_image_and_exact_sent_bytes() {
        let mut live = Journal::default();
        live.bind(b"task", [1; 32]).unwrap();
        let send = |byte| Request::read(op::SEND, [3, 0, 1, 0, 0], &Bytes(byte)).unwrap();
        live.record(send(7), 1, &Bytes(7)).unwrap();
        let log = live.finish().unwrap();
        assert!(log.replay().bind(b"other", [1; 32]).is_err());
        assert!(log.replay().bind(b"task", [2; 32]).is_err());
        assert!(log.replay().finish().is_err());
        let mut replay = log.replay();
        replay.bind(b"task", [1; 32]).unwrap();
        assert!(replay.answer(&send(8), &Bytes(8)).is_err());
        assert_eq!(replay.answer(&send(7), &Bytes(7)).unwrap(), Some(1));
        assert!(replay.answer(&send(7), &Bytes(7)).is_err());
        replay.finish().unwrap();
    }

    #[test]
    fn a_full_journal_stops_before_the_next_send() {
        let mut live = Journal::default();
        let send = || Request::read(op::SEND, [3, 0, 1, 0, 0], &Bytes(1)).unwrap();
        live.bytes = MAX_BYTES;
        assert!(live.answer(&send(), &Bytes(1)).is_err());
        live.bytes = 0;
        for _ in 0..MAX_CALLS {
            live.record(send(), 1, &Bytes(1)).unwrap();
        }
        assert!(live.answer(&send(), &Bytes(1)).is_err());
    }
}
