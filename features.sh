#!/usr/bin/env bash
# Test every feature of misanthropic on its own, on top of the defaults, so
# that a missing cfg-gate can't hide behind feature unification. Both
# `just test-features` and CI (tests.yaml) run this.
#
# The list comes from the [features] table itself (the authoritative set, per
# CLAUDE.md), so it can't go stale. Needs `jq`.
set -euo pipefail

cd "$(dirname "$0")"

# Each feature links its own test binaries, which filled the CI runner's disk
# by the last feature: build them without debug info.
export CARGO_PROFILE_DEV_DEBUG=0

features=$(cargo metadata --no-deps --format-version 1 |
    jq -r '.packages[] | select(.name == "misanthropic")
           | .features | keys[]' |
    grep -vxE 'default|__skills')

for f in $features; do
    echo "::group::feature: $f"
    cargo test -p misanthropic --features "$f"
    # Under 4 GiB free: clear this crate's artifacts (deps stay). Not after
    # every feature: many (those already in `default`, plus the dev
    # self-dependency's `log`/`chat`) build the same feature set, and a clean
    # would throw that reuse away (~4 min in CI).
    if [ "$(df -Pk . | awk 'NR == 2 { print $4 }')" -lt 4194304 ]; then
        cargo clean -p misanthropic
    fi
    echo "::endgroup::"
done
