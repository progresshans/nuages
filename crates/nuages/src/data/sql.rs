//! Trusted local reporting on an existing database. Unlike a registered
//! resource this interface does not interpret request permissions or scopes.
use super::{Row, Store};
use crate::{
    Deadline, Error, Project, Result,
    db::{self, TxMode},
};

/// A bound parameter. Strings and byte slices are copied when bound.
pub struct SqlParam(db::Param);
macro_rules! params {
    ($($ty:ty),+) => {$(
        impl From<$ty> for SqlParam {
            fn from(value: $ty) -> Self { Self(value.into()) }
        }
        impl From<Option<$ty>> for SqlParam {
            fn from(value: Option<$ty>) -> Self { Self(value.into()) }
        }
    )+}
}
params!(i64, i32, bool, String, &str, Vec<u8>, &[u8]);

/// Read a uniquely named output column using a Nuages storage type.
/// Use explicit aliases for joins or computed columns.
pub struct SqlRow(Row);
impl SqlRow {
    pub fn get<T: Store>(&self, name: &str) -> Result<T> {
        T::read(&self.0, name)
    }
}

/// One trusted SELECT template on a dedicated, read-only snapshot.
/// Bind every data value with `?`. Do not take the template from a request.
/// This is not a SQL sandbox. Use a restricted database role for reports.
pub struct ReadSql<'a> {
    project: &'a Project,
    template: &'static str,
    statement: db::Statement,
    deadline: Option<Deadline>,
}

impl Project {
    /// Prepare a read-only report, including on a database with no migration
    /// history. This maintenance interface is deliberately absent from web
    /// contexts and service transactions. It can read nonpublic data.
    pub fn read_sql(&self, template: &'static str) -> ReadSql<'_> {
        ReadSql {
            project: self,
            template,
            statement: db::query(template),
            deadline: None,
        }
    }
}

impl ReadSql<'_> {
    pub fn bind(mut self, value: impl Into<SqlParam>) -> Self {
        self.statement = self.statement.bind(value.into().0);
        self
    }

    pub fn deadline(mut self, limit: &Deadline) -> Self {
        self.deadline = Some(limit.clone());
        self
    }

    /// Collect mapped results. For large reports prefer [Self::stream].
    pub async fn fetch<T>(self, mut map: impl FnMut(SqlRow) -> Result<T>) -> Result<Vec<T>> {
        let mut rows = Vec::new();
        self.stream(|row| std::future::ready(map(row).map(|value| rows.push(value))))
            .await?;
        Ok(rows)
    }

    /// Await each visitor on a fresh snapshot. Stop at the first error and
    /// release the connection. Nothing in the callback is automatically retried.
    pub async fn stream<F: Future<Output = Result<()>>>(
        self,
        visit: impl FnMut(SqlRow) -> F,
    ) -> Result<u64> {
        validate(self.template, self.statement.bind_count())?;
        let pool = match self.deadline.as_ref() {
            Some(limit) => limit.wait(self.project.catalog_pool()).await??,
            None => self.project.catalog_pool().await?,
        };
        let result = async {
            let mut tx = pool
                .begin_with(TxMode::Snapshot, self.deadline.as_ref())
                .await?;
            let count = self
                .statement
                .stream(&mut tx, |row| Ok(SqlRow(Row(row))), visit)
                .await?;
            tx.rollback().await?;
            Ok(count)
        }
        .await;
        pool.close().await;
        result
    }
}

// Keep the positional template unambiguous for all drivers. Quoted
// identifiers can contain reserved words. Bind string constants, including
// literal question marks; do not try to parse dialect-specific SQL escapes.
fn validate(sql: &str, expected: usize) -> Result<()> {
    let sql = sql.trim();
    if !sql
        .split_ascii_whitespace()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("select"))
        || sql.contains(['\0', ';', '\'', '`', '$', ':', '#', '@', '\\'])
        || sql.contains("/*")
        || sql.contains("--")
    {
        return Err(Error::Invalid(
            "expected a single SELECT template with positional binds",
        ));
    }
    let mut count = 0;
    let mut quoted = false;
    for part in sql.split('"') {
        if quoted {
            if part.contains('?') {
                return Err(Error::Invalid("binding inside a quoted identifier"));
            }
        } else {
            for word in part.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if word.eq_ignore_ascii_case("into") {
                    return Err(Error::Invalid("SELECT INTO is not a read-only report"));
                }
            }
            for (i, _) in part.match_indices('?') {
                if part.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit) {
                    return Err(Error::Invalid("use positional ? binds"));
                }
                count += 1;
            }
        }
        quoted = !quoted;
    }
    if !quoted || count != expected {
        return Err(Error::Invalid("invalid SELECT template or binding count"));
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn exercise(project: &Project) -> Result<()> {
    let sql = "SELECT title, memo, stock FROM legacy_book WHERE title = ? AND stock >= ?";
    let rows = project
        .read_sql(sql)
        .bind("not-in-the-draft")
        .bind(90_i64)
        .fetch(|row| {
            Ok((
                row.get::<String>("title")?,
                row.get::<Option<String>>("memo")?,
                row.get::<i64>("stock")?,
            ))
        })
        .await?;
    assert_eq!(rows, [("not-in-the-draft".into(), None, 99)]);
    let n = project
        .read_sql(sql)
        .bind("a?'한")
        .bind(0_i64)
        .stream(|_| async { Err(Error::Internal) })
        .await?;
    assert_eq!(n, 0);
    let deadline = Deadline::cancellable();
    deadline.cancel();
    assert!(matches!(
        project
            .read_sql("SELECT title FROM legacy_book")
            .deadline(&deadline)
            .fetch(|row| row.get::<String>("title"))
            .await,
        Err(Error::Cancelled)
    ));
    for invalid in [
        "DELETE FROM legacy_book",
        "SELECT id FROM legacy_book; SELECT 1",
        "SELECT ?1",
        "SELECT ? FROM legacy_book",
        "SELECT 1 INTO other",
        "SELECT '?' FROM legacy_book",
        "SELECT 1 /* comment */",
    ] {
        assert!(matches!(
            project.read_sql(invalid).fetch(|_| Ok(())).await,
            Err(Error::Invalid(_))
        ));
    }
    Ok(())
}
