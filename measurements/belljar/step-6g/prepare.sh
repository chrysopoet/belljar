#!/bin/sh
# belljar ADR 0060: before each run the host's target folder and the world's layer are gone, so a
# build starts cold.  prepare.sh PROJECT
rm -rf "/tmp/belljar-0046/host-target-$1"
rm -f /tmp/belljar-6g/world.layer
