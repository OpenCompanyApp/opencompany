#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
set -eu

: "${APP_KEY:?Set APP_KEY before starting Avok}"
workers=${QUEUE_WORKERS:-2}
if [[ ! $workers =~ ^[1-9][0-9]{0,2}$ ]]; then
    echo 'QUEUE_WORKERS must be an integer from 1 to 999.' >&2
    exit 1
fi

shutdown() {
    # Tini puts this launcher in its own process group. Signal that group so
    # scheduler subprocesses also stop. Keep the launcher alive while jobs exit.
    trap '' TERM INT USR1
    kill -TERM 0
    wait
    exit "$1"
}

trap 'shutdown 0' TERM INT
trap 'shutdown 1' USR1

# Wait asynchronously so the launcher can handle TERM even during migration.
# The web server and database-backed workers must see a fully migrated schema.
avok migrate --force &
wait "$!"

start() {
    (
        # Bash runs the handler after the foreground Avok process exits.
        trap 'exit 0' TERM INT
        local status=0
        avok "$@" || status=$?
        printf 'Avok %s exited with status %s. Stopping the container.\n' "$1" "$status" >&2
        # Notify the parent even if a process exits while the others are starting.
        kill -USR1 "$$"
    ) &
}

start serve
for ((i = 0; i < workers; i++)); do
    start queue:work
done
start schedule:work
wait
