# The image the workloads of belljar ADR 0004's last open questions run in: real programs, traced with strace.
FROM rust:1.100.1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends strace git ripgrep && rm -rf /var/lib/apt/lists/* \
    && git config --global safe.directory '*'
