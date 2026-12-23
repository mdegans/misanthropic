//! What a [browser use](crate::tool::ServerMethodDef) result says of the
//! browser: [`BrowserState`].

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::message::CacheControl;

/// The browser's [tabs] after a call, in the [`tool::Result`] of a browser
/// toolset member. The API writes the text the model reads from it.
///
/// Alone, it is the whole result of a tab-management call, and `new_tab`'s
/// must say which tab [opened](BrowserChange::tab_opened). Beside text it is
/// optional: send it when a tab, its title or its url changed. An error
/// result can't have one.
///
/// ```
/// use misanthropic::{
///     prompt::message::{BrowserChange, BrowserState, BrowserTab},
///     tool::Use,
/// };
///
/// let call = Use::new("new_tab", serde_json::Value::Null)
///     .with_toolset_name("browser");
/// let result = call.result(
///     BrowserState::default()
///         .tab(BrowserTab::new("tab-1", "Docs", "https://example.com/docs"))
///         .tab(BrowserTab::new("tab-2", "", "about:blank").active())
///         .change(BrowserChange::tab_opened("tab-2")),
/// );
/// ```
///
/// Titles and urls come from the page, and the model reads them: they can
/// carry a [prompt injection].
///
/// [tabs]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#track-tabs-and-page-state>
/// [prompt injection]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#security-considerations>
/// [`tool::Result`]: crate::tool::Result
#[derive(Clone, Debug, Default, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserState {
    /// Every open tab, not only those that changed. If there are any, exactly
    /// one is [active](BrowserTab::active).
    pub tabs: Vec<BrowserTab>,
    /// What the call did besides: tabs it opened and downloads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_changes: Vec<BrowserChange>,
    /// Use prompt caching. See [`Block::cache`] for more information.
    ///
    /// [`Block::cache`]: super::message::Block::cache
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl BrowserState {
    /// Add an open [`BrowserTab`].
    pub fn tab(mut self, tab: BrowserTab) -> Self {
        self.tabs.push(tab);
        self
    }

    /// Add a [`BrowserChange`].
    pub fn change(mut self, change: BrowserChange) -> Self {
        self.state_changes.push(change);
        self
    }
}

/// An open tab in a [`BrowserState`].
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserTab {
    /// An id you assign, which the model then names the tab by.
    pub tab_id: Cow<'static, str>,
    /// The page's title. Can be empty.
    pub title: Cow<'static, str>,
    /// The page's url. Can be empty.
    pub url: Cow<'static, str>,
    /// Whether calls that name no tab go to this one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
}

impl BrowserTab {
    /// A tab that isn't the [active](Self::active) one.
    pub fn new(
        tab_id: impl Into<Cow<'static, str>>,
        title: impl Into<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            tab_id: tab_id.into(),
            title: title.into(),
            url: url.into(),
            active: false,
        }
    }

    /// Make this the active tab.
    pub fn active(mut self) -> Self {
        self.active = true;
        self
    }
}

/// Something a call did besides, in a [`BrowserState`]. A [download] is
/// reported once per event, by an id you assign.
///
/// [download]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool#report-downloads>
#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BrowserChange {
    /// A tab opened and is still open.
    #[non_exhaustive]
    TabOpened {
        /// Its [`BrowserTab::tab_id`].
        tab_id: Cow<'static, str>,
    },
    /// A download started.
    #[non_exhaustive]
    DownloadStarted {
        /// The id you assign it.
        download_id: Cow<'static, str>,
        /// The url it is served from, after redirects.
        url: Cow<'static, str>,
    },
    /// A download finished.
    #[non_exhaustive]
    DownloadCompleted {
        /// The id you assigned it.
        download_id: Cow<'static, str>,
        /// The url it was served from, after redirects.
        url: Cow<'static, str>,
        /// Where it was saved, if another tool can read it there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<Cow<'static, str>>,
        /// Its size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_bytes: Option<u64>,
    },
    /// A download failed or was canceled.
    #[non_exhaustive]
    DownloadFailed {
        /// The id you assigned it.
        download_id: Cow<'static, str>,
        /// The url it was served from, after redirects.
        url: Cow<'static, str>,
        /// Why, if the browser says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<Cow<'static, str>>,
    },
}

impl BrowserChange {
    /// A [`TabOpened`](Self::TabOpened).
    pub fn tab_opened(tab_id: impl Into<Cow<'static, str>>) -> Self {
        Self::TabOpened {
            tab_id: tab_id.into(),
        }
    }

    /// A [`DownloadStarted`](Self::DownloadStarted).
    pub fn download_started(
        download_id: impl Into<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::DownloadStarted {
            download_id: download_id.into(),
            url: url.into(),
        }
    }

    /// A [`DownloadCompleted`](Self::DownloadCompleted).
    pub fn download_completed(
        download_id: impl Into<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
        path: Option<Cow<'static, str>>,
        size_bytes: Option<u64>,
    ) -> Self {
        Self::DownloadCompleted {
            download_id: download_id.into(),
            url: url.into(),
            path,
            size_bytes,
        }
    }

    /// A [`DownloadFailed`](Self::DownloadFailed).
    pub fn download_failed(
        download_id: impl Into<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
        error: Option<Cow<'static, str>>,
    ) -> Self {
        Self::DownloadFailed {
            download_id: download_id.into(),
            url: url.into(),
            error,
        }
    }
}
