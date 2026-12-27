# belljar (core)

Platform adapters call `preflight` before dispatching a run or snapshot.
It checks cancellation, incompatible options, the presence of the input
files and whether a fresh layer path is occupied, including a dangling
symlink. A resume may use an existing file. Adapters still validate the
opened inputs and create new files exclusively. If several inputs are
invalid, a missing snapshot or occupied layer can now be reported before
image decoding. The scripted platform also requires an image file.

Use `call::Stop` with the actual outcome, input snapshot or platform error.
Only the cancelling owner can supply a deadline, enforced quota or closed
wait graph. A closed graph requires all workers to depend indefinitely on
another worker in the set. Leave the cause unknown for external or timed
wakes. The platform does not discover those dependencies automatically.

On Apple silicon, pass the same world's immutable standalone image, exclusive
fresh layer and result to `belljar_hvf::call::files` before releasing them.
It counts net changed paths once, including deletions, and reports the run's
read and miss counts. An error, pause or missing layer has no such report.
Check `complete_for` with the verified host image digest after every refresh.
An incomplete read set or a changed revision invalidates the report for that
image. Counts alone cannot prove that a particular file was untouched.

What a world is, what a run returns, and the platform port that runs one. No adapter: `belljar-hvf` implements the port.

- `World`: a program, its arguments, an optional image, an optional layer path where its writes are kept (`layer`, a new file; or `resume_layer`, an earlier run's layer over the same image that the world goes on writing, refused as `Error::LayerRefused` when it is not one; [ADR rncn](../../docs/adr/2026-12-10-165922-rncn-layer.md)), an optional `Cancel` (`cancelled_by`), the bytes of its standard input (`input`, then end of file), whether it is deterministic, with a seed (`deterministic(seed)`: the same world gives the same output every time; [ADR h5d2](../../docs/adr/2026-12-14-215112-h5d2-a-deterministic-mode-one-thread-at-a-time-in-a-fixed-order-a.md)), and, for a clone, the snapshot it starts from (`World::clone_of(path)`; [ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)).
- An image with a base ([ADR kpw8](../../docs/adr/2026-12-15-100503-kpw8-an-image-with-a-base-a-world-maps-an-image-and-the-base-it-k.md)): `World::base` gives the image the base carboy keeps its unchanged files' data in; the world sees one tree. An image that names a base and is given none, or another, is `Error::ImageBaseMismatch`. `World::shared`, once for each in the image's order, gives it the whole images it keeps files' data in, such as a root or a toolchain placed at a path, mapped with it and shared by every world over them; images missing, out of order or others are `Error::ImageSharedMismatch`.
- The first program's start ([ADR hf8d](../../docs/adr/2026-12-15-013631-hf8d-the-first-program-s-start-its-environment-its-working-folder.md)): `World::at(path)` names its program by its path in the image, found as `execve` finds it, a `#!` script running its interpreter (else `Error::ProgramNotFound`), `World::env` gives its environment (`NAME=value` entries), `World::dir` its working folder (an absolute path of the image, else the root; a path that is not a folder of the image is `Error::FolderNotFound`), and `World::streams` its standard streams, a `Streams` of the caller's own (`Streams::new(output, error)`, `with_input(input)`; each a `Stream` from an `OwnedFd`, a `File` or a `UnixStream`). With streams, the program's writes reach them as it makes them and `Outcome::output` is empty; a folder given as a stream is `Error::StreamUnusable`.
- Ceilings ([ADR 2qux](../../docs/adr/2026-12-10-105108-2qux-guest-memory.md), [ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md)): `World::memory` sets the most memory a world may use, in whole 2 MiB blocks, which `sysinfo` reports; past it the run ends with `Error::OutOfMemory`. `World::cpus` sets the most processors it is told of; its threads are not held to that many at once.
- Priority ([ADR 77cj](../../docs/adr/2026-12-16-011311-77cj-a-world-s-priority-a-speculative-world-runs-on-what-the-mach.md)): `World::priority` takes a `Priority`: `Normal` (the default) runs the world's threads as the caller's own work, `Utility` below it, and `Background`, for a speculative clone, on what the machine has spare. A world never runs above the thread that runs it.
- Paths that take no write ([ADR rncn](../../docs/adr/2026-12-10-165922-rncn-layer.md)): `World::read_only` names absolute paths of the image, each refusing a change at or under it with `EROFS` as a folder mounted read-only does, while the rest of the layer takes changes. A path that is not absolute, or a list past 2 KiB, is `Error::ReadOnlyPathRefused`.
- A terminal and its signals ([ADR hku3](../../docs/adr/2026-12-15-020854-hku3-a-terminal-the-caller-gives-linux-s-terminal-calls-answered.md)): a terminal given in `Streams` answers Linux's terminal calls on the host's terminal, and is named `/dev/pts/0` ([ADR peee](../../docs/adr/2026-12-15-094745-peee-a-terminal-s-name-dev-pts-0-through-proc-self-fd-its-stat-th.md)). `Signaller` (`send`, `watch`) sends a `TerminalSignal` (`Interrupt`, `Quit`, `WindowChanged`) into the world given it with `World::signalled_by`, to every process of its foreground group, even when the program is computing without calls. A blocked signal stays pending until unmasked.
- `Cancel`: a handle that ends a run from outside it, on Ctrl-C or at a caller's time limit. `cancel()`, `is_cancelled()`, and `watch(f)` for a platform, which calls `f` on a cancel (at once if it was made) until the `Watch` is dropped. A cancelled run is `Error::Cancelled` and leaves no layer file ([ADR qsu9](../../docs/adr/2026-12-11-104134-qsu9-command-line.md)).
- `Outcome`: status, output, exit calls, the read set summary, the ticks the sentry spent, the spills of its layer (`spills`, `spilled_bytes`), and the most memory the world held at once (`peak_memory`, [ADR z6eg](../../docs/adr/2026-12-15-095604-z6eg-a-world-reports-the-most-memory-it-held-at-once-its-pool-blo.md)).
- `trait Platform`: `run(&mut self, &World) -> Result<Outcome, Error>`, and `snapshot(&mut self, &World, &Path) -> Result<Snapshot, Error>`, which runs a world until its program reads standard input with none left and keeps it in a file that clones start from ([ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)).
- `boundary`: the boundary port ([ADR nz4h](../../docs/adr/2026-12-15-002347-nz4h-a-boundary-port-every-crossing-of-a-world-goes-to-the-caller.md)). `World::boundary(port)` gives a world a `Boundary`, whose `decide(&Crossing) -> Decision` answers each crossing: a `Crossing::Connect` with its `Address` (`Inet` or `Unix`), answered with a `Decision::Link` (a connected host stream, from a `UnixStream` or a `TcpStream`) or a `Decision::Refuse` with an errno. A world with no port has `Closed`, which refuses, and makes no socket.
- `Snapshot`: the file's path, its digest, its identity (`checked`), the memory it keeps in bytes, and the output before the wait.
- `Checked` ([ADR a9w2](../../docs/adr/2026-12-16-010014-a9w2-a-fork-costs-the-pages-it-writes-a-snapshot-s-identity-spare.md)): the identity of a snapshot file whose digest was checked, as seven words the platform reads from the file's metadata, with a text form (`Display`, `FromStr`, refused as `CheckedParseError`) a caller passes to another process. `World::checked(identity)` tells a clone's platform the file was checked; a platform that finds the file's identity equal skips reading the whole file, and one that finds it changed checks it whole.
- `Error`: each refusal a caller can act on, with its own variant (`ImageDamaged`, `NotAarch64Program`, `InterpreterNotFound`, `UnknownCall`, `Cancelled`, `NotPaused`, `SnapshotRefused`, `SnapshotMismatch`, `SnapshotOutdated`, ...).

Depends on nothing outside the workspace's `carboy` types it needs. Documented by `cargo doc`.
