//! One [`Page`] of a [paginated] list endpoint, and the [`Query`] that asks
//! for it.
//!
//! [`Client::models`] returns one [`Page`] of every model and
//! [`Client::models_page`] any page of them, by a [`model::Query`];
//! [`Client::batches_page`] any page of the batches ([`Client::batches`]
//! streams them all, fetching pages as it goes). The [Files] and [Skills]
//! APIs page by an opaque token instead of item ids, so their lists have a
//! [`TokenPage`] and a [`TokenQuery`] that work the same way.
//!
//! [Files]: crate::files
//! [Skills]: crate::skills
//! [paginated]: <https://platform.claude.com/docs/en/api/overview>
//! [`model::Query`]: crate::model::Query
//! [`Client::models`]: crate::Client::models
//! [`Client::models_page`]: crate::Client::models_page
//! [`Client::batches_page`]: crate::Client::batches_page
//! [`Client::batches`]: crate::Client::batches

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// One page of a list endpoint: a thin wrapper over a `Vec` of `T` that
/// [`Deref`](std::ops::Deref)s to it, with the cursors to the pages beside
/// it.
///
/// It is [`FromIterator`] and [`From<Vec>`](From), so a test can mock a list
/// without JSON: `[info].into_iter().collect::<Models>()`.
#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    derive_more::Deref,
    derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "Page_for_{T}"))]
#[non_exhaustive]
pub struct Page<T> {
    /// The items, in the endpoint's order (models and batches: newest first).
    #[deref]
    #[deref_mut]
    pub data: Vec<T>,
    /// Whether there are more items in the direction the [`Query`] asked
    /// for: past [`last_id`](Self::last_id), or, for [`Query::before`],
    /// ahead of [`first_id`](Self::first_id).
    #[serde(default)]
    pub has_more: bool,
    /// Id of the first item, `None` on an empty page.
    #[serde(default)]
    pub first_id: Option<Cow<'static, str>>,
    /// Id of the last item, `None` on an empty page.
    #[serde(default)]
    pub last_id: Option<Cow<'static, str>>,
}

impl<T> Page<T> {
    /// The [`Query`] for the page after this one, or `None` on the last.
    /// For a page fetched forward (the default, or [`Query::after`]); set a
    /// [`limit`](Query::limit) again if you want one.
    pub fn next(&self) -> Option<Query> {
        let last = self.last_id.clone().filter(|_| self.has_more)?;
        Some(Query::default().after(last))
    }

    /// The [`Query`] for the page before this one, or `None` on the first.
    /// For a page fetched with [`Query::before`].
    pub fn previous(&self) -> Option<Query> {
        let first = self.first_id.clone().filter(|_| self.has_more)?;
        Some(Query::default().before(first))
    }

    /// [`Self::next`], for what walks a whole list: the query for the page
    /// after this one, which `asked` got, with the same limit. An error where
    /// the walk would stop short: the page says there is more, but is empty or
    /// doesn't say after what. See [`Walk`] for where it would never end.
    #[cfg(feature = "client")]
    pub(crate) fn following(
        &self,
        asked: &Query,
    ) -> crate::client::Result<Option<Query>> {
        if !self.has_more {
            return Ok(None);
        }
        let next = self
            .next()
            .filter(|_| !self.data.is_empty())
            .ok_or(crate::client::Error::UnexpectedResponse {
                message: "a list has more items, but its page is empty or \
                          names no last one",
            })?
            .limit(asked.limit);
        Ok(Some(next))
    }

    /// Add the page after this one to its end, making one page of both.
    #[cfg(feature = "client")]
    pub(crate) fn append(&mut self, next: Self) {
        self.data.extend(next.data);
        self.has_more = next.has_more;
        self.first_id = self.first_id.take().or(next.first_id);
        self.last_id = next.last_id.or(self.last_id.take());
    }
}

impl<T> From<Vec<T>> for Page<T> {
    fn from(data: Vec<T>) -> Self {
        Self {
            data,
            has_more: false,
            first_id: None,
            last_id: None,
        }
    }
}

/// Which [`Page`] to fetch: how many items, and from where. The default is
/// the first page at the API's own size (20).
///
/// ```rust
/// # use misanthropic::page::Query;
/// let query = Query::default().limit(100).after("msgbatch_0123");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Query {
    /// Items per page. The API accepts 1 to 1000 and answers any other
    /// number with a `400`.
    pub limit: Option<u16>,
    /// Where the page starts; the first page when `None`.
    pub cursor: Option<Cursor>,
}

/// Where a [`Query`]'s page lies. One or the other: the API refuses both.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cursor {
    /// The page right after the item with this id (`after_id`).
    After(Cow<'static, str>),
    /// The page right before the item with this id (`before_id`).
    Before(Cow<'static, str>),
}

impl Query {
    /// Set [`limit`](Self::limit), the number of items per page.
    pub fn limit(mut self, limit: impl Into<Option<u16>>) -> Self {
        self.limit = limit.into();
        self
    }

    /// Start right after the item with this id. Replaces any other cursor.
    pub fn after(mut self, id: impl AsRef<str>) -> Self {
        self.cursor = Some(Cursor::After(id.as_ref().to_owned().into()));
        self
    }

    /// End right before the item with this id. Replaces any other cursor.
    pub fn before(mut self, id: impl AsRef<str>) -> Self {
        self.cursor = Some(Cursor::Before(id.as_ref().to_owned().into()));
        self
    }

    /// Set this in `url`'s query string, in place of what a custom endpoint
    /// has there of the same.
    #[cfg(feature = "client")]
    pub(crate) fn append_to(&self, url: &mut reqwest::Url) {
        let limit = self.limit.map(|n| ("limit", Cow::from(n.to_string())));
        set_query(url, &["limit"], limit);
        let cursor = self.cursor.as_ref().map(|cursor| match cursor {
            Cursor::After(id) => ("after_id", id.clone()),
            Cursor::Before(id) => ("before_id", id.clone()),
        });
        set_query(url, &["after_id", "before_id"], cursor);
    }
}

/// Replace every parameter of `url` called one of `names` with `pairs`. With
/// no `pairs` there is nothing to replace them with, and `url` stays as it is.
#[cfg(feature = "client")]
pub(crate) fn set_query<'a>(
    url: &mut reqwest::Url,
    names: &[&str],
    pairs: impl IntoIterator<Item = (&'a str, Cow<'a, str>)>,
) {
    let mut pairs = pairs.into_iter().peekable();
    if pairs.peek().is_none() {
        return;
    }
    let is_ours = |name: &str| names.contains(&name);
    if url.query_pairs().any(|(name, _)| is_ours(&name)) {
        let kept: Vec<_> = url
            .query_pairs()
            .into_owned()
            .filter(|(name, _)| !is_ours(name))
            .collect();
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    url.query_pairs_mut().extend_pairs(pairs);
}

/// Which [`TokenPage`] to fetch. The default is the first page at the API's
/// own size (20).
///
/// Not [`Query`]: these endpoints page by an opaque token, forward only,
/// where the others page by item id in either direction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TokenQuery {
    /// The [`TokenPage::next_page`] of the page before; the first page when
    /// `None`.
    pub page: Option<Cow<'static, str>>,
    /// Items per page. The API accepts 1 to 1000 and answers any other
    /// number with a `400`.
    pub limit: Option<u16>,
}

impl TokenQuery {
    /// Continue from a [`TokenPage::next_page`].
    pub fn page<T>(mut self, page: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.page = Some(page.into());
        self
    }

    /// Set [`limit`](Self::limit), the number of items per page.
    pub fn limit(mut self, limit: impl Into<Option<u16>>) -> Self {
        self.limit = limit.into();
        self
    }

    /// Set this in `url`'s query string, as [`Query`]'s does.
    #[cfg(feature = "client")]
    pub(crate) fn append_to(self, url: &mut reqwest::Url) {
        let limit = self.limit.map(|n| ("limit", Cow::from(n.to_string())));
        set_query(url, &["limit"], limit);
        set_query(url, &["page"], self.page.map(|page| ("page", page)));
    }
}

/// One page of a list that pages by token: a thin wrapper that derefs to its
/// items, as [`Page`] does for the other lists, with a
/// [`next_page`](Self::next_page) token in place of the `has_more`, `first_id`
/// and `last_id` those send.
///
/// One that says it `has_more` and has no token does not deserialize, as it
/// would pass for the last. The API gives the files that way, 20 or a
/// [`limit`](TokenQuery::limit) at most, to a client that has the
/// `files-api-2025-04-14` [`Beta`](crate::Beta): leave it out.
#[derive(
    Clone, Debug, Serialize, derive_more::Deref, derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "TokenPage_for_{T}"))]
#[non_exhaustive]
pub struct TokenPage<T> {
    /// The items, newest first.
    #[deref]
    #[deref_mut]
    pub data: Vec<T>,
    /// The cursor of the next page, for [`TokenQuery::page`]; `None` on the
    /// last.
    #[serde(default)]
    pub next_page: Option<Cow<'static, str>>,
}

impl<'de, T> Deserialize<'de> for TokenPage<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr<T> {
            data: Vec<T>,
            #[serde(default)]
            next_page: Option<Cow<'static, str>>,
            #[serde(default)]
            has_more: Option<bool>,
        }

        let Repr {
            data,
            next_page,
            has_more,
        } = Repr::deserialize(deserializer)?;
        if has_more == Some(true) && next_page.is_none() {
            return Err(serde::de::Error::custom(
                "the list has more items, but no `next_page`: is the client's \
                 beta `files-api-2025-04-14`, which has another shape?",
            ));
        }
        Ok(Self { data, next_page })
    }
}

impl<T> TokenPage<T> {
    /// The [`TokenQuery`] for the page after this one, or `None` on the last.
    /// Set a [`limit`](TokenQuery::limit) again if you want one.
    pub fn next(&self) -> Option<TokenQuery> {
        Some(TokenQuery::default().page(self.next_page.clone()?))
    }
}

impl<T> From<Vec<T>> for TokenPage<T> {
    fn from(data: Vec<T>) -> Self {
        Self {
            data,
            next_page: None,
        }
    }
}

/// What a walk of a whole list has seen of it, to end one that gets nowhere: a
/// server can always name a next page. One whose every page has something new
/// goes on for as long as the server does.
#[cfg(feature = "client")]
#[derive(Default)]
pub(crate) struct Walk {
    /// The ids of the items so far.
    items: std::collections::HashSet<String>,
    /// The cursors of the pages so far.
    cursors: std::collections::HashSet<String>,
    /// How many empty pages came in a row.
    empty: usize,
}

#[cfg(feature = "client")]
impl Walk {
    /// The most empty pages in a row. One is no error, where a page is named by
    /// a token: the items it was of may be deleted, or filtered out.
    const EMPTY: usize = 100;

    /// Go past a page with items of these `ids`, to the one after it at the
    /// `cursor`, if there is one. An error if the page has only items that came
    /// before, if the next is one that was already fetched, or after too many
    /// [empty](Self::EMPTY) ones.
    pub(crate) fn step<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        cursor: Option<&str>,
    ) -> crate::client::Result<()> {
        // Whether each is new.
        let ids: Vec<bool> = ids
            .into_iter()
            .map(|id| self.items.insert(id.into()))
            .collect();
        self.empty = match ids.is_empty() {
            true => self.empty.saturating_add(1),
            false => 0,
        };
        let Some(cursor) = cursor else {
            return Ok(());
        };
        let message = if self.empty >= Self::EMPTY {
            "a list says that it goes on, but its last 100 pages were empty"
        } else if !ids.is_empty() && !ids.contains(&true) {
            "a list says that it goes on, but its page has nothing new"
        } else if !self.cursors.insert(cursor.into()) {
            "the next page of a list is one that was already fetched"
        } else {
            return Ok(());
        };
        Err(crate::client::Error::UnexpectedResponse { message })
    }
}

/// What the two kinds of page share as lists of their `data`.
macro_rules! page_is_its_list {
    ($page:ident) => {
        // Not derived: a derive would ask for `T: Default`.
        impl<T> Default for $page<T> {
            fn default() -> Self {
                Vec::new().into()
            }
        }

        impl<T> FromIterator<T> for $page<T> {
            fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
                iter.into_iter().collect::<Vec<_>>().into()
            }
        }

        impl<T> IntoIterator for $page<T> {
            type Item = T;
            type IntoIter = std::vec::IntoIter<T>;

            fn into_iter(self) -> Self::IntoIter {
                self.data.into_iter()
            }
        }

        impl<'a, T> IntoIterator for &'a $page<T> {
            type Item = &'a T;
            type IntoIter = std::slice::Iter<'a, T>;

            fn into_iter(self) -> Self::IntoIter {
                self.data.iter()
            }
        }

        impl<'a, T> IntoIterator for &'a mut $page<T> {
            type Item = &'a mut T;
            type IntoIter = std::slice::IterMut<'a, T>;

            fn into_iter(self) -> Self::IntoIter {
                self.data.iter_mut()
            }
        }
    };
}

page_is_its_list!(Page);
page_is_its_list!(TokenPage);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_knows_its_neighbours() {
        let page = Page {
            has_more: true,
            first_id: Some("b".into()),
            last_id: Some("c".into()),
            ..Page::from(vec![1, 2])
        };
        assert_eq!(page.next(), Some(Query::default().after("c")));
        assert_eq!(page.previous(), Some(Query::default().before("b")));

        let end = Page {
            has_more: false,
            ..page
        };
        assert_eq!(end.next(), None);
        assert_eq!(end.previous(), None);
    }

    /// A page is its list: it derefs, iterates all three ways, and starts
    /// empty whatever `T` is.
    #[test]
    fn a_page_is_its_list() {
        struct NotDefault;
        assert!(Page::<NotDefault>::default().is_empty());

        let mut page: Page<i32> = [1, 2].into_iter().collect();
        page.push(3);
        for n in &mut page {
            *n *= 2;
        }
        assert_eq!((&page).into_iter().sum::<i32>(), 12);
        assert_eq!(page.into_iter().collect::<Vec<_>>(), [2, 4, 6]);
    }

    #[cfg(feature = "client")]
    #[test]
    fn a_query_is_a_query_string() {
        let ask = |query: Query| {
            let mut url = reqwest::Url::parse("https://x.example/l").unwrap();
            query.append_to(&mut url);
            url.query().map(str::to_owned)
        };
        assert_eq!(ask(Query::default()), None);
        assert_eq!(
            ask(Query::default().limit(5).before("a").after("b&c")),
            Some("limit=5&after_id=b%26c".into())
        );
        assert_eq!(
            ask(Query::default().before("a")),
            Some("before_id=a".into())
        );
    }
}
