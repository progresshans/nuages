//! Static catalog queries. Even an unfamiliar table, index or column name
//! remains a row value. Never interpolate metadata into another SQL command.
use super::Dialect;

pub(super) struct Queries {
    pub tables: &'static str,
    pub columns: &'static str,
    pub indexes: &'static str,
    pub references: &'static str,
}

pub(super) fn for_engine(engine: Dialect) -> Queries {
    match engine {
        Dialect::Sqlite => SQLITE,
        Dialect::Postgres => POSTGRES,
        Dialect::MySql => MYSQL,
    }
}

// The SQLite pragma table-valued functions can take an explicit database
// name. Limit them to ordinary main tables, leaving views, virtual tables
// and their private shadow objects out of column / index introspection.
const SQLITE: Queries = Queries {
    tables: r#"SELECT name, type='table'
        FROM pragma_table_list()
        WHERE "schema"='main' AND name NOT GLOB 'sqlite_*' AND type <> 'shadow'"#,
    columns: r#"SELECT t.name, c.name, c.type, '', NULL, NOT c."notnull", NULLIF(c.pk, 0),
            c.pk=1 AND lower(trim(c.type))='integer' AND NOT t.wr
                AND NOT EXISTS (SELECT 1 FROM pragma_index_list(t.name, 'main') i WHERE i.origin='pk'),
            c.hidden<>0, c.dflt_value IS NOT NULL
        FROM pragma_table_list() t
        JOIN pragma_table_xinfo(t.name, 'main') c
        WHERE t."schema"='main' AND t.type='table' AND t.name NOT GLOB 'sqlite_*'
        ORDER BY t.name, c.cid"#,
    indexes: r#"SELECT t.name, i.name, k.name, i."unique",
            NOT i.partial AND NOT k."desc" AND k.cid>=0 AND coalesce(upper(k.coll)='BINARY',0)
        FROM pragma_table_list() t
        JOIN pragma_index_list(t.name, 'main') i
        JOIN pragma_index_xinfo(i.name, 'main') k
        WHERE t."schema"='main' AND t.type='table' AND t.name NOT GLOB 'sqlite_*'
            AND i.origin<>'pk' AND k."key"=1
        ORDER BY t.name, i.name, k.seqno"#,
    references: r#"SELECT t.name, CAST(f.id AS TEXT), f."from", f."table", f."to",
            f.on_delete, f.on_update, 0
        FROM pragma_table_list() t
        JOIN pragma_foreign_key_list(t.name, 'main') f
        WHERE t."schema"='main' AND t.type='table' AND t.name NOT GLOB 'sqlite_*'
        ORDER BY t.name, f.id, f.seq"#,
};

// Use PostgreSQL catalog OIDs and physical column numbers. Constraint
// names are not unique across tables, and dropped columns leave holes.
const POSTGRES: Queries = Queries {
    tables: "SELECT t.relname::text, t.relkind='r' AND NOT t.relispartition
            AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits h
                WHERE h.inhrelid=t.oid OR h.inhparent=t.oid)
        FROM pg_catalog.pg_class t JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
        WHERE n.nspname='public' AND t.relkind IN ('r','p','v','m','f')
          AND pg_catalog.has_table_privilege(t.oid,'SELECT')",
    columns:
        "SELECT t.relname::text, a.attname::text, pg_catalog.format_type(a.atttypid,a.atttypmod),
            CASE a.atttypid WHEN 'pg_catalog.int8'::regtype THEN 'bigint'
                WHEN 'pg_catalog.int4'::regtype THEN 'integer'
                WHEN 'pg_catalog.int2'::regtype THEN 'smallint'
                WHEN 'pg_catalog.varchar'::regtype THEN 'varchar'
                WHEN 'pg_catalog.text'::regtype THEN 'text'
                WHEN 'pg_catalog.bool'::regtype THEN 'boolean'
                WHEN 'pg_catalog.numeric'::regtype THEN 'numeric'
                WHEN 'pg_catalog.date'::regtype THEN 'date'
                WHEN 'pg_catalog.time'::regtype THEN 'time'
                WHEN 'pg_catalog.timestamp'::regtype THEN 'timestamp'
                WHEN 'pg_catalog.timestamptz'::regtype THEN 'timestamptz'
                WHEN 'pg_catalog.json'::regtype THEN 'json'
                WHEN 'pg_catalog.jsonb'::regtype THEN 'jsonb'
                WHEN 'pg_catalog.uuid'::regtype THEN 'uuid'
                WHEN 'pg_catalog.float8'::regtype THEN 'double'
                WHEN 'pg_catalog.bytea'::regtype THEN 'bytea'
                WHEN 'pg_catalog.text[]'::regtype THEN 'text[]'
                WHEN 'pg_catalog.int4[]'::regtype THEN 'integer[]'
                WHEN 'pg_catalog.int8[]'::regtype THEN 'bigint[]'
                WHEN 'pg_catalog.date[]'::regtype THEN 'date[]'
                WHEN 'pg_catalog.int4range'::regtype THEN 'int4range'
                WHEN 'pg_catalog.int8range'::regtype THEN 'int8range'
                WHEN 'pg_catalog.daterange'::regtype THEN 'daterange'
                ELSE 'unsupported' END,
            CASE WHEN a.atttypid='pg_catalog.varchar'::regtype AND a.atttypmod>=4
                THEN (a.atttypmod - 4)::bigint END,
            NOT a.attnotnull, pk.pos, a.attidentity <> '', a.attgenerated <> '', a.atthasdef
        FROM pg_catalog.pg_class t JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
        JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid
        LEFT JOIN LATERAL (
            SELECT k.pos FROM pg_catalog.pg_index i,
                LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum,pos)
            WHERE i.indrelid=t.oid AND i.indisprimary AND k.pos<=i.indnkeyatts AND k.attnum=a.attnum
        ) pk ON true
        WHERE n.nspname='public' AND t.relkind='r' AND a.attnum>0 AND NOT a.attisdropped
        ORDER BY t.relname, a.attnum",
    indexes: "SELECT t.relname::text, idx.relname::text, a.attname::text, i.indisunique,
            i.indisvalid AND i.indisready AND i.indislive AND i.indimmediate
            AND i.indpred IS NULL AND i.indexprs IS NULL AND i.indnatts=i.indnkeyatts
            AND NOT i.indnullsnotdistinct
            AND am.amname='btree' AND i.indoption[k.pos::int-1]=0
            AND i.indcollation[k.pos::int-1]=a.attcollation AND opc.opcdefault
        FROM pg_catalog.pg_class t JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
        JOIN pg_catalog.pg_index i ON i.indrelid=t.oid
        JOIN pg_catalog.pg_class idx ON idx.oid=i.indexrelid
        JOIN pg_catalog.pg_am am ON am.oid=idx.relam
        CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum,pos)
        JOIN pg_catalog.pg_opclass opc ON opc.oid=i.indclass[k.pos::int-1]
        LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.attnum
        WHERE n.nspname='public' AND t.relkind='r' AND NOT i.indisprimary AND k.pos<=i.indnkeyatts
        ORDER BY t.relname, idx.relname, k.pos",
    references:
        "SELECT t.relname::text, f.oid::text, a.attname::text, p.relname::text, b.attname::text,
            CASE f.confdeltype WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT'
                WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' ELSE 'SET DEFAULT' END,
            CASE f.confupdtype WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT'
                WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' ELSE 'SET DEFAULT' END,
            p.relnamespace<>t.relnamespace
        FROM pg_catalog.pg_class t JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
        JOIN pg_catalog.pg_constraint f ON f.conrelid=t.oid AND f.contype='f'
        JOIN pg_catalog.pg_class p ON p.oid=f.confrelid
        CROSS JOIN LATERAL unnest(f.conkey, f.confkey) WITH ORDINALITY AS k(src,dst,pos)
        JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid AND a.attnum=k.src
        JOIN pg_catalog.pg_attribute b ON b.attrelid=p.oid AND b.attnum=k.dst
        WHERE n.nspname='public' AND t.relkind='r'
        ORDER BY t.relname, f.oid, k.pos",
};

// Cast information_schema numeric counters to signed values for the common
// decoder. COLUMN_TYPE can contain literal ENUM choices, so only preserve
// the full declaration for the supported numeric and character types.
const MYSQL: Queries = Queries {
    tables: "SELECT TABLE_NAME, CAST(TABLE_TYPE='BASE TABLE' AS SIGNED)
        FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE()",
    columns: "SELECT c.TABLE_NAME, c.COLUMN_NAME,
            IF(c.DATA_TYPE IN ('bigint','tinyint','varchar','char','decimal'), c.COLUMN_TYPE, c.DATA_TYPE),
            IF(c.COLUMN_TYPE LIKE '% unsigned%', CONCAT(c.DATA_TYPE,' unsigned'),c.DATA_TYPE),
            IF(c.DATA_TYPE IN ('varchar','char'), CAST(c.CHARACTER_MAXIMUM_LENGTH AS SIGNED), NULL),
            CAST(c.IS_NULLABLE='YES' AS SIGNED), CAST(pk.ORDINAL_POSITION AS SIGNED),
            CAST(c.EXTRA LIKE '%auto_increment%' AS SIGNED),
            CAST(c.EXTRA LIKE '%GENERATED%' AND c.EXTRA NOT LIKE '%DEFAULT_GENERATED%' AS SIGNED),
            CAST(c.COLUMN_DEFAULT IS NOT NULL AS SIGNED)
        FROM information_schema.COLUMNS c
        LEFT JOIN information_schema.KEY_COLUMN_USAGE pk ON pk.TABLE_SCHEMA=c.TABLE_SCHEMA
            AND pk.TABLE_NAME=c.TABLE_NAME AND pk.COLUMN_NAME=c.COLUMN_NAME AND pk.CONSTRAINT_NAME='PRIMARY'
        WHERE c.TABLE_SCHEMA=DATABASE()
        ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION",
    indexes: "SELECT TABLE_NAME, INDEX_NAME, COLUMN_NAME,
            CAST(NON_UNIQUE=0 AS SIGNED),
            CAST(INDEX_TYPE='BTREE' AND SUB_PART IS NULL AND COLUMN_NAME IS NOT NULL
                AND COALESCE(COLLATION='A',0) AND IS_VISIBLE='YES' AS SIGNED)
        FROM information_schema.STATISTICS
        WHERE TABLE_SCHEMA=DATABASE() AND INDEX_NAME<>'PRIMARY'
        ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX",
    references: "SELECT k.TABLE_NAME, k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_NAME,
            k.REFERENCED_COLUMN_NAME, r.DELETE_RULE, r.UPDATE_RULE,
            CAST(k.REFERENCED_TABLE_SCHEMA<>k.TABLE_SCHEMA AS SIGNED)
        FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r
          ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.TABLE_NAME=k.TABLE_NAME
          AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME
        WHERE k.TABLE_SCHEMA=DATABASE() AND k.REFERENCED_TABLE_NAME IS NOT NULL
        ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
};
