#!/usr/bin/env bash
# Builds the game, in turn with this machine's other builds.
say() { echo "$1 $(date +%s) ${2-}" >>/opt/solver/builds.log; }
cd /work || exit 1
say queue
while :; do
  for lock in /opt/solver/lock.*; do
    exec 9>>"$lock"
    flock -n 9 && break 2
  done
  sleep 2
done
say start
if [ -d lift ]; then
  # Errors only: the lift's long tables warn at every build.
  RUSTFLAGS=-Awarnings PATH=/opt/rust/bin:$PATH CARGO_BUILD_JOBS=6 /opt/solver/gbaa-mod build
else
  DEVKITARM=/opt/arm make -s -j6 -C pokeemerald >/dev/null
fi
code=$?
say end $code
[ $code = 0 ] && echo "The game builds." || echo "The build failed."
exit $code
