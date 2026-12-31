use sqlx::{Row as _, ValueRef};
type Result<T> = std::result::Result<T, sqlx::Error>;

pub(crate) enum Row {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::sqlite::SqliteRow),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::postgres::PgRow),
    #[cfg(feature = "mysql")]
    MySql(sqlx::mysql::MySqlRow),
}

#[derive(Clone, Copy)]
pub(crate) enum Index<'a> {
    Name(&'a str),
    Column(usize),
}

impl<'a> From<&'a str> for Index<'a> {
    fn from(value: &'a str) -> Self {
        Self::Name(value)
    }
}
impl From<usize> for Index<'_> {
    fn from(value: usize) -> Self {
        Self::Column(value)
    }
}

macro_rules! visit {
    ($row:expr,$index:expr,|$r:ident,$i:ident| $expr:expr) => {
        match $row {
            #[cfg(feature = "sqlite")]
            Row::Sqlite($r) => match $index {
                Index::Column($i) => $expr,
                Index::Name($i) => $expr,
            },
            #[cfg(feature = "postgres")]
            Row::Postgres($r) => match $index {
                Index::Column($i) => $expr,
                Index::Name($i) => $expr,
            },
            #[cfg(feature = "mysql")]
            Row::MySql($r) => match $index {
                Index::Column($i) => $expr,
                Index::Name($i) => $expr,
            },
        }
    };
}

pub(crate) trait Cell: Sized {
    fn decode(row: &Row, idx: Index<'_>) -> Result<Self>;
}

macro_rules! cells {
    ($($ty:ty),+) => {$(
        impl Cell for $ty {
            fn decode(row:&Row,idx:Index<'_>)->Result<Self>{
                visit!(row,idx, |r,i| r.try_get::<$ty,_>(i))
            }
        }
    )+}
}
cells!(String, Vec<u8>, f64);

impl Cell for i64 {
    fn decode(row: &Row, idx: Index<'_>) -> Result<Self> {
        // External PostgreSQL tables may use SERIAL, INT or SMALLINT.
        // Decode each signed width with its own SQLx codec before widening.
        // NUMERIC, floats and non-integer types keep the driver's type error.
        #[cfg(feature = "postgres")]
        #[allow(irrefutable_let_patterns)]
        if let Row::Postgres(r) = row {
            use sqlx::TypeInfo;
            let raw = match idx {
                Index::Column(i) => r.try_get_raw(i)?,
                Index::Name(i) => r.try_get_raw(i)?,
            };
            return match (raw.type_info().name(), idx) {
                ("INT2", Index::Column(i)) => r.try_get::<i16, _>(i).map(i64::from),
                ("INT2", Index::Name(i)) => r.try_get::<i16, _>(i).map(i64::from),
                ("INT4", Index::Column(i)) => r.try_get::<i32, _>(i).map(i64::from),
                ("INT4", Index::Name(i)) => r.try_get::<i32, _>(i).map(i64::from),
                (_, Index::Column(i)) => r.try_get(i),
                (_, Index::Name(i)) => r.try_get(i),
            };
        }
        let signed = visit!(row, idx, |r, i| r.try_get::<i64, _>(i));
        // Externally managed MySQL tables can use unsigned integers.
        // SQLx requires their own decoder. Only the widths whose entire
        // range fits in i64 are eligible; BIGINT UNSIGNED stays unsupported.
        #[cfg(feature = "mysql")]
        #[allow(irrefutable_let_patterns)]
        if signed.is_err()
            && let Row::MySql(r) = row
        {
            use sqlx::TypeInfo;
            let raw = match idx {
                Index::Column(i) => r.try_get_raw(i)?,
                Index::Name(i) => r.try_get_raw(i)?,
            };
            // A display width of one can make SQLx label TINYINT as
            // BOOLEAN. try_get::<u32> still checks the unsigned flag.
            if matches!(
                raw.type_info().name(),
                "TINYINT UNSIGNED"
                    | "SMALLINT UNSIGNED"
                    | "MEDIUMINT UNSIGNED"
                    | "INT UNSIGNED"
                    | "BOOLEAN"
            ) {
                return match idx {
                    Index::Column(i) => r.try_get::<u32, _>(i).map(i64::from),
                    Index::Name(i) => r.try_get::<u32, _>(i).map(i64::from),
                };
            }
        }
        signed
    }
}

impl Cell for bool {
    fn decode(row: &Row, idx: Index<'_>) -> Result<Self> {
        // EXISTS is a native boolean on PostgreSQL. Model flags use 0/1
        // consistently across drivers and are constrained on the server.
        #[cfg(feature = "postgres")]
        #[allow(irrefutable_let_patterns)]
        if let Row::Postgres(r) = row {
            use sqlx::TypeInfo;
            let ty = match idx {
                Index::Column(i) => r.try_get_raw(i)?,
                Index::Name(i) => r.try_get_raw(i)?,
            };
            if ty.type_info().name() == "BOOL" {
                return match idx {
                    Index::Column(i) => r.try_get(i),
                    Index::Name(i) => r.try_get(i),
                };
            }
        }
        match i64::decode(row, idx)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(sqlx::Error::Decode("invalid boolean column".into())),
        }
    }
}
impl<T: Cell> Cell for Option<T> {
    fn decode(row: &Row, idx: Index<'_>) -> Result<Self> {
        if row.is_null(idx)? {
            Ok(None)
        } else {
            T::decode(row, idx).map(Some)
        }
    }
}
impl Row {
    /// Only a typed key reader may consume a native UUID. Other String
    /// reads retain SQLx's normal type checks (including external tables).
    pub(crate) fn uuid_text<'a>(&self, index: impl Into<Index<'a>>) -> Result<String> {
        let index = index.into();
        #[cfg(feature = "postgres")]
        #[allow(irrefutable_let_patterns)]
        if let Self::Postgres(row) = self {
            use sqlx::{TypeInfo, postgres::PgValueFormat};
            let value = match index {
                Index::Column(i) => row.try_get_raw(i)?,
                Index::Name(name) => row.try_get_raw(name)?,
            };
            if value.type_info().name() == "UUID" {
                let bytes = value.as_bytes().map_err(sqlx::Error::Decode)?;
                return match value.format() {
                    PgValueFormat::Binary => uuid::Uuid::from_slice(bytes)
                        .map(|id| id.to_string())
                        .map_err(|e| sqlx::Error::Decode(e.into())),
                    PgValueFormat::Text => {
                        String::from_utf8(bytes.to_vec()).map_err(|e| sqlx::Error::Decode(e.into()))
                    }
                };
            }
        }
        self.try_get(index)
    }

    pub(crate) fn try_get<'a, T: Cell>(&self, index: impl Into<Index<'a>>) -> Result<T> {
        T::decode(self, index.into())
    }
    pub(crate) fn is_null<'a>(&self, index: impl Into<Index<'a>>) -> Result<bool> {
        let idx = index.into();
        visit!(self, idx, |r, i| Ok(r.try_get_raw(i)?.is_null()))
    }
}

pub(crate) trait Read: Sized {
    fn read(row: Row) -> Result<Self>;
}
impl Read for Row {
    fn read(row: Row) -> Result<Row> {
        Ok(row)
    }
}
impl<T: Cell> Read for T {
    fn read(row: Row) -> Result<T> {
        row.try_get(0)
    }
}

macro_rules! tuple {
    ($($t:ident:$n:literal),+) => {
        impl<$($t:Cell,)+> Read for ($($t,)+) {
            fn read(row:Row)->Result<Self>{
                Ok(($(row.try_get($n)?,)+))
            }
        }
    };
}
tuple!(A:0);
tuple!(A:0, B:1);
tuple!(A:0, B:1, C:2);
tuple!(A:0, B:1, C:2, D:3);
tuple!(A:0, B:1, C:2, D:3, E:4);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10, L:11);
