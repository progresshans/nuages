use super::{Catalog, Localizer};
use minijinja::{Environment, Error, ErrorKind, State};

fn invalid(_: crate::Error) -> Error {
    Error::new(
        ErrorKind::InvalidOperation,
        "missing translation or invalid locale display value",
    )
}

impl Catalog {
    pub(crate) fn current(&self, state: &State<'_, '_>) -> Localizer<'_> {
        let tag = state.lookup("locale").or_else(|| state.lookup("lang"));
        self.selected(tag.as_ref().and_then(|v| v.as_str()).unwrap_or("ko"))
    }

    pub(crate) fn install(self, env: &mut Environment<'static>) {
        let messages = self.clone();
        env.add_function("tr", move |state: &State<'_, '_>, key: &str| {
            messages
                .current(state)
                .message(key)
                .map(str::to_owned)
                .map_err(invalid)
        });
        let plurals = self.clone();
        env.add_function("plural", move |state: &State<'_, '_>, key: &str, n: i64| {
            plurals.current(state).plural(key, n).map_err(invalid)
        });
        let numbers = self.clone();
        env.add_filter(
            "local_number",
            move |state: &State<'_, '_>, value: &minijinja::Value| {
                numbers.current(state).number(value).map_err(invalid)
            },
        );
        let dates = self.clone();
        env.add_filter("local_date", move |state: &State<'_, '_>, value: &str| {
            value
                .parse()
                .and_then(|d| dates.current(state).date(d))
                .map_err(invalid)
        });
        let times = self.clone();
        env.add_filter("local_time", move |state: &State<'_, '_>, value: &str| {
            value
                .parse()
                .and_then(|t| times.current(state).time(t))
                .map_err(invalid)
        });
        env.add_filter(
            "local_instant",
            move |state: &State<'_, '_>, value: &str, zone: &str| {
                value
                    .parse()
                    .and_then(|dt| self.current(state).instant(dt, zone))
                    .map_err(invalid)
            },
        );
    }
}
