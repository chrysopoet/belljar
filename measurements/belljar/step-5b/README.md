# belljar step 5b: a dynamically linked program runs (ADR 0027, belljar PR #23)

Specs for ledgerbook; run each with `ledgerbook spec run FILE` from `repos/belljar/src`, so the runs go to belljar's workspace. The results are in that store, and in belljar's ADR 0027, belljar PR #23.

| File | What it measures |
|---|---|
| `make-root.sh` | Builds the Debian 13 arm64 root (glibc 2.41) at `/tmp/belljar-5b/root.img`, from the crosscheck Linux image; belljar's opt-in test pins its digest |
| `startup.toml` | `true`, `ls -la` and `git --version` started and run to their end in belljar, and by `docker run` of the source image |
| `calls.toml` | The cost of each kind of file call, before the change (built in a worktree) and after |
| `walk.toml` | The read of ws-100000 in one world, before and after |
