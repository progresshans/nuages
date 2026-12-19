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
if [ "${1:-}" = test ]; then
    IFS= read -r user
    IFS= read -r password
else
    user=rwf
    password=$(cat password)
fi
if [ -n "${POSTGRES_DB:-}" ]; then
    export PGPASSWORD="$password" PGSSLMODE=verify-full PGSSLROOTCERT=/run/rwf/ca.pem
    exec psql -X -v ON_ERROR_STOP=1 -h 127.0.0.1 -U "$user" -d "$user"
fi
umask 077
cfg=$(mktemp)
trap 'rm -f "$cfg"' EXIT
printf '[client]\npassword=%s\n' "$password" > "$cfg"
mysql --defaults-extra-file="$cfg" --protocol=TCP --ssl-mode=VERIFY_IDENTITY \
    --ssl-ca=/run/rwf/ca.pem -h 127.0.0.1 -u "$user" "$user"
