#!/bin/sh
# belljar, organisation ADR 0003 phase 3: the walk's gate on main (ADR 0009, amended by ADR 0039: a
# median of at most 500,000 ticks), on a quiet machine, as belljar ADR 0058 asks. Builds the debug
# command and the test programs of the checkout as it is.
set -e
C=.
A=$C/repos/belljar/src
(cd $A && cargo build --quiet -p belljar-cli && cargo run --quiet -p belljar-testkit --example programs -- /tmp/belljar-6f/programs)
test -f /tmp/belljar-4a/ws-100000.img
