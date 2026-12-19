#!/bin/sh
# Run only on first initialization. The public client never needs superuser rights.
set -eu
export APP_PASSWORD="$(cat /run/rwf/password)"
psql -X -v ON_ERROR_STOP=1 -U postgres -d rwf <<'SQL'
\getenv app_password APP_PASSWORD
CREATE ROLE rwf LOGIN PASSWORD :'app_password';
ALTER DATABASE rwf OWNER TO rwf;
REVOKE CONNECT ON DATABASE rwf FROM PUBLIC;
SQL
# Keep the image's socket rules. TCP connections must negotiate TLS.
sed -i '1i hostnossl all all all reject' "$PGDATA/pg_hba.conf"
