#!/usr/bin/env bash
# Repeatable Rust vs Rattle benchmark for the ported modules.
#
#   RATTLE=/path/to/rattle/build/stage2/rattle \
#   LIB=/path/to/rattle/build/stage2 \
#   IMAGE=/path/to/rattle/build/cargo/x86_64-unknown-linux-musl/release/image \
#   RATTLE_SRC=/path/to/rattle \
#   ./rattle/bench.sh [RUNS]
#
# It compiles the benchmark at whole-program O3 for Rattle and at -O / -O0 for
# Rust, runs each RUNS times (default 7), and appends a row per binary to
# rattle/bench-history.md. The binaries print a checksum, so a run that changes
# behavior is visible in the history.
#
# Caveat: the checksum matching proves the workload is the same, but the two
# sides use different standard-library sort implementations, so the sort part
# compares the libraries as much as the languages.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
runs=${1:-7}
RATTLE=${RATTLE:-/tmp/rattle/rattle/build/stage2/rattle}
LIB=${LIB:-/tmp/rattle/rattle/build/stage2}
IMAGE=${IMAGE:-/tmp/rattle/rattle/build/cargo/x86_64-unknown-linux-musl/release/image}
RATTLE_SRC=${RATTLE_SRC:-/tmp/rattle/rattle}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

have_rattle=1
for f in "$RATTLE" "$IMAGE" "$RATTLE_SRC/library/core/src/lib.rt"; do
  if [ ! -e "$f" ]; then have_rattle=0; fi
done
if [ "$have_rattle" = 0 ]; then
  echo "no Rattle toolchain (set RATTLE, IMAGE and RATTLE_SRC); running Rust only" >&2
fi

L="--library-crates core,os,access,heap,global,alloc,std"
ALL=""
for c in core os access global alloc heap std; do
  ALL="$ALL --interface $LIB/$c.interface --codegen-interface $LIB/$c.codegen-interface"
done
PORTS="$ALL --interface $work/civil.interface --codegen-interface $work/civil.codegen-interface --interface $work/sort.interface --codegen-interface $work/sort.codegen-interface"

deps_for() {
  case $1 in
    core) ;;
    os) echo core ;;
    access) echo core os ;;
    global) echo core ;;
    alloc) echo core global ;;
    heap) echo core access os ;;
    std) echo core access alloc global heap os ;;
  esac
}

if [ "$have_rattle" = 1 ]; then
echo "building ports" >&2
for c in civil sort; do
  "$RATTLE" interface $L --crate-name $c --output "$work/$c.interface" $ALL "$here/$c/src/lib.rt"
  "$RATTLE" codegen-interface $L --crate-name $c --output "$work/$c.codegen-interface" $ALL "$here/$c/src/lib.rt"
  "$RATTLE" bodies $L --crate-name $c --output "$work/$c.bodies" $ALL "$here/$c/src/lib.rt"
done

echo "building library bodies" >&2
for c in core os access global alloc heap std; do
  dep_args=""
  for d in $(deps_for $c); do
    dep_args="$dep_args --interface $LIB/$d.interface --codegen-interface $LIB/$d.codegen-interface"
  done
  "$RATTLE" bodies $L --crate-name $c --output "$work/$c.bodies" $dep_args "$RATTLE_SRC/library/$c/src/lib.rt"
done

echo "compiling the benchmark" >&2
"$RATTLE" bodies $L --crate-name bench --output "$work/bench.bodies" $PORTS "$here/bench/src/main.rt"
start=$(date +%s%N)
"$RATTLE" object --whole-program -O3 $L --crate-name bench --output "$work/bench.o" $PORTS \
  "$work/core.bodies" "$work/os.bodies" "$work/access.bodies" "$work/global.bodies" \
  "$work/alloc.bodies" "$work/heap.bodies" "$work/std.bodies" \
  "$work/civil.bodies" "$work/sort.bodies" "$work/bench.bodies"
compile_ms=$(( ($(date +%s%N) - start) / 1000000 ))
"$RATTLE" link $L --crate-name bench --output "$work/bench" --unproved --image "$IMAGE" "$work/bench.o"
fi

rustc -C opt-level=3 "$here/bench/rust.rs" -o "$work/rust-O3" 2>/dev/null
rustc -O "$here/bench/rust.rs" -o "$work/rust-O" 2>/dev/null
rustc -C opt-level=0 "$here/bench/rust.rs" -o "$work/rust-O0" 2>/dev/null

median() { printf '%s\n' "$@" | sort -n | sed -n "$(( ($# + 1) / 2 ))p"; }

history="$here/bench-history.md"
[ -e "$history" ] || {
  echo "# Benchmark history" > "$history"
  echo >> "$history"
  echo "Rattle whole-program O3 vs Rust, on this machine. Appended by \`rattle/bench.sh\`." >> "$history"
  echo >> "$history"
  echo "| date | binary | min ms | median ms | checksum | rattle compile ms |" >> "$history"
  echo "| --- | --- | --- | --- | --- | --- |" >> "$history"
}
stamp=$(date -u '+%Y-%m-%d %H:%M')

bins="rust-O3 rust-O rust-O0"
[ "$have_rattle" = 1 ] && bins="bench $bins"
for mode in civil sort all; do
  for b in $bins; do
    bin="$work/$b"
    checksum=$("$bin" "$mode")
    times=()
    for _ in $(seq "$runs"); do
      s=$(date +%s%N)
      "$bin" "$mode" > /dev/null
      times+=( $(( ($(date +%s%N) - s) / 1000000 )) )
    done
    sorted=($(printf '%s\n' "${times[@]}" | sort -n))
    min=${sorted[0]}
    med=$(median "${times[@]}")
    label="$([ "$b" = bench ] && echo "Rattle O3" || echo "$b") $mode"
    extra=$([ "$b" = bench ] && echo "$compile_ms" || echo "-")
    printf '%-16s min %4s ms  median %4s ms  checksum %s\n' "$label" "$min" "$med" "$checksum"
    echo "| $stamp | $label | $min | $med | $checksum | $extra |" >> "$history"
  done
done
