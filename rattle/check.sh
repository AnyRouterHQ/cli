#!/usr/bin/env bash
# Compile and test every Rattle port.
#
#   RATTLE=/path/to/rattle/build/stage2/rattle \
#   LIB=/path/to/rattle/build/stage2 \
#   IMAGE=/path/to/rattle/build/cargo/x86_64-unknown-linux-musl/release/image \
#   RATTLE_SRC=/path/to/rattle \
#   ./rattle/check.sh
#
# Each port is compiled, its tests are listed, the test harness is linked
# against it, and every test is run. Exits nonzero if any test fails.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
RATTLE=${RATTLE:-/tmp/rattle/rattle/build/stage2/rattle}
LIB=${LIB:-/tmp/rattle/rattle/build/stage2}
IMAGE=${IMAGE:-/tmp/rattle/rattle/build/cargo/x86_64-unknown-linux-musl/release/image}
RATTLE_SRC=${RATTLE_SRC:-/tmp/rattle/rattle}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for f in "$RATTLE" "$IMAGE" "$RATTLE_SRC/bazel/harness/plain.rt"; do
  [ -e "$f" ] || { echo "missing $f (set RATTLE, LIB, IMAGE, RATTLE_SRC)" >&2; exit 1; }
done

L="--library-crates core,os,access,heap,global,alloc,std"
ALL=""
for c in core os access global alloc heap std; do
  ALL="$ALL --interface $LIB/$c.interface --codegen-interface $LIB/$c.codegen-interface"
done

ports="civil sort redact args"

deps_of() {
  case $1 in
    args) echo redact ;;
    *) echo "" ;;
  esac
}

pass=0
fail=0
for crate in $ports; do
  echo "== $crate"
  dep_args=""
  for d in $(deps_of "$crate"); do
    dep_args="$dep_args --interface $work/$d.interface --codegen-interface $work/$d.codegen-interface"
  done
  src="$here/$crate/src/lib.rt"
  "$RATTLE" interface $L --crate-name "$crate" --output "$work/$crate.interface" $ALL $dep_args "$src"
  "$RATTLE" codegen-interface $L --crate-name "$crate" --output "$work/$crate.codegen-interface" $ALL $dep_args "$src"
  "$RATTLE" object --baseline $L --crate-name "$crate" --output "$work/$crate.object" $ALL $dep_args "$src"
  # The tests library is the same crate with its tests kept, in its own files,
  # so dependents keep seeing the normal interface.
  "$RATTLE" interface $L --crate-name "$crate" --output "$work/$crate.tests.interface" $ALL $dep_args --tests "$src"
  "$RATTLE" codegen-interface $L --crate-name "$crate" --output "$work/$crate.tests.codegen-interface" $ALL $dep_args --tests "$src"
  "$RATTLE" object --baseline $L --crate-name "$crate" --output "$work/$crate.tests.object" $ALL $dep_args --tests "$src"
  "$RATTLE" test-list $L --crate-name "$crate" --output "$work/$crate.tests" $ALL $dep_args --tests "$src"

  harness_deps="$ALL $dep_args --interface $work/$crate.tests.interface --codegen-interface $work/$crate.tests.codegen-interface"
  "$RATTLE" interface $L --crate-name harness --output "$work/h.$crate.interface" $harness_deps "$RATTLE_SRC/bazel/harness/plain.rt"
  "$RATTLE" codegen-interface $L --crate-name harness --output "$work/h.$crate.codegen-interface" $harness_deps "$RATTLE_SRC/bazel/harness/plain.rt"
  "$RATTLE" object --baseline $L --crate-name harness --output "$work/h.$crate.object" $harness_deps "$RATTLE_SRC/bazel/harness/plain.rt"

  mkdir -p "$work/link-$crate"
  for c in core os access global alloc heap std; do ln -sf "$LIB/$c.object" "$work/link-$crate/$c.object"; done
  for d in $(deps_of "$crate"); do ln -sf "$work/$d.object" "$work/link-$crate/$d.object"; done
  ln -sf "$work/$crate.tests.object" "$work/link-$crate/$crate.object"
  ln -sf "$work/h.$crate.object" "$work/link-$crate/harness.object"
  "$RATTLE" link $L --crate-name harness --output "$work/h.$crate" --unproved --image "$IMAGE" "$work/link-$crate"/*.object

  while read -r id name; do
    rc=0
    "$work/h.$crate" "$id" > "$work/out" 2>&1 || rc=$?
    if [ "$rc" = 50 ]; then
      pass=$((pass + 1))
    else
      fail=$((fail + 1))
      echo "FAIL($rc) $name"
      head -3 "$work/out"
    fi
  done < "$work/$crate.tests"
done

echo "passed=$pass failed=$fail"
[ "$fail" = 0 ]
