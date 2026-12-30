#!/bin/sh
# belljar ADR zyq4, the build gate from packs: before each run, the host's target folder and the
# world's layer are gone, so a build starts cold.  prepare.sh PROJECT
rm -rf "/tmp/belljar-packs/host-target-$1" /tmp/belljar-packs/world.layer
