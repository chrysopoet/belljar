# ADR hf8d: The first program's start: its environment, its working folder, and standard streams the caller gives

## Context

- Read on 2026-12-15: a world's first program starts with an empty environment, at the root, with descriptor 0 reading the world's `input` bytes and descriptors 1 and 2 kept together in `Outcome::output`, given when the run ends ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A cancelled run gives no output.
- A sandbox product that runs commands in a world needs what a command line gives: variables, a folder to start in, the error output apart from the output, the output while the command runs, and the output so far of a command it stops. Without them it wraps every command in a shell, which needs `/bin/sh` in the image, and still has no output until the end.
- A link ([ADR nz4h](2026-12-15-002347-nz4h-a-boundary-port-every-crossing-of-a-world-goes-to-the-caller.md)) is a descriptor whose bytes the host reads and writes on a stream of the host, never waiting. A wait on links sleeps in `poll` on the streams and on the thread's waker, so a signal or a cancel cuts it short ([ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md)).
- A world's program is given as its bytes, so a caller that runs a command by its name finds the file itself, and a `#!` script, such as most package managers' commands, cannot be a first program. The sentry's `execve` already finds a program by its path and runs a script's interpreter ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)).
- musl's stdio reads with `readv` into the caller's buffer and its own, and belljar answered no `readv`.

## Decision

- **The program may be named by its path.** `World::at(path)` names a file of the image, absolute or from the working folder, found as `execve` finds it: links followed, an executable file. A `#!` script runs its interpreter, with the interpreter, its one argument and the script's path before the arguments after the first, as Linux orders them, up to Linux's chain of scripts. A path that is none of these is `ProgramNotFound` before the run. Searching `PATH` for a bare name stays the caller's, as it is a C library's and not the kernel's.
- **The environment is the caller's.** `World::env` gives the first program's entries, `NAME=value`, laid out on its first stack as Linux lays out `envp`. The arguments, the environment and the folder's path fit the stack's top block.
- **The working folder is the caller's.** `World::dir` names an absolute path of the image. The host finds it in the image before anything runs, following symbolic links as for an interpreter, and a path that is not a folder of the image is `FolderNotFound`. The host writes the path above the first stack, and the sentry changes to it before the program's first instruction, so `getcwd` and every relative path start there.
- **Standard streams are the caller's streams.** `World::streams` takes a `Streams`: the output and the error output, and the input when the caller gives one (else descriptor 0 reads the `input` bytes). Each becomes link 0, 1 or 2 of the world, connected from the start. The host keeps a copy of each descriptor, makes it non-blocking, and turns off the signal a write to a closed reader raises in the host. A write reaches the stream when the program makes it; nothing is kept in `Outcome::output`.
- **A stream answers as what it is.** A socket answers as a link does. A pipe, a terminal or a file answers as a pipe: `fstat` gives a FIFO, the socket calls are `ENOTSOCK`, a read waits until the stream has bytes or ends, and a write waits until it takes them. A folder is `StreamUnusable` before the run. A terminal's own calls (`TCGETS` and the rest) are not answered here: they stay `ENOTTY`.
- **A wait on a stream is a wait on a link,** so a signal, a timer or the world's cancel ends it, and a cancelled run has already given its output so far to the caller's stream.
- **The caller holds the far ends.** Its reader sees the end of the output once the run is over and its own `Streams` are dropped.
- **A snapshot or a clone with the caller's streams is refused** (`SnapshotRefused`): a clone goes on with its snapshot's descriptors, and a clone with a program's path, an environment or a folder is refused for the same reason.
- **`readv` reads into its first buffer that is not empty,** a short read Linux allows too, so every kind of descriptor answers it as it answers `read`. A table of more than 1,024 entries, or a negative length, is `EINVAL`; a table the program cannot read is `EFAULT`.

## Consequences

**Positive**

- A caller runs a command, a script among them, with its variables, folder and streams, without a shell in the image.
- The output and the error output stay apart, arrive while the program runs, and a stopped run has given its output so far.
- The caller chooses each stream: a pipe, a socket or a file, or the world's bytes and its kept output.

**Negative**

- Each write to a caller's stream is a host call: the ring of [ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md) carries only the kept output.
- The caller's descriptors are made non-blocking, a flag of the open file that its own copies share.
- A terminal is not yet a stream's kind: its calls are `ENOTTY`, so a program on the caller's terminal sees no terminal.
- A program named by its path is copied out of the image before the run, as a program given as bytes is read by its caller.
- A `readv` fills one buffer a call, so a program that wants more makes more calls.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **Forward each write to the host, which writes the caller's stream at once and waits for it.** No link, but a full pipe would hold the vCPU in the host where no signal or cancel reaches it, and a read of the input could not be cut short. Rejected for links, whose waits are already cut short.
- **A port of the caller's that the host calls with each write.** It would copy every write into a callback and need a thread for the input. Rejected: a stream of the host is the narrowest interface, and every kind of stream fits it.
- **Keep the output, and give it in pieces as the run goes.** It needs a second way out of the run besides its outcome, and keeps the output and the error output together. Rejected.
- **Set the environment and the folder with a shell in the image.** That is what a caller did before this decision: it needs `/bin/sh`, and cannot keep the error output apart without writing it to a file. Rejected.
- **The caller reads a script's line and starts its interpreter.** It would copy the sentry's rules for a script into every caller, and get them wrong apart. Rejected: how a program starts is belljar's.
- **`readv` filling every buffer.** It needs the host's answer of each read before the next, and the sentry's steps answer one call with one step. Rejected for the short read, which Linux allows.
