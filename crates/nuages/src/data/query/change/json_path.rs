//! Query JSON stored as lossless text. Bind paths as data. Never use a
//! scalar extraction as a replacement for the whole stored document.
use super::*;
use crate::data::{
    JsonDocument, JsonField, JsonPath,
    document::{JsonSegment, MAX_DEPTH},
};

pub(in crate::data::query) struct Lookup {
    pub(super) input: Node,
    path: JsonPath,
}

#[derive(Clone, Copy)]
pub(in crate::data::query) enum Read {
    Kind,
    Text,
    Boolean,
    IntegerToken,
}

/// A typed location in a JSON expression. Only the requested scalar or
/// predicate is returned by the database. A lookup can be used repeatedly.
pub struct JsonLookup<M>(Arc<Lookup>, Marker<M>);

impl<M: Model, T: JsonField> Column<M, T> {
    /// Inspect one location in a required or optional document.
    pub fn json_path(self, path: &JsonPath) -> JsonLookup<M> {
        self.expr().json_path(path)
    }
}

impl<M, T: JsonField> ValueExpr<M, T> {
    pub fn json_path(self, path: &JsonPath) -> JsonLookup<M> {
        JsonLookup(
            Arc::new(Lookup {
                input: self.node,
                path: path.clone(),
            }),
            PhantomData,
        )
    }
}

impl<M: Model> JsonLookup<M> {
    fn read<T: Store>(&self, op: Read) -> ValueExpr<M, T> {
        ValueExpr::new(Node::JsonPath(self.0.clone(), op))
    }

    /// object, array, string, number, boolean or null. SQL NULL and missing
    /// paths have no kind, unlike an existing JSON null.
    pub fn kind(&self) -> ValueExpr<M, Option<String>> {
        self.read(Read::Kind)
    }

    pub fn exists(&self) -> Filter<M> {
        self.kind().is_not_null()
    }

    /// A path absent from an existing document. SQL NULL has no document.
    pub fn is_missing(&self) -> Filter<M> {
        ValueExpr::<M, Option<JsonDocument>>::new(self.0.input.clone()).is_not_null()
            & self.kind().is_null()
    }

    pub fn is_json_null(&self) -> Filter<M> {
        self.kind().coalesce("").eq("null".to_owned())
    }

    /// Read a JSON string only. Other kinds and strings containing NUL,
    /// which cannot be represented as portable SQL text, produce SQL NULL.
    pub fn text(&self) -> ValueExpr<M, Option<String>> {
        self.read(Read::Text)
    }

    /// Read a JSON boolean without treating strings or numbers as flags.
    pub fn boolean(&self) -> ValueExpr<M, Option<bool>> {
        self.read(Read::Boolean)
    }

    /// Read a signed whole-number token. Strings, fractions, exponents
    /// and values outside the signed i64 range are not coerced.
    pub fn integer(&self) -> ValueExpr<M, Option<i64>> {
        self.read::<Option<String>>(Read::IntegerToken)
            .try_integer()
    }
}

impl Lookup {
    // SQLite's JSON path matcher can stop at an escaped NUL in a stored
    // object key. json_each exposes the full bytes, so "x" cannot retrieve
    // the value of "x\u0000y". Only walk documents that can contain a NUL.
    fn sqlite_key_walk(&self, op: Read, sql: &mut Sql, level: usize) -> Result<()> {
        let keys: Vec<Json> = self
            .path
            .segments()
            .iter()
            .map(|step| match step {
                JsonSegment::Key(key) => Json::String(key.clone()),
                JsonSegment::Index(index) => Json::from(*index),
            })
            .collect();
        sql.push("CASE WHEN instr(");
        self.input
            .render(sql, Dialect::Sqlite, level, Kind::Document)?;
        sql.push(r", '\u0000') > 0 THEN (WITH RECURSIVE walk(n,t,v) AS (SELECT 0,NULL,");
        self.input
            .render(sql, Dialect::Sqlite, level, Kind::Document)?;
        sql.push(" UNION ALL SELECT w.n+1,e.type,e.value FROM walk AS w JOIN json_each(")
            .push_bind(Json::Array(keys).to_string())
            .push(") AS p ON w.n=p.key JOIN json_each(CASE WHEN w.n=0 OR w.t IN ('object','array') THEN w.v END) AS e ON typeof(e.key)=typeof(p.value) AND e.key=p.value COLLATE BINARY) SELECT ");
        sql.push(match op {
            Read::Kind => "CASE t WHEN 'true' THEN 'boolean' WHEN 'false' THEN 'boolean' WHEN 'text' THEN 'string' WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number' ELSE t END",
            Read::Text => "CASE WHEN t='text' AND instr(v,char(0))=0 THEN v END",
            Read::Boolean => "CASE t WHEN 'true' THEN 1 WHEN 'false' THEN 0 END",
            Read::IntegerToken => "CASE WHEN t='integer' AND typeof(v)='integer' THEN CAST(v AS TEXT) END",
        });
        sql.push(" FROM walk WHERE n=")
            .push_bind(self.path.segments().len() as i64)
            .push(") ELSE ");
        Ok(())
    }

    fn render_pg(&self, op: Read, sql: &mut Sql, level: usize) -> Result<()> {
        sql.push("(SELECT ");
        sql.push(match op {
            Read::Kind => r#"json_typeof(part) COLLATE "C""#,
            Read::Text => r#"CASE WHEN json_typeof(part)='string' AND strpos(CAST(part AS TEXT),chr(92)||chr(92)||'0')=0 THEN part #>> '{}' END COLLATE "C""#,
            Read::Boolean => "CASE WHEN json_typeof(part)='boolean' THEN CASE part #>> '{}' WHEN 'true' THEN 1::bigint ELSE 0 END END",
            // JSON retains the original number token. Normalize numeric -0
            // without accepting noncanonical decimal strings.
            Read::IntegerToken => "CASE WHEN json_typeof(part)='number' THEN COALESCE(NULLIF(part #>> '{}', '-0'), '0') END",
        });
        // PostgreSQL decodes escapes in siblings while traversing json.
        // Re-encode every literal backslash pair as \u005c before replacing
        // real \u0000 escapes with a reserved raw JSON spelling (\\0).
        // The json type preserves that spelling; a literal "\\0" remains
        // distinguishable, and SQL path keys cannot contain a backslash.
        sql.push(" FROM (SELECT CAST(replace(replace(");
        self.input
            .render(sql, Dialect::Postgres, level, Kind::Document)?;
        sql.push(
            ",chr(92)||chr(92),chr(92)||'u005c'),chr(92)||'u0000',chr(92)||chr(92)||'0') AS JSON)",
        );
        for step in self.path.segments() {
            sql.push(" -> CAST(");
            match step {
                JsonSegment::Key(k) => sql.push_bind(k.as_str()).push(" AS TEXT)"),
                JsonSegment::Index(i) => sql.push_bind(i64::from(*i)).push(" AS INTEGER)"),
            };
        }
        sql.push(" AS part) AS json_member)");
        Ok(())
    }

    pub(super) fn render(
        &self,
        op: Read,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
    ) -> Result<()> {
        let parts = self.path.segments();
        if parts.len() > MAX_DEPTH {
            return Err(Error::Invalid("JSON path depth"));
        }
        let mut path = String::from("$");
        let mut guarded = false;
        for part in parts {
            match part {
                JsonSegment::Key(k) => {
                    if k.chars().any(|c| c.is_control() || matches!(c, '"' | '\\')) {
                        return Err(Error::Invalid("unsupported SQL JSON key"));
                    }
                    path.push_str(".\"");
                    path.push_str(k);
                    path.push('"');
                }
                JsonSegment::Index(i) => {
                    if dialect == Dialect::Postgres && *i > i32::MAX as u32 {
                        return Err(Error::Invalid("PostgreSQL JSON index"));
                    }
                    // MySQL may autowrap a non-array as a one-element array.
                    // Check each such prefix before applying a zero index.
                    if dialect == Dialect::MySql && *i == 0 {
                        sql.push(if guarded { " AND " } else { "CASE WHEN " });
                        sql.push("JSON_TYPE(JSON_EXTRACT(");
                        self.input.render(sql, dialect, level, Kind::Document)?;
                        sql.push(", ")
                            .push_bind(path.as_str())
                            .push(")) COLLATE utf8mb4_0900_bin = 'ARRAY'");
                        guarded = true;
                    }
                    path.push_str(&format!("[{i}]"));
                }
            }
        }
        if dialect == Dialect::Postgres {
            return self.render_pg(op, sql, level);
        }
        if guarded {
            sql.push(" THEN ");
        }
        let exact_keys = dialect == Dialect::Sqlite
            && parts.iter().any(|part| matches!(part, JsonSegment::Key(_)));
        if exact_keys {
            self.sqlite_key_walk(op, sql, level)?;
        }
        let extract = |sql: &mut Sql, operation| -> Result<()> {
            sql.push(operation);
            self.input.render(sql, dialect, level, Kind::Document)?;
            sql.push(", ").push_bind(path.as_str()).push(")");
            Ok(())
        };
        let raw_type = |sql: &mut Sql| -> Result<()> {
            match dialect {
                Dialect::Sqlite => extract(sql, "json_type(")?,
                Dialect::Postgres => unreachable!(),
                Dialect::MySql => {
                    // JSON_TYPE uses utf8mb4_bin even when the connection
                    // and bound text use utf8mb4_0900_bin.
                    sql.push("LOWER(JSON_TYPE(");
                    extract(sql, "JSON_EXTRACT(")?;
                    sql.push(")) COLLATE utf8mb4_0900_bin");
                }
            }
            Ok(())
        };

        if matches!(op, Read::Kind) {
            sql.push("CASE ");
            raw_type(sql)?;
            sql.push(
                " WHEN 'object' THEN 'object' WHEN 'array' THEN 'array' WHEN 'null' THEN 'null' ",
            );
            sql.push(match dialect {
                Dialect::Sqlite => "WHEN 'true' THEN 'boolean' WHEN 'false' THEN 'boolean' WHEN 'text' THEN 'string' WHEN 'integer' THEN 'number' WHEN 'real' THEN 'number'",
                Dialect::Postgres => unreachable!(),
                Dialect::MySql => "WHEN 'boolean' THEN 'boolean' WHEN 'string' THEN 'string' WHEN 'integer' THEN 'number' WHEN 'unsigned integer' THEN 'number' WHEN 'double' THEN 'number' WHEN 'decimal' THEN 'number'",
            });
            sql.push(" END");
        } else if matches!(op, Read::Boolean) && dialect == Dialect::Sqlite {
            sql.push("CASE ");
            raw_type(sql)?;
            sql.push(" WHEN 'true' THEN 1 WHEN 'false' THEN 0 END");
        } else {
            sql.push("CASE WHEN ");
            raw_type(sql)?;
            sql.push(match (op, dialect) {
                (Read::Text, Dialect::Sqlite) => " = 'text'",
                (Read::Text, _) => " = 'string'",
                // MySQL can label a positive number UNSIGNED INTEGER even
                // below i64::MAX. try_integer checks the actual token range.
                (Read::IntegerToken, Dialect::MySql) => " IN ('integer', 'unsigned integer')",
                (Read::IntegerToken, _) => " = 'integer'",
                (Read::Boolean, _) => " = 'boolean'",
                _ => unreachable!(),
            });
            if matches!(op, Read::Text) {
                match dialect {
                    Dialect::Sqlite if !exact_keys => {
                        sql.push(" AND instr(");
                        extract(sql, "json_extract(")?;
                        sql.push(", char(0))=0");
                    }
                    Dialect::MySql => {
                        sql.push(" AND LOCATE(CHAR(0),JSON_UNQUOTE(");
                        extract(sql, "JSON_EXTRACT(")?;
                        sql.push("))=0");
                    }
                    _ => {}
                }
            }
            sql.push(" THEN ");
            if matches!(op, Read::Boolean) {
                sql.push("CASE ");
            }
            match dialect {
                Dialect::Sqlite => {
                    sql.push("CAST(");
                    extract(sql, "json_extract(")?;
                    sql.push(" AS TEXT)");
                }
                Dialect::Postgres => unreachable!(),
                Dialect::MySql => {
                    sql.push("JSON_UNQUOTE(");
                    extract(sql, "JSON_EXTRACT(")?;
                    sql.push(") COLLATE utf8mb4_0900_bin");
                }
            }
            if matches!(op, Read::Boolean) {
                sql.push(" WHEN 'true' THEN CAST(1 AS SIGNED) ELSE 0 END");
            }
            sql.push(" END");
        }
        if guarded || exact_keys {
            sql.push(" END");
        }
        Ok(())
    }
}
