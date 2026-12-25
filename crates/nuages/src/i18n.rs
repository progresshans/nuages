//! Presentation only. Databases, permissions and wire values never depend on a locale.
use crate::{App, Context, Date, Error, LocalTime, Result, UtcDateTime};
use icu_datetime::{
    DateTimeFormatter,
    fieldsets::{T, YMD, YMDT},
    input::{Date as Day, DateTime, Time},
};
use icu_decimal::{DecimalFormatter, input::Decimal};
use icu_locale_core::Locale as Identifier;
use icu_plurals::{PluralCategory, PluralRules};
use std::{collections::BTreeMap, fmt::Display, sync::Arc};

#[cfg(feature = "html")]
mod templates;

type Messages = BTreeMap<String, String>;

/// One application's language. Use CLDR plural names and `{count}` for a formatted quantity.
pub struct Locale {
    tag: &'static str,
    label: String,
    messages: Messages,
    plurals: BTreeMap<String, Messages>,
    error: Option<String>,
}

impl Locale {
    pub fn new(tag: &'static str, label: impl Into<String>) -> Self {
        Self {
            tag,
            label: label.into(),
            messages: Messages::new(),
            plurals: BTreeMap::new(),
            error: None,
        }
    }

    pub fn message(mut self, key: &str, value: impl Into<String>) -> Self {
        if key.is_empty() || self.messages.insert(key.into(), value.into()).is_some() {
            self.error = Some(format!("invalid or repeated message {key}"));
        }
        self
    }

    pub fn plural(
        mut self,
        key: &str,
        forms: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        let mut entries = Messages::new();
        for (form, text) in forms {
            let form = form.into();
            if !matches!(
                form.as_str(),
                "zero" | "one" | "two" | "few" | "many" | "other"
            ) || entries.insert(form, text.into()).is_some()
            {
                self.error = Some(format!("invalid or repeated plural form for {key}"));
            }
        }
        if key.is_empty()
            || !entries.contains_key("other")
            || self.plurals.insert(key.into(), entries).is_some()
        {
            self.error = Some(format!(
                "expected a unique plural key and an other form for {key}"
            ));
        }
        self
    }
}

impl App {
    /// Register once per tag. Built-in Korean and English are always available.
    pub fn locale(mut self, locale: Locale) -> Self {
        self.locales.push(locale);
        self
    }
}

#[derive(Clone)]
pub(crate) struct Catalog(Arc<BTreeMap<&'static str, Language>>);
struct Language {
    texts: Locale,
    numbers: DecimalFormatter,
    rules: PluralRules,
    date: DateTimeFormatter<YMD>,
    time: DateTimeFormatter<T>,
    instant: DateTimeFormatter<YMDT>,
}

impl Language {
    fn build(texts: Locale) -> Result<Self> {
        let invalid = || Error::Schema(format!("invalid locale {}", texts.tag));
        let tag = texts.tag.parse::<Identifier>().map_err(|_| invalid())?;
        if tag.to_string() != texts.tag || texts.label.trim().is_empty() {
            return Err(invalid());
        }
        if let Some(msg) = &texts.error {
            return Err(Error::Schema(msg.clone()));
        }
        Ok(Self {
            numbers: DecimalFormatter::try_new(tag.clone().into(), Default::default())
                .map_err(|_| invalid())?,
            rules: PluralRules::try_new_cardinal(tag.clone().into()).map_err(|_| invalid())?,
            date: DateTimeFormatter::try_new(tag.clone().into(), YMD::medium())
                .map_err(|_| invalid())?,
            time: DateTimeFormatter::try_new(tag.clone().into(), T::medium())
                .map_err(|_| invalid())?,
            instant: DateTimeFormatter::try_new(tag.into(), YMDT::medium())
                .map_err(|_| invalid())?,
            texts,
        })
    }
}

impl Catalog {
    pub(crate) fn build(mut locales: Vec<Locale>) -> Result<Self> {
        for (tag, label) in [("ko", "한국어"), ("en", "English")] {
            if !locales.iter().any(|l| l.tag == tag) {
                locales.push(Locale::new(tag, label));
            }
        }
        let mut languages = BTreeMap::new();
        for locale in locales {
            let tag = locale.tag;
            if languages.insert(tag, Language::build(locale)?).is_some() {
                return Err(Error::Schema(format!("duplicate locale {tag}")));
            }
        }
        Ok(Self(Arc::new(languages)))
    }

    pub(crate) fn lookup(&self, tag: &str) -> Option<&'static str> {
        self.0
            .keys()
            .copied()
            .find(|candidate| candidate.eq_ignore_ascii_case(tag))
    }
    pub(crate) fn labels(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.0.iter().map(|(&tag, l)| (tag, l.texts.label.as_str()))
    }
    fn selected(&self, tag: &str) -> Localizer<'_> {
        let selected = self.0.get(tag).unwrap_or(&self.0["ko"]);
        Localizer {
            selected,
            fallback: &self.0[if crate::web::korean(selected.texts.tag) {
                "ko"
            } else {
                "en"
            }],
        }
    }
}

impl Context {
    /// Format dates and quantities only when constructing a presentation.
    pub fn locale(&self) -> Localizer<'_> {
        self.state.locales.selected(self.language())
    }
}

/// A request's locale and built-in fallback. No global language state.
#[derive(Clone, Copy)]
pub struct Localizer<'a> {
    selected: &'a Language,
    fallback: &'a Language,
}

impl<'a> Localizer<'a> {
    pub fn message(self, key: &str) -> Result<&'a str> {
        self.selected
            .texts
            .messages
            .get(key)
            .or_else(|| self.fallback.texts.messages.get(key))
            .map(String::as_str)
            .ok_or(Error::Invalid("unknown translation key"))
    }
    pub fn plural(self, key: &str, count: i64) -> Result<String> {
        // Fallback text uses the grammatical rules of its source language.
        let (lang, messages) = [self.selected, self.fallback]
            .into_iter()
            .find_map(|l| l.texts.plurals.get(key).map(|v| (l, v)))
            .ok_or(Error::Invalid("unknown plural key"))?;
        let form = match lang.rules.category_for(count) {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            _ => "other",
        };
        let quantity = self
            .selected
            .numbers
            .format(&Decimal::from(count))
            .to_string();
        Ok(messages
            .get(form)
            .unwrap_or(&messages["other"])
            .replace("{count}", &quantity))
    }
    /// Accept a canonical decimal representation and keep its scale. No f64 round trip.
    pub fn number(self, value: impl Display) -> Result<String> {
        let value = value
            .to_string()
            .parse::<Decimal>()
            .map_err(|_| Error::Invalid("decimal display"))?;
        Ok(self.selected.numbers.format(&value).to_string())
    }
    pub fn date(self, value: Date) -> Result<String> {
        let (y, m, d) = value.display_parts();
        let date = Day::try_new_iso(y, m, d).map_err(|_| Error::Invalid("date display"))?;
        Ok(self.selected.date.format(&date).to_string())
    }
    pub fn time(self, value: LocalTime) -> Result<String> {
        Ok(self.selected.time.format(&clock(value)?).to_string())
    }
    pub fn instant(self, value: UtcDateTime, zone: &str) -> Result<String> {
        let (date, time) = value.to_local(zone)?;
        let (y, m, d) = date.display_parts();
        let date = Day::try_new_iso(y, m, d).map_err(|_| Error::Invalid("date display"))?;
        Ok(self
            .selected
            .instant
            .format(&DateTime {
                date,
                time: clock(time)?,
            })
            .to_string())
    }
}
fn clock(value: LocalTime) -> Result<Time> {
    let (h, m, s, n) = value.display_parts();
    Time::try_new(h, m, s, n).map_err(|_| Error::Invalid("time display"))
}
