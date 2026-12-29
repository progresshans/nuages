//! One numbered result, including the lookahead shared by SQL and policy-filtered reads.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// A numbered page fetches one extra visible record. An exact resource
// range shares the same predicates and decoders but has no lookahead.
#[derive(Clone, Copy)]
pub(crate) struct ListWindow {
    pub number: u32,
    pub size: u32,
    pub fetch: (i64, i64),
}

impl ListWindow {
    pub(crate) fn page(number: u32, size: u32) -> crate::Result<Self> {
        Ok(Self {
            number,
            size,
            fetch: super::paging(number, size)?,
        })
    }

    pub(crate) fn exact(size: u32, offset: u32) -> Self {
        Self {
            number: 1,
            size,
            fetch: (i64::from(size), i64::from(offset)),
        }
    }
}

/// A one-based page. Getting a page does not issue a separate COUNT query.
/// With resources the items are already projected for the caller; missing
/// keys and explicit nulls have distinct meanings. With the `dto` feature,
/// return `Page<T>` directly from a typed route when `T` implements
/// `Serialize` and `schemars::JsonSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub has_next: bool,
}

impl<T> Page<T> {
    pub(crate) fn exactly_one(mut self) -> crate::Result<T> {
        if self.has_next || self.items.len() > 1 {
            return Err(crate::Error::MultipleObjects);
        }
        self.items.pop().ok_or(crate::Error::NotFound)
    }

    pub(crate) fn exact_range(items: Vec<T>) -> Self {
        Self {
            items,
            page: 1,
            has_next: false,
        }
    }

    pub fn previous_number(&self) -> Option<u32> {
        (self.page > 1).then(|| self.page - 1)
    }

    pub fn next_number(&self) -> Option<u32> {
        self.page
            .checked_add(1)
            .filter(|_| self.has_next && self.page > 0)
    }

    /// Transform one row at a time, retaining the page number and lookahead.
    #[must_use]
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            page: self.page,
            has_next: self.has_next,
        }
    }

    /// Map rows in order, stopping at the first error without returning a partial page.
    pub fn try_map<U, E>(self, f: impl FnMut(T) -> Result<U, E>) -> Result<Page<U>, E> {
        Ok(Page {
            items: self.items.into_iter().map(f).collect::<Result<_, E>>()?,
            page: self.page,
            has_next: self.has_next,
        })
    }
}

impl Page<Value> {
    /// Move a projected page into its wire representation without copying rows.
    pub fn into_json(self) -> Value {
        let mut value = json!({"has_next":self.has_next, "page":self.page});
        value["items"] = Value::Array(self.items);
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallible_mapping_preserves_the_window_and_stops_on_error() {
        let rows = Page {
            items: vec![3, 2, 1],
            page: 4,
            has_next: true,
        };
        let mapped = rows.clone().try_map(|n| Ok::<_, ()>(n * 10)).unwrap();
        assert_eq!(mapped, rows.clone().map(|n| n * 10));
        let mut seen = Vec::new();
        let result = rows.try_map(|n| {
            seen.push(n);
            if n == 2 { Err("invalid item") } else { Ok(n) }
        });
        assert_eq!(result, Err("invalid item"));
        assert_eq!(seen, [3, 2]);
    }

    #[test]
    fn numbered_pages_keep_lookahead_and_never_wrap() {
        let page = Page {
            items: vec![Some(3), None],
            page: 1,
            has_next: true,
        };
        let mut page = page.map(Value::from);
        assert_eq!(page.previous_number(), None);
        assert_eq!(page.next_number(), Some(2));
        assert_eq!(
            page.clone().into_json(),
            json!({"items":[3,null],"page":1,"has_next":true})
        );
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            page.clone().into_json()
        );
        page.page = u32::MAX;
        assert_eq!(page.previous_number(), Some(u32::MAX - 1));
        assert_eq!(page.next_number(), None);
        page.page = 2;
        page.has_next = false;
        assert_eq!(page.previous_number(), Some(1));
        assert_eq!(page.next_number(), None);
    }
}
