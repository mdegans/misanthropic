//! One [`Page`] of a [paginated] list endpoint, and the [`Query`] that asks
//! for it.
//!
//! [`Client::models`] returns a [`Page`] of every model, and
//! [`Client::batches_page`] any page of the batches ([`Client::batches`]
//! streams them all, fetching pages as it goes). The Files API pages by an
//! opaque token instead of item ids, so its list has a [`files::Page`] and a
//! [`files::Query`] that work the same way.
//!
//! [`files::Page`]: crate::files::Page
//! [`files::Query`]: crate::files::Query
//! [paginated]: <https://platform.claude.com/docs/en/api/overview>
//! [`Client::models`]: crate::Client::models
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
}

// Not derived: a derive would ask for `T: Default`.
impl<T> Default for Page<T> {
    fn default() -> Self {
        Vec::new().into()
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

impl<T> FromIterator<T> for Page<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}

impl<T> IntoIterator for Page<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Page<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut Page<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.iter_mut()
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
    pub fn after(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.cursor = Some(Cursor::After(id.into()));
        self
    }

    /// End right before the item with this id. Replaces any other cursor.
    pub fn before(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.cursor = Some(Cursor::Before(id.into()));
        self
    }

    /// Add this to `url`'s query string.
    #[cfg(all(feature = "client", feature = "batch"))]
    pub(crate) fn append_to(&self, url: &mut reqwest::Url) {
        let limit = self.limit.map(|n| ("limit", Cow::from(n.to_string())));
        let cursor = self.cursor.as_ref().map(|cursor| match cursor {
            Cursor::After(id) => ("after_id", id.clone()),
            Cursor::Before(id) => ("before_id", id.clone()),
        });
        // Nothing to add, no `?`.
        if limit.is_some() || cursor.is_some() {
            url.query_pairs_mut()
                .extend_pairs(limit.into_iter().chain(cursor));
        }
    }
}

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

    #[cfg(all(feature = "client", feature = "batch"))]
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
