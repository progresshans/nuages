#!/bin/sh
# Read credentials inside the container instead of passing passwords in argv.
set -eu
cd /run/rwf
if [ "${1:-}" = admin ]; then
    if [ -n "${POSTGRES_DB:-}" ]; then
        exec psql -X -v ON_ERROR_STOP=1 -U postgres -d postgres
    fi
    exec mysql --defaults-extra-file=/run/rwf/admin.cnf --protocol=SOCKET -uroot
fi
mode=query
if [ "${1:-}" = test ]; then
    IFS= read -r user
    IFS= read -r password
    mode=${2:-query}
    case "$mode" in
        query) ;;
        dump|restore)
            # Only the disposable accounts created by ./db isolated().
            [ "${#user}" = 24 ] && [ "${user#rwft}" != "$user" ] || exit 2
            [ "${#password}" = 48 ] || exit 2
            case "${user#rwft}$password" in *[!0-9a-f]*) exit 2;; esac
            ;;
        *) exit 2 ;;
    esac
else
    user=rwf
    password=$(cat password)
fi
if [ -n "${POSTGRES_DB:-}" ]; then
    export PGPASSWORD="$password" PGSSLMODE=verify-full PGSSLROOTCERT=/run/rwf/ca.pem
    set -- -h 127.0.0.1 -U "$user" -d "$user"
    if [ "$mode" = dump ]; then
        exec pg_dump "$@" --no-owner --no-privileges
    elif [ "$mode" = restore ]; then
        set -- "$@" --single-transaction -f -
    fi
    exec psql -X -v ON_ERROR_STOP=1 "$@"
fi
umask 077
cfg=$(mktemp /run/rwf/client.XXXXXX)
trap 'rm -f "$cfg"' EXIT
printf '[client]\npassword=%s\n' "$password" > "$cfg"
set -- --defaults-extra-file="$cfg" --protocol=TCP --ssl-mode=VERIFY_IDENTITY \
    --ssl-ca=/run/rwf/ca.pem -h 127.0.0.1 -u "$user"
if [ "$mode" = dump ]; then
    mysqldump "$@" --default-character-set=utf8mb4 --single-transaction --hex-blob \
        --no-tablespaces --set-gtid-purged=OFF --skip-add-drop-table --skip-add-locks "$user"
else
    if [ "$mode" = restore ]; then
        set -- "$@" --binary-mode --default-character-set=utf8mb4
    fi
    mysql "$@" "$user"
fi
