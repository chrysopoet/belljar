# belljar Go criterion (ADR x397)

`go build` and the program it builds, in a belljar world whose root is potion's userland and Go packs alone: the image potion step 7 makes (`../../potion/step-7/make-root.sh`). Go's programs are static and linked at 0x10000. Run from the belljar checkout, so the runs land in belljar's ledgerbook workspace.

```sh
cd repos/belljar/src
sh ../../../measurements/belljar/go-1/setup.sh     # once: the root image and a signed release belljar
ledgerbook spec run ../../../measurements/belljar/go-1/criterion.toml
```

| Spec | Measurement, group | Checks | Claim |
|---|---|---|---|
| `criterion.toml` | `belljar-go-criterion`, `aarch64` | `go version`, then `go build` of a program with goroutines and `crypto/sha256`, which runs and prints the expected line; 10 runs | x397 c44 |

`go build` has no `-p`: its parallelism follows the CPUs a world is told of, at most 4 (`WORLD_CPUS`, ADR srkc), recorded as the condition `build=default-parallelism`; earlier runs with `-p 4` have no such condition.

## The hot path

`hot-path-start.toml` and `hot-path-gate.toml` are step-6w's start and gate specs with `head` built from `main` (their setups take a ref), for the loop's change to the sentry's backing and to every call. Run them from the belljar checkout, then `ledgerbook compare --measurement belljar-go-1-hot-path-gate --observation wall_time --a head-carboy --b work-carboy`.
