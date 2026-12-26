//! One numbered result, including the lookahead shared by SQL and policy-filtered reads.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A one-based page. Getting a page does not issue a separate COUNT query.
/// With resources the items are already projected for the caller; missing
/// keys and explicit nulls have distinct meanings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub has_next: bool,
}

impl<T> Page<T> {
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
