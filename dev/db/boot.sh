#!/bin/sh
# Docker bind mounts on macOS retain the host UID. Stage secrets in tmpfs.
set -eu
case "$1" in
    postgres) owner=postgres ;;
    mysqld) owner=mysql ;;
    *) exit 2 ;;
esac
# Keep the image's own umask when it creates the parent of PGDATA (PG 18+).
(
    umask 077
    chmod 700 /run/rwf
    cp /seed/ca.pem /seed/server.crt /seed/server.key /seed/admin /seed/password /run/rwf/
    if [ "$owner" = mysql ]; then
        printf '[client]\npassword=%s\n' "$(cat /run/rwf/admin)" > /run/rwf/admin.cnf
    fi
    chmod 600 /run/rwf/*
    chown -R "$owner" /run/rwf
)
exec docker-entrypoint.sh "$@"
