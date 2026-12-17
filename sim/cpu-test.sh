#!/usr/bin/env bash
# Every test here (none needs a GPU): the area's test, and the public CI's
# simulation job. Built once, then the test programs run two at a time,
# the cores shared, each printed as it ends (scripts/cpu_test.py).
#
# usage: cpu-test.sh [--quick] [--all] [--contract] [--slow]
#   (none), --quick  the everyday tests; with SIM_TEST_SINCE set, only those the
#                    change since it reaches
#   --all            every everyday test, whatever SIM_TEST_SINCE says
#   --contract       what a kernel change alone runs: every target compiled,
#                    and the fast tests that pin what its measures give
#   --slow           the slow tests too (each marked
#                    `cfg_attr(not(feature = "slow"), ignore = ...)`)
set -euo pipefail
exec python3 -u "$(dirname "$0")/scripts/cpu_test.py" "$@"
