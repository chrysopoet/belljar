# The Linux tools the container tests of carboy-erofs run, pinned by version (ADR cswv).
# Built by tests/mount.rs when the image is missing, with
#   docker build -t carboy-erofs-check:1 crates/carboy-erofs/tests/container
# Alpine 3.23 has erofs-utils 1.8.10: the spike used mkfs.erofs 1.9.4 as its reference.
# losetup is util-linux's: BusyBox's has no --show.
FROM alpine:3.23.8
RUN apk add --no-cache erofs-utils=1.8.10-r1 losetup=2.41.6-r1
