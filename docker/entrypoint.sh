#!/bin/sh
set -eu

# The container always starts as root so it can fix the ownership of the
# bind-mounted /data directory, which Docker (or the host) usually creates
# as root before the entrypoint ever runs. Once that is sorted out we drop
# straight to the unprivileged "tekmeris" user (uid 10001) and exec the
# real command, so the server itself never runs as root.
DATA_DIR="${TEKMERIS_DATA_DIR:-/data}"

mkdir -p "$DATA_DIR"
chown -R tekmeris:tekmeris "$DATA_DIR"

exec setpriv --reuid=tekmeris --regid=tekmeris --init-groups "$@"
