//! Batch [`Prompts`] and [`Batch`] responses, for [Message Batches]: many
//! prompts in one submission, at half the price, answered within 24 hours.
//!
//! Generic over the prompt type `P: Serialize` so callers can submit
//! [`Prompt`], [`CachedPrompt`], or any other serializable prompt wrapper
//! without conversion.
//!
//! ```no_run
//! use futures::TryStreamExt;
//! use misanthropic::{Client, Prompt, batch::{Batch, BatchResult}};
//!
//! # async fn run(client: Client) -> Result<(), Box<dyn std::error::Error>> {
//! let prompts = ["Hi!", "Hello?"].map(Prompt::user);
//! let pending = client.batch(prompts).await?;
//!
//! // Changed your mind? What has finished by then is kept.
//! client.batch_cancel(&pending).await?;
//!
//! // Poll every so often until the results are in.
//! if let Batch::Ready(ready) = client.batch_poll(pending).await? {
//!     for (_id, prompt, result) in &ready {
//!         let prompt = &prompt.messages[0];
//!         match result {
//!             BatchResult::Ok(message) => println!("{prompt} -> {message}"),
//!             BatchResult::Error(error) => eprintln!("{prompt}: {error}"),
//!             // Not run, so not billed: resubmit.
//!             BatchResult::Canceled | BatchResult::Expired => {}
//!             // Newer than this crate: keep it, raw. Or `TooLong`, which
//!             // `iter_missing` has too.
//!             other => eprintln!("{prompt}: {other:?}"),
//!         }
//!     }
//!     // Deleting is for good. Do it only if every result came through and
//!     // was understood.
//!     let unread = ready.iter_missing().count() + ready.iter_unknown().count();
//!     if unread == 0 {
//!         client.batch_delete(&ready).await?;
//!     }
//! }
//!
//! // Every batch in the workspace, newest first.
//! let mut batches = client.batches();
//! while let Some(meta) = batches.try_next().await? {
//!     println!("{}: {:?}, {:?}", meta.id, meta.status, meta.stats);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Prompts and their [`Id`]s are only here, not in the API: if the process
//! might not last as long as the batch does, save the [`Pending`] batch, which
//! serializes with all that it takes to poll it again.
//!
//! [Message Batches]: <https://platform.claude.com/docs/en/build-with-claude/batch-processing>
//! [`Prompt`]: crate::Prompt
//! [`CachedPrompt`]: crate::CachedPrompt
use std::{borrow::Cow, collections::HashMap, num::NonZeroU16, str::FromStr};

use reqwest::Url;
use serde::{Deserialize, Serialize, ser::SerializeSeq};
use std::time::{Duration, SystemTime};

use crate::{Page, client, response};

/// An immutable map of [`Id`] to prompts. Part of the [`Pending`] batch
/// returned by [`Client::batch`]. Unordered. O(1) lookup by [`Id`].
///
/// The type parameter `P` is the prompt type — typically
/// [`Prompt`](crate::Prompt) or [`CachedPrompt`](crate::CachedPrompt).
///
/// Collect one from prompts, or from pairs of an [`Id`] and a prompt, or use
/// [`Prompts::tagged`]. Only [`Ready`]'s methods take prompts out of it, by
/// their results.
///
/// [`Client::batch`]: crate::Client::batch
#[derive(derive_more::Deref)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
pub struct Prompts<P> {
    pub(crate) prompts: HashMap<Id, P>,
}

impl<P> std::fmt::Debug for Prompts<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(concat!(stringify!(Prompts), " { ... }"))
    }
}

impl<P> Prompts<P> {
    /// Get a prompt by its [`Id`]. Use `.keys()` to get all IDs or
    /// `.values()` to get all prompts.
    ///
    /// # Note:
    /// - A [`uuid::Uuid`] will also work here.
    pub fn get_id<I>(&self, id: I) -> Option<&P>
    where
        I: Into<Id>,
    {
        self.prompts.get(&id.into())
    }

    /// Try to get a prompt by string ID. Returns an error if the string is
    /// not a valid [`Id`]. Prefer using [`Prompts::get_id`] if possible.
    ///
    /// Ids are compared as strings, so a UUID is found only as it was written:
    /// hyphenated and in lower case, for one generated here. Parse another
    /// spelling as a [`uuid::Uuid`], for [`Prompts::get_id`].
    pub fn try_get<I>(&self, id: I) -> Result<Option<&P>, IdError>
    where
        I: AsRef<str>,
    {
        let s = id.as_ref();
        Ok(self.get(&Id::from_str(s)?))
    }

    /// Convert into the inner [`HashMap`] of prompts.
    pub fn into_inner(self) -> HashMap<Id, P> {
        self.prompts
    }
}

impl<P> Prompts<P> {
    /// Prompts under the caller's own [`Id`]s, or anything that may be one.
    ///
    /// ```
    /// use misanthropic::{Prompt, batch::Prompts};
    ///
    /// let prompts = Prompts::tagged([
    ///     ("order_42", Prompt::user("Hi!")),
    ///     ("order_43", Prompt::user("Hello?")),
    /// ])?;
    /// # assert_eq!(prompts.len(), 2);
    /// # Ok::<(), misanthropic::batch::IdError>(())
    /// ```
    ///
    /// # Errors
    /// [`IdError`] for an id the API doesn't take, and for one given twice.
    pub fn tagged<I>(
        prompts: impl IntoIterator<Item = (I, P)>,
    ) -> Result<Self, IdError>
    where
        I: TryInto<Id>,
        IdError: From<I::Error>,
    {
        prompts
            .into_iter()
            .try_fold(HashMap::new(), |mut prompts, (id, prompt)| {
                let id = id.try_into()?;
                match prompts.insert(id, prompt) {
                    Some(_) => Err(IdError::Duplicate { id: id.to_string() }),
                    None => Ok(prompts),
                }
            })
            .map(|prompts| Self { prompts })
    }
}

impl<P> FromIterator<P> for Prompts<P> {
    fn from_iter<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = P>,
    {
        Prompts {
            prompts: iter
                .into_iter()
                .map(|prompt| (Id::default(), prompt))
                .collect(),
        }
    }
}

/// Of the prompts under one [`Id`], the last is kept. [`Prompts::tagged`]
/// refuses them instead.
impl<P, I> FromIterator<(I, P)> for Prompts<P>
where
    I: Into<Id>,
{
    fn from_iter<I2>(iter: I2) -> Self
    where
        I2: IntoIterator<Item = (I, P)>,
    {
        Prompts {
            prompts: iter
                .into_iter()
                .map(|(id, prompt)| (id.into(), prompt))
                .collect(),
        }
    }
}

impl<P> IntoIterator for Prompts<P> {
    type Item = (Id, P);
    type IntoIter = std::collections::hash_map::IntoIter<Id, P>;

    fn into_iter(self) -> Self::IntoIter {
        self.prompts.into_iter()
    }
}

impl<'a, P> IntoIterator for &'a Prompts<P> {
    type Item = (&'a Id, &'a P);
    type IntoIter = std::collections::hash_map::Iter<'a, Id, P>;

    fn into_iter(self) -> Self::IntoIter {
        self.prompts.iter()
    }
}

impl<P: Serialize> Serialize for Prompts<P> {
    /// Serialize the [`Prompts`] as a list of `Request`s, which is what the
    /// API expects. The data will not be [`Clone`]d.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        // Outer wrapper to put the { "requests": [ ... ] }
        #[derive(Serialize)]
        struct Outer<'r, P: Serialize> {
            requests: Inner<'r, P>,
        }

        // Inner struct to serialize the actual sequence.
        struct Inner<'r, P> {
            prompts: &'r Prompts<P>,
        }

        // We serialize Prompts as a sequence of Requests. No allocations.
        impl<P: Serialize> Serialize for Inner<'_, P> {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                let mut seq =
                    serializer.serialize_seq(Some(self.prompts.len()))?;
                for (id, prompt) in self.prompts.iter() {
                    seq.serialize_element(&Request { id, prompt })?;
                }
                seq.end()
            }
        }

        // Serialize the inner struct as the structure Anthropic API expects.
        let wrapper = Outer {
            requests: Inner { prompts: self },
        };

        wrapper.serialize(serializer)
    }
}

crate::account::string_id! {
    /// The id (`msgbatch_…`) of a batch, as the API gives it out in
    /// [`Meta::id`]. Converts from a string, and from whatever has one: a
    /// [`Meta`], or a [`Pending`] or [`Ready`] batch. Not to be confused with
    /// the [`Id`] of a prompt in it.
    BatchId
}

impl From<Meta> for BatchId {
    fn from(meta: Meta) -> Self {
        meta.id
    }
}

impl From<&Meta> for BatchId {
    fn from(meta: &Meta) -> Self {
        meta.id.clone()
    }
}

impl<P> From<&Pending<P>> for BatchId {
    fn from(pending: &Pending<P>) -> Self {
        pending.meta().into()
    }
}

impl<P> From<&Ready<P>> for BatchId {
    fn from(ready: &Ready<P>) -> Self {
        ready.meta().into()
    }
}

/// The caller's id for a prompt in [`Prompts`], by which its result is found
/// (`custom_id`): 1 to 64 letters, digits, `-` and `_`, unique in the batch.
/// Not to be confused with the batch's own, a [`BatchId`].
///
/// The [`default`](Self::default) is a random UUID, and any [`uuid::Uuid`]
/// converts. To name your own, use [`Client::tagged_batch`], or parse one:
///
/// ```
/// use misanthropic::batch::Id;
///
/// let id: Id = "order_42".parse()?;
/// assert_eq!(id, "order_42");
/// assert!("order 42".parse::<Id>().is_err());
/// # Ok::<(), misanthropic::batch::IdError>(())
/// ```
///
/// [`Client::tagged_batch`]: crate::Client::tagged_batch
// Inline, so that it stays `Copy`. The unused bytes are zero, and the field
// order makes the derived `Ord` that of the string.
#[derive(Clone, Copy, Hash, Eq, PartialEq, PartialOrd, Ord)]
pub struct Id {
    bytes: [u8; Id::MAX_LEN],
    len: u8,
}

impl Id {
    /// The most characters the API takes.
    pub const MAX_LEN: usize = 64;

    /// The id as it is sent.
    pub fn as_str(&self) -> &str {
        // This can never panic, because there are two ways to make an `Id`:
        // from a UUID (36 characters) and from a string of 1 to `MAX_LEN`.
        // Both set `len` to how many bytes they wrote, all ASCII.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)])
            .expect("an Id is ASCII")
    }

    /// The UUID this id is, if it is one: always for one generated here.
    pub fn uuid(&self) -> Option<uuid::Uuid> {
        self.as_str().parse().ok()
    }
}

/// A new, random UUID.
impl Default for Id {
    fn default() -> Self {
        // If this becomes a bottleneck, we can use a thread-local RNG, but
        // it's unlikely to be a problem. Batch creation is not a hot path.
        uuid::Uuid::new_v4().into()
    }
}

impl From<uuid::Uuid> for Id {
    fn from(uuid: uuid::Uuid) -> Self {
        let mut bytes = [0; Self::MAX_LEN];
        let len = uuid.hyphenated().encode_lower(&mut bytes).len() as u8;
        Id { bytes, len }
    }
}

impl FromStr for Id {
    type Err = IdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
        if !(1..=Self::MAX_LEN).contains(&s.len()) || !s.bytes().all(allowed) {
            return Err(IdError::Invalid { id: s.into() });
        }
        let mut bytes = [0; Self::MAX_LEN];
        // All of them: there are no more than fit.
        for (to, from) in bytes.iter_mut().zip(s.bytes()) {
            *to = from;
        }
        let len = s.len() as u8;
        Ok(Id { bytes, len })
    }
}

impl TryFrom<&str> for Id {
    type Error = IdError;

    fn try_from(id: &str) -> Result<Self, Self::Error> {
        id.parse()
    }
}

impl TryFrom<String> for Id {
    type Error = IdError;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        id.parse()
    }
}

impl TryFrom<&String> for Id {
    type Error = IdError;

    fn try_from(id: &String) -> Result<Self, Self::Error> {
        id.parse()
    }
}

impl AsRef<str> for Id {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for Id {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Id {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl std::fmt::Debug for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_tuple("Id").field(&self.as_str()).finish()
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

impl Serialize for Id {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Cow::<str>::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for Id {
    fn schema_name() -> Cow<'static, str> {
        "BatchPromptId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "The caller's id for a prompt in a batch.",
            "pattern": "^[a-zA-Z0-9_-]{1,64}$",
        })
    }
}

/// An [`Id`] the API would refuse the whole batch for.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IdError {
    /// Not 1 to 64 letters, digits, `-` and `_`.
    #[error(
        "invalid id `{id}` for a prompt in a batch: it must be 1 to {} letters, \
         digits, `-` or \
         `_`",
        Id::MAX_LEN
    )]
    Invalid {
        /// What was given.
        id: String,
    },
    /// Two prompts of one batch have it.
    #[error("the prompt id `{id}` is not unique in its batch")]
    Duplicate {
        /// The repeated id.
        id: String,
    },
}

/// For an [`Id`] that needs no checking, where one that does could be given.
impl From<std::convert::Infallible> for IdError {
    fn from(never: std::convert::Infallible) -> Self {
        match never {}
    }
}

/// An individual `Request` in a batch. A prompt with a custom [`Id`]. The only
/// way to create a [`Request`] is through the [`Client`].
///
/// [`Client`]: crate::Client
#[derive(Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "BatchRequest_for_{P}"))]
struct Request<'r, P: Serialize> {
    /// The caller's id for this request, echoed on its result.
    #[serde(rename = "custom_id")]
    id: &'r Id,
    /// The request body.
    #[serde(rename = "params")]
    prompt: &'r P,
}

/// The `requests` body [`Prompts`] serialize to — the schema mirror of the
/// hand-written `Serialize` above.
#[cfg(feature = "json-schema")]
#[derive(schemars::JsonSchema)]
#[schemars(rename = "BatchRequests_for_{P}")]
#[allow(dead_code)] // never built: only its schema is used
struct PromptsWire<P: Serialize + 'static> {
    /// One entry per prompt.
    requests: Vec<Request<'static, P>>,
}

/// Reads what [`Prompts`] serialize to. Refuses two prompts under one [`Id`],
/// of which one would be lost.
impl<'de, P: Deserialize<'de>> Deserialize<'de> for Prompts<P> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Outer<P> {
            requests: Vec<Inner<P>>,
        }

        #[derive(Deserialize)]
        struct Inner<P> {
            custom_id: Id,
            params: P,
        }

        let outer = Outer::deserialize(deserializer)?;
        let prompts = outer.requests.into_iter();
        Self::tagged(prompts.map(|inner| (inner.custom_id, inner.params)))
            .map_err(serde::de::Error::custom)
    }
}

/// The `{"requests": [{"custom_id", "params"}, …]}` body.
#[cfg(feature = "json-schema")]
impl<P: Serialize + schemars::JsonSchema + 'static> schemars::JsonSchema
    for Prompts<P>
{
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        PromptsWire::<P>::schema_name()
    }

    fn json_schema(
        generator: &mut schemars::SchemaGenerator,
    ) -> schemars::Schema {
        generator.subschema_for::<PromptsWire<P>>()
    }
}

/// A [`Page`] of [`Meta`]data, from [`Client::batches_page`].
///
/// [`Client::batches_page`]: crate::Client::batches_page
pub type Batches = Page<Meta>;

/// An Anthropic [`message_batch`] response with [`Batch`] metadata.
///
/// It stands for its batch wherever a [`Client`](crate::Client) method takes
/// one: it converts to its [`BatchId`].
///
/// [`message_batch`]: <https://platform.claude.com/docs/en/api/messages/batches/retrieve>
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type")]
#[serde(rename = "message_batch")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "BatchMeta",
        transform = crate::json_schema::Tag("message_batch")
    )
)]
#[non_exhaustive]
pub struct Meta {
    /// Anthropic-assigned id of the batch. Format may change.
    pub id: BatchId,
    /// Anthropic `processing_status` of the batch.
    #[serde(rename = "processing_status")]
    pub status: Status,
    /// Statistics for the batch (`request_counts`).
    #[serde(rename = "request_counts")]
    pub stats: Stats,
    /// Time the batch was created. An RFC 3339 string on the wire, like
    /// the other times here; `chrono`, `time` and `jiff` convert from a
    /// [`SystemTime`].
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub created_at: SystemTime,
    /// Time the batch expires.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub expires_at: SystemTime,
    /// Time the batch ended.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub ended_at: Option<SystemTime>,
    /// Time cancellation was asked for, if it was.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub cancel_initiated_at: Option<SystemTime>,
    /// Time the batch was archived, and its results became unavailable: 29
    /// days after it was created.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub archived_at: Option<SystemTime>,
    /// Results URL. Available after processing ends. A `.jsonl` file with
    /// responses.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::Uri>")
    )]
    pub results_url: Option<Url>,
}

impl Meta {
    /// How long a batch may take before it expires.
    const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

    /// Take one off a count of [`Self::stats`], which stops at zero (and logs
    /// an error) if the API counted fewer than its results hold.
    fn one_fewer(
        &mut self,
        #[cfg_attr(not(feature = "log"), allow(unused_variables))] name: &str,
        count: fn(&mut Stats) -> &mut u32,
    ) {
        let count = count(&mut self.stats);
        #[cfg(feature = "log")]
        if *count == 0 {
            log::error!("meta.stats.{name} underflowed for batch: {}", self.id);
        }
        *count = count.saturating_sub(1);
    }

    /// The metadata of a batch submitted now, for tests: still
    /// [`InProgress`](Status::InProgress), and expiring in 24 hours.
    ///
    /// ```rust
    /// # use misanthropic::batch::{Meta, Stats, Status};
    /// let meta = Meta::new("msgbatch_0123")
    ///     .status(Status::Ended)
    ///     .stats(Stats::default().succeeded(2).errored(1));
    /// ```
    pub fn new(id: impl Into<BatchId>) -> Self {
        let created_at = SystemTime::now();
        Self {
            id: id.into(),
            status: Status::InProgress,
            stats: Stats::default(),
            created_at,
            // This can never panic, because a day from now is a time any
            // system can tell.
            expires_at: created_at + Self::LIFETIME,
            ended_at: None,
            cancel_initiated_at: None,
            archived_at: None,
            results_url: None,
        }
    }

    /// Set the [`status`](Self::status).
    pub fn status(mut self, status: Status) -> Self {
        self.status = status;
        self
    }

    /// Set the [`stats`](Self::stats).
    pub fn stats(mut self, stats: Stats) -> Self {
        self.stats = stats;
        self
    }

    /// Set [`created_at`](Self::created_at).
    pub fn created_at(mut self, at: impl Into<SystemTime>) -> Self {
        self.created_at = at.into();
        self
    }

    /// Set [`expires_at`](Self::expires_at).
    pub fn expires_at(mut self, at: impl Into<SystemTime>) -> Self {
        self.expires_at = at.into();
        self
    }

    /// Set [`ended_at`](Self::ended_at).
    pub fn ended_at(mut self, at: impl Into<Option<SystemTime>>) -> Self {
        self.ended_at = at.into();
        self
    }

    /// Set [`cancel_initiated_at`](Self::cancel_initiated_at).
    pub fn cancel_initiated_at(
        mut self,
        at: impl Into<Option<SystemTime>>,
    ) -> Self {
        self.cancel_initiated_at = at.into();
        self
    }

    /// Set [`archived_at`](Self::archived_at).
    pub fn archived_at(mut self, at: impl Into<Option<SystemTime>>) -> Self {
        self.archived_at = at.into();
        self
    }

    /// Set the [`results_url`](Self::results_url).
    pub fn results_url(mut self, url: impl Into<Option<Url>>) -> Self {
        self.results_url = url.into();
        self
    }
}

/// What [`Client::batch_delete`] deleted.
///
/// [`Client::batch_delete`]: crate::Client::batch_delete
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type")]
#[serde(rename = "message_batch_deleted")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "BatchDeleted",
        transform = crate::json_schema::Tag("message_batch_deleted")
    )
)]
#[non_exhaustive]
pub struct Deleted {
    /// The [`Meta::id`] of the batch that is gone. The wire repeats it under
    /// the deprecated key `id`, which is ignored.
    #[serde(rename = "message_batch_id")]
    pub id: BatchId,
}

impl Deleted {
    /// The deletion of the batch with this id, for tests.
    pub fn new(id: impl Into<BatchId>) -> Self {
        Self { id: id.into() }
    }
}

/// Anthropic `processing_status` for [`Prompts`]. Member of [`Meta`]data.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "BatchStatus"))]
#[non_exhaustive]
pub enum Status {
    /// Processing is in progress.
    InProgress,
    /// Batch is canceling: requests already running may still finish.
    Canceling,
    /// Processing has ended, a cancellation included.
    Ended,
    /// A status this crate doesn't know, by its wire name. Not an end: a
    /// batch in it is still [`Pending`].
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

/// Request statistics for a batch of [`Prompts`]. All requests count as
/// [`processing`](Self::processing) until the whole batch has ended.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "BatchStats"))]
#[non_exhaustive]
pub struct Stats {
    /// Number of processing requests.
    pub processing: u32,
    /// Number of successful requests.
    pub succeeded: u32,
    /// Number of failed requests.
    pub errored: u32,
    /// Number of canceled requests.
    pub canceled: u32,
    /// Number of expired requests.
    pub expired: u32,
}

impl Stats {
    /// Set the number of [`processing`](Self::processing) requests.
    pub fn processing(mut self, n: u32) -> Self {
        self.processing = n;
        self
    }

    /// Set the number of [`succeeded`](Self::succeeded) requests.
    pub fn succeeded(mut self, n: u32) -> Self {
        self.succeeded = n;
        self
    }

    /// Set the number of [`errored`](Self::errored) requests.
    pub fn errored(mut self, n: u32) -> Self {
        self.errored = n;
        self
    }

    /// Set the number of [`canceled`](Self::canceled) requests.
    pub fn canceled(mut self, n: u32) -> Self {
        self.canceled = n;
        self
    }

    /// Set the number of [`expired`](Self::expired) requests.
    pub fn expired(mut self, n: u32) -> Self {
        self.expired = n;
        self
    }
}

/// A `Batch` of prompts that can be in one of two states: [`Pending`] or
/// [`Ready`]. Because Anthropic has no way to call back to the client, the user
/// must poll the API using [`Client::batch_poll`] until the Batch is [`Ready`]
/// (see [`Batch::is_ready`]).
///
/// [`Client::batch_poll`]: crate::Client::batch_poll
// Anthropic should really add a webhook or something.
#[derive(derive_more::IsVariant)]
pub enum Batch<P> {
    /// Needs more [`crate::Client::batch_poll`]ing.
    Pending(Pending<P>),
    /// Results are [`Ready`]. See [`Ready::get_result`] for getting individual
    /// prompt completions.
    ///
    /// # Note:
    /// - They are not guaranteed to be complete. Some requests might have been
    ///   canceled or expired. You will have to re-submit those. See [`Ready`]
    ///   for methods to remove them for resubmission.
    Ready(Ready<P>),
}

// Manual Serialize: as the one it is, with nothing to say which.
impl<P: Serialize> Serialize for Batch<P> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Batch::Pending(p) => p.serialize(serializer),
            Batch::Ready(r) => r.serialize(serializer),
        }
    }
}

/// A pending [`Batch`] containing prompts and [`Meta`]data with
/// processing details, from [`Client::batch`]. [`Client::batch_poll`] turns
/// it into a [`Ready`] one.
///
/// Save it, and a process that starts later can go on polling:
///
/// ```
/// use misanthropic::{Prompt, batch::{Id, Meta, Pending}};
///
/// # let prompts = [(Id::default(), Prompt::user("Hi!"))];
/// # let pending = Pending::new(prompts, Meta::new("msgbatch_0123"));
/// let saved = serde_json::to_string(&pending)?;
///
/// let pending: Pending<Prompt> = serde_json::from_str(&saved)?;
/// assert_eq!(pending.meta().id.as_str(), "msgbatch_0123");
/// # Ok::<(), serde_json::Error>(())
/// ```
///
/// It has the prompts, but no MCP server's token in them (see
/// [`Token`](crate::key::Token)), which polling doesn't need and submitting one
/// again does.
///
/// [`Client::batch`]: crate::Client::batch
/// [`Client::batch_poll`]: crate::Client::batch_poll
#[derive(Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "PendingBatch_for_{P}",
        bound = "P: Serialize + schemars::JsonSchema + 'static"
    )
)]
pub struct Pending<P> {
    /// What the batch was submitted with.
    pub(crate) prompts: Prompts<P>,
    /// The batch, last polled: its id is what polling needs.
    pub(crate) meta: Meta,
}

impl<P> Pending<P> {
    /// Pick up a batch that is already submitted, from the prompts it was
    /// submitted with, each under the same [`Id`], and its [`Meta`]data. For
    /// one that wasn't saved as a whole, and for tests.
    ///
    /// ```no_run
    /// # use misanthropic::{Client, Prompt, batch::{Id, Pending}};
    /// # async fn resume(
    /// #     client: Client,
    /// #     saved_id: misanthropic::BatchId,
    /// #     saved_prompts: Vec<(Id, Prompt)>,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// let meta = client.batch_meta(saved_id).await?;
    /// let batch = client.batch_poll(Pending::new(saved_prompts, meta)).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new<It, I>(prompts: It, meta: Meta) -> Self
    where
        It: IntoIterator<Item = (I, P)>,
        I: Into<Id>,
    {
        Self {
            prompts: prompts.into_iter().collect(),
            meta,
        }
    }

    /// Returns the `message_batch` [`Meta`]data of the batch.
    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// Returns the [`Status`] of the batch, last polled.
    pub fn status(&self) -> Status {
        self.meta.status.clone()
    }

    /// Returns true if the batch is done processing.
    pub fn is_done(&self) -> bool {
        matches!(self.meta.status, Status::Ended)
    }

    /// Returns the [`Url`] where the results of the batch can be found if the
    /// processing status is `Ended`. This points to a `.jsonl` file.
    pub fn results_url(&self) -> Option<&Url> {
        self.meta.results_url.as_ref()
    }

    /// Get the [`Prompts`] from the response. This is a map-like interface.
    /// The [`Prompts`] are immutable.
    pub fn prompts(&self) -> &Prompts<P> {
        &self.prompts
    }

    /// Decompose the batch into its parts.
    pub fn decompose(self) -> (Prompts<P>, Meta) {
        (self.prompts, self.meta)
    }
}

// Manual, unbounded: mirrors `Prompts`'s impl so a `Pending` is `Debug`
// regardless of whether `P` is. Prompt bodies are large and often
// sensitive; printing a placeholder is also the kinder default.
impl<P> std::fmt::Debug for Pending<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct(stringify!(Pending))
            .field("prompts", &self.prompts)
            .field("meta", &self.meta)
            .finish()
    }
}

/// A [`Client::batch_poll`] failure that hands back the [`Pending`] batch it
/// was polling.
///
/// [`Client::batch_poll`] takes its [`Pending`] by value, so without this a
/// transient edge failure — a gateway 503, a reset connection — would destroy
/// in-flight batch state that cost real money to submit and that cannot be
/// reconstructed from the batch's [`Meta::id`] alone.
///
/// There is deliberately **no** `From<Error<P>> for client::Error`: `?` must
/// not silently drop a live batch on the floor. Destructure the error and
/// decide what to do — retry the poll, or persist the batch somewhere before
/// giving up. Use [`Error::into_pending`] (or the [`From`] impl) when you have
/// already classified the cause and only want the batch back.
///
/// [`Client::batch_poll`]: crate::Client::batch_poll
///
/// ```no_run
/// # #[cfg(feature = "batch")]
/// # async fn poll_with_retry<P>(
/// #     client: &misanthropic::Client,
/// #     mut pending: misanthropic::batch::Pending<P>,
/// # ) -> Result<misanthropic::batch::Batch<P>, misanthropic::batch::Error<P>> {
/// loop {
///     match client.batch_poll(pending).await {
///         Ok(batch) => return Ok(batch),
///         Err(misanthropic::batch::Error { client_error, pending: batch }) => {
///             if !client_error.is_retryable() {
///                 // Give the batch back to the caller rather than lose it.
///                 return Err(misanthropic::batch::Error { client_error, pending: batch });
///             }
///             pending = batch;
///             // Wait here: `client::Error::retry_after`, or longer each time.
///         }
///     }
/// }
/// # }
/// ```
#[derive(thiserror::Error)]
#[error("{client_error}")]
pub struct Error<P> {
    /// Why the poll failed.
    #[source]
    pub client_error: client::Error,
    /// The batch that was being polled, intact and safe to poll again.
    pub pending: Pending<P>,
}

impl<P> Error<P> {
    /// Take the [`Pending`] batch, discarding the cause.
    pub fn into_pending(self) -> Pending<P> {
        self.pending
    }

    /// Split into the cause and the batch.
    pub fn decompose(self) -> (client::Error, Pending<P>) {
        (self.client_error, self.pending)
    }
}

impl<P> From<Error<P>> for Pending<P> {
    fn from(error: Error<P>) -> Self {
        error.pending
    }
}

// Manual and unbounded for the same reason as `Pending`'s: `P` is never
// formatted, so `Error<P>` is `Debug` (and therefore `std::error::Error`)
// whatever `P` is. A derive would add a `P: Debug` bound.
impl<P> std::fmt::Debug for Error<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct(stringify!(Error))
            .field("client_error", &self.client_error)
            .field("pending", &self.pending)
            .finish()
    }
}

/// A completed batch of prompts with [`BatchResult`]s.
pub struct Ready<P> {
    /// The prompts that were processed. It is guaranteed that every [`Id`] in
    /// `results` is in `pending.prompts`.
    pub(crate) pending: Pending<P>,
    /// The results of processing the prompts. It is guaranteed that every
    /// [`Id`] in `results` is in `pending.prompts`.
    pub(crate) results: HashMap<Id, BatchResult>,
}

// Manual Serialize for Ready (P may or may not be Serialize at this point).
impl<P: Serialize> Serialize for Ready<P> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("Ready", 2)?;
        s.serialize_field("pending", &self.pending)?;
        s.serialize_field("results", &self.results)?;
        s.end()
    }
}

impl<P> Ready<P> {
    /// Pair a batch with its results, e.g. from [`Client::batch_results`] or
    /// made up for a test. A result whose [`Id`] is not among the batch's
    /// prompts is dropped (logged with the `log` feature).
    ///
    /// [`Client::batch_results`]: crate::Client::batch_results
    pub fn new(
        pending: Pending<P>,
        results: impl IntoIterator<Item = (Id, BatchResult)>,
    ) -> Self {
        // Every method here relies on each result having its prompt.
        let results = results
            .into_iter()
            .filter(|(id, _)| {
                let known = pending.prompts.contains_key(id);
                #[cfg(feature = "log")]
                if !known {
                    // Not the id, which could quote the credential.
                    log::warn!(
                        "Received a result for an unknown id: see \
                         `Ready::iter_unknown`."
                    );
                }
                known
            })
            .collect();
        Self { pending, results }
    }

    /// Returns the `message_batch` [`Meta`]data of the batch.
    pub fn meta(&self) -> &Meta {
        self.pending.meta()
    }

    /// Get the result for a specific prompt by its [`Id`].
    pub fn get_result(&self, id: Id) -> Option<&BatchResult> {
        self.results.get(&id)
    }

    /// Decompose the batch into its parts. This is a one-way operation.
    pub fn decompose(self) -> (Pending<P>, HashMap<Id, BatchResult>) {
        (self.pending, self.results)
    }

    /// Iterate over successful prompts and their [`response::Message`]s.
    ///
    /// Successful means only that the API answered: check
    /// [`disposition()`](response::Message::disposition) before using a
    /// message. A refused or clipped turn is here too, and so is one with a
    /// stop reason this crate doesn't know ([`StopReason::Other`]) or with a
    /// content block it doesn't ([`Message::has_unknown`]): the result is
    /// paid for. To refuse the latter, use [`Message::deny_unknown`].
    ///
    /// [`StopReason::Other`]: response::StopReason::Other
    /// [`Message::has_unknown`]: response::Message::has_unknown
    /// [`Message::deny_unknown`]: response::Message::deny_unknown
    pub fn iter_ok(&self) -> impl Iterator<Item = (&P, &response::Message)> {
        self.results.iter().filter_map(|(id, result)| {
            if let BatchResult::Ok(msg) = result {
                Some((self.pending.prompts.get(id)?, msg))
            } else {
                None
            }
        })
    }

    /// Take out each result that `is` one of these, with its prompt, and count
    /// it off. None is left out: every result has its prompt (see [`Self::new`]).
    fn remove(
        &mut self,
        name: &str,
        count: fn(&mut Stats) -> &mut u32,
        is: fn(&BatchResult) -> bool,
    ) -> impl Iterator<Item = (P, BatchResult)> {
        let removed: Vec<_> = self
            .results
            .extract_if(|_, result| is(result))
            .filter_map(|(id, result)| {
                self.pending.meta.one_fewer(name, count);
                Some((self.pending.prompts.prompts.remove(&id)?, result))
            })
            .collect();
        removed.into_iter()
    }

    /// Remove all prompts and [`response::Message`]s from the batch with
    /// successful results. This is a one-way operation.
    pub fn remove_ok(&mut self) -> Vec<(P, response::Message)> {
        self.remove("succeeded", |s| &mut s.succeeded, BatchResult::is_ok)
            .filter_map(|(prompt, result)| match result {
                BatchResult::Ok(message) => Some((prompt, message)),
                _ => None,
            })
            .collect()
    }

    /// Iterate over errored prompts and their [`client::AnthropicError`]s.
    pub fn iter_errors(
        &self,
    ) -> impl Iterator<Item = (&P, &client::AnthropicError)> {
        self.results.iter().filter_map(|(id, result)| {
            if let BatchResult::Error(e) = result {
                Some((self.pending.prompts.get(id)?, e))
            } else {
                None
            }
        })
    }

    /// Remove all errored prompts and their [`client::AnthropicError`]s from
    /// the batch. This is a one-way operation.
    pub fn remove_errors(&mut self) -> Vec<(P, client::AnthropicError)> {
        self.remove("errored", |s| &mut s.errored, BatchResult::is_error)
            .filter_map(|(prompt, result)| match result {
                BatchResult::Error(error) => Some((prompt, error)),
                _ => None,
            })
            .collect()
    }

    /// Iterate over canceled prompts.
    pub fn iter_canceled(&self) -> impl Iterator<Item = &P> {
        self.results.iter().filter_map(|(id, result)| {
            if result.is_canceled() {
                self.pending.prompts.get(id)
            } else {
                None
            }
        })
    }

    /// Remove all prompts from the batch that were canceled.
    pub fn remove_canceled(&mut self) -> Vec<P> {
        self.remove("canceled", |s| &mut s.canceled, BatchResult::is_canceled)
            .map(|(prompt, _)| prompt)
            .collect()
    }

    /// Iterate over expired prompts.
    pub fn iter_expired(&self) -> impl Iterator<Item = &P> {
        self.results.iter().filter_map(|(id, result)| {
            if result.is_expired() {
                self.pending.prompts.get(id)
            } else {
                None
            }
        })
    }

    /// Remove all prompts from the batch that expired.
    pub fn remove_expired(&mut self) -> Vec<P> {
        self.remove("expired", |s| &mut s.expired, BatchResult::is_expired)
            .map(|(prompt, _)| prompt)
            .collect()
    }

    /// Iterate over the prompts whose result is not here: the API sent none, or
    /// sent one that did not parse, both of which [`iter`](Self::iter) leaves
    /// out, or one that was too long to keep, which is a
    /// [`BatchResult::TooLong`] there. Every prompt should have one, so this should be empty;
    /// check it, and [`iter_unknown`](Self::iter_unknown), before
    /// [`Client::batch_delete`] deletes the results.
    ///
    /// [`Client::batch_delete`]: crate::Client::batch_delete
    pub fn iter_missing(&self) -> impl Iterator<Item = (Id, &P)> {
        self.pending
            .prompts
            .iter()
            .filter(|(id, _)| {
                self.results.get(id).is_none_or(BatchResult::is_too_long)
            })
            .map(|(id, prompt)| (*id, prompt))
    }

    /// Iterate over the prompts whose result is of a type this crate doesn't
    /// know, and that result as the API sent it. Not
    /// [missing](Self::iter_missing): it is here, only not understood.
    pub fn iter_unknown(
        &self,
    ) -> impl Iterator<Item = (&P, &serde_json::Value)> {
        self.results.iter().filter_map(|(id, result)| {
            if let BatchResult::Other(value) = result {
                Some((self.pending.prompts.get(id)?, value))
            } else {
                None
            }
        })
    }

    /// Iterate over all prompts and their [`BatchResult`]s by reference.
    ///
    /// To consume the batch into owned `(Id, P, BatchResult)` triples, use the
    /// [`IntoIterator`] impl directly (`for … in ready`, `.into_iter()`, or
    /// `.collect()`).
    pub fn iter(&self) -> Iter<'_, P> {
        Iter {
            prompts: &self.pending.prompts,
            results: self.results.iter(),
        }
    }
}

/// Owning iterator over a [`Ready`] batch, yielding `(Id, prompt, BatchResult)`
/// triples. Created by [`Ready`]'s [`IntoIterator`] impl.
pub struct IntoIter<P> {
    /// Drained as `results` is consumed; every `results` [`Id`] is present here.
    prompts: HashMap<Id, P>,
    results: std::collections::hash_map::IntoIter<Id, BatchResult>,
}

impl<P> Iterator for IntoIter<P> {
    type Item = (Id, P, BatchResult);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, result) = self.results.next()?;
        // This can never panic, because `Ready::new`, the only way to make a
        // `Ready`, keeps no result without its prompt, and they are only
        // removed together.
        let prompt = self.prompts.remove(&id).expect("a prompt");
        Some((id, prompt, result))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.results.size_hint()
    }
}

impl<P> ExactSizeIterator for IntoIter<P> {}

impl<P> IntoIterator for Ready<P> {
    type Item = (Id, P, BatchResult);
    type IntoIter = IntoIter<P>;

    fn into_iter(self) -> Self::IntoIter {
        let (pending, results) = self.decompose();
        IntoIter {
            prompts: pending.prompts.into_inner(),
            results: results.into_iter(),
        }
    }
}

/// Borrowing iterator over a [`Ready`] batch, yielding `(Id, &prompt,
/// &BatchResult)` triples. Created by [`Ready::iter`] or `&Ready`'s
/// [`IntoIterator`].
pub struct Iter<'a, P> {
    prompts: &'a Prompts<P>,
    results: std::collections::hash_map::Iter<'a, Id, BatchResult>,
}

impl<'a, P> Iterator for Iter<'a, P> {
    type Item = (Id, &'a P, &'a BatchResult);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, result) = self.results.next()?;
        Some((*id, &self.prompts[id], result))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.results.size_hint()
    }
}

impl<P> ExactSizeIterator for Iter<'_, P> {}

impl<'a, P> IntoIterator for &'a Ready<P> {
    type Item = (Id, &'a P, &'a BatchResult);
    type IntoIter = Iter<'a, P>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Helper for deserializing batch results from the API's JSONL format.
///
/// Uses `'static` lifetime because batch results are deserialized from
/// owned `serde_json::Value` data (the JSONL response is downloaded as a
/// String and parsed via Value intermediate to avoid borrow issues).
#[derive(Deserialize)]
pub(crate) struct IdentifiedBatchResult {
    #[serde(rename = "custom_id")]
    pub(crate) id: Id,
    pub(crate) result: BatchResult,
}

impl IdentifiedBatchResult {
    /// The id in the `start` of a line, if it comes before the result, as the
    /// API has it.
    #[cfg(feature = "client")]
    fn id_in(start: &[u8]) -> Option<Id> {
        /// Reads an object up to its id, and stops there.
        struct UpToId<'a>(&'a mut Option<Id>);

        impl<'de> serde::de::Visitor<'de> for UpToId<'_> {
            type Value = ();

            fn expecting(
                &self,
                f: &mut std::fmt::Formatter,
            ) -> std::fmt::Result {
                f.write_str("a batch result")
            }

            fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                while let Some(key) = map.next_key::<String>()? {
                    if key == "custom_id" {
                        *self.0 = Some(map.next_value()?);
                        return Ok(());
                    }
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
                Ok(())
            }
        }

        let mut id = None;
        let mut json = serde_json::Deserializer::from_slice(start);
        // Always an error, as the line is cut off: what was found is in `id`.
        let _ =
            serde::Deserializer::deserialize_map(&mut json, UpToId(&mut id));
        id
    }

    /// Parse one line of the results.
    #[cfg(feature = "client")]
    pub(crate) fn parse(line: &str) -> serde_json::Result<Self> {
        // By way of a `Value`, so that nothing borrows from the line.
        serde_json::from_value(serde_json::from_str(line)?)
    }
}

/// A line of batch results.
#[cfg(feature = "client")]
pub(crate) enum Line {
    /// All of it, without its line break.
    Whole(String),
    /// It was longer than the limit, and is not kept, but for whose it is, if
    /// its start says so.
    TooLong(Option<Id>),
}

/// Cuts batch results into their lines as they come, so that only one has to be
/// held at a time.
#[cfg(feature = "client")]
pub(crate) struct Lines {
    /// The current line so far.
    line: Vec<u8>,
    /// The most bytes to hold of it.
    limit: usize,
    /// It was longer than that, and what is left of it is passed over.
    skip: bool,
}

#[cfg(feature = "client")]
impl Lines {
    pub(crate) fn with_limit(limit: usize) -> Self {
        Self {
            line: Vec::new(),
            limit,
            skip: false,
        }
    }

    /// The lines that `bytes` complete, and one that they make too long.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<Line> {
        let mut lines = Vec::new();
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            let line = piece.strip_suffix(b"\n").unwrap_or(piece);
            if !self.skip {
                let room = self.limit.saturating_sub(self.line.len());
                // `None` if there is room for more than all of it.
                let fits = line.get(..room).unwrap_or(line);
                self.line.extend_from_slice(fits);
                if fits.len() < line.len() {
                    let start = std::mem::take(&mut self.line);
                    let id = IdentifiedBatchResult::id_in(&start);
                    lines.push(Line::TooLong(id));
                    self.skip = true;
                }
            }
            if line.len() < piece.len() {
                lines.extend(self.end());
            }
        }
        lines
    }

    /// The line so far, which has ended, unless it is blank or was already
    /// [`TooLong`](Line::TooLong).
    pub(crate) fn end(&mut self) -> Option<Line> {
        let line = std::mem::take(&mut self.line);
        if std::mem::take(&mut self.skip) || line.trim_ascii().is_empty() {
            return None;
        }
        Some(Line::Whole(String::from_utf8_lossy(&line).into_owned()))
    }
}

/// A [`BatchResult`] is the result of processing a prompt in a batch.
///
/// The API returns different content keys per variant:
/// - `succeeded` → `{ "type": "succeeded", "message": { ... } }`
/// - `errored` → `{ "type": "errored", "error": { "type": "error", "error": { ... } } }`
///   (the inner `error` object is the actual [`client::AnthropicError`] body)
/// - `canceled` / `expired` → `{ "type": "canceled" }` (no content)
///
/// It serializes back to the same shapes. Response data is always owned
/// (`'static`) since it is deserialized from the batch results JSONL
/// download.
// `Ok` is the hot payload — boxing it to flatter the rare marker arms would
// tax every successful result. Permanent allow, not a deferral (see the same
// reasoning at `Stream::new`).
#[allow(clippy::large_enum_variant)]
#[derive(Debug, derive_more::IsVariant)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub enum BatchResult {
    /// The batch was canceled and this prompt was not processed.
    Canceled,
    /// The batch expired and this prompt was not processed.
    Expired,
    /// Successful response to a prompt.
    Ok(response::Message),
    /// Error response to a prompt.
    Error(client::AnthropicError),
    /// The API has a result, but it is longer than this many bytes, the
    /// `Client::buffer_limit`, and was not kept. Not from the API. To get it,
    /// set a higher limit and ask again, with `Client::batch_results` say.
    /// It counts as [missing](Ready::iter_missing).
    #[non_exhaustive]
    TooLong {
        /// The limit, in bytes.
        limit: usize,
    },
    /// A result of a `type` this crate doesn't know, as the API sent it.
    Other(serde_json::Value),
}

impl BatchResult {
    /// [`TooLong`](Self::TooLong), for a test of what you do with one.
    pub fn too_long(limit: usize) -> Self {
        Self::TooLong { limit }
    }
}

/// The wire shape of a [`BatchResult`] this crate knows.
#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
enum BatchResultRepr<'a> {
    Canceled,
    Expired,
    Succeeded { message: &'a response::Message },
    Errored { error: ErrorEnvelope },
    TooLong { limit: usize },
}

/// The `{"type": "error", "error": …}` an errored result's error comes in.
#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
enum ErrorEnvelope {
    Error {
        /// Without its request id, which goes beside it.
        error: client::AnthropicErrorWire,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<Cow<'static, str>>,
    },
}

impl From<&client::AnthropicError> for ErrorEnvelope {
    fn from(error: &client::AnthropicError) -> Self {
        let mut error = client::AnthropicErrorWire::from(error);
        let request_id = error.request_id.take();
        Self::Error { error, request_id }
    }
}

impl Serialize for BatchResult {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Canceled => BatchResultRepr::Canceled,
            Self::Expired => BatchResultRepr::Expired,
            Self::Ok(message) => BatchResultRepr::Succeeded { message },
            Self::Error(error) => BatchResultRepr::Errored {
                error: error.into(),
            },
            Self::TooLong { limit } => {
                BatchResultRepr::TooLong { limit: *limit }
            }
            Self::Other(value) => return value.serialize(serializer),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BatchResult {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Use Value as intermediate to avoid lifetime issues with borrowed data
        let value = serde_json::Value::deserialize(deserializer)?;
        let type_str = value
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde::de::Error::missing_field("type"))?;

        match type_str {
            "succeeded" => {
                let message = value.get("message").ok_or_else(|| {
                    serde::de::Error::missing_field("message")
                })?;
                let msg: response::Message =
                    serde_json::from_value(message.clone())
                        .map_err(serde::de::Error::custom)?;
                Ok(BatchResult::Ok(msg))
            }
            "errored" => {
                let error = value
                    .get("error")
                    .ok_or_else(|| serde::de::Error::missing_field("error"))?;
                // The API wraps an errored item's error in an envelope
                // matching the top-level HTTP error shape:
                // `{"type":"error","error":{"type":"...","message":"..."}}`.
                // `client::AnthropicError`'s Deserialize expects the
                // inner object directly, so unwrap it when present;
                // otherwise fall back to `error` as-is (keeps
                // envelope-free/bare-shape fixtures working).
                let inner = match (
                    error.get("type").and_then(|v| v.as_str()),
                    error.get("error"),
                ) {
                    (Some("error"), Some(inner)) => inner,
                    _ => error,
                };
                let err: client::AnthropicError =
                    serde_json::from_value(inner.clone())
                        .map_err(serde::de::Error::custom)?;
                let request_id = error
                    .get("request_id")
                    .and_then(|id| id.as_str())
                    .map(|id| id.to_string().into());
                Ok(BatchResult::Error(err.or_request_id(request_id)))
            }
            "canceled" => Ok(BatchResult::Canceled),
            "expired" => Ok(BatchResult::Expired),
            // One of ours, saved. The API has no such type.
            "too_long" => {
                let limit = value
                    .get("limit")
                    .ok_or_else(|| serde::de::Error::missing_field("limit"))?;
                let limit = usize::deserialize(limit)
                    .map_err(serde::de::Error::custom)?;
                Ok(BatchResult::TooLong { limit })
            }
            _ => Ok(BatchResult::Other(value)),
        }
    }
}

/// All but [`Ok`](BatchResult::Ok) is an error. Where the API sent none, it is
/// an [`AnthropicError::Other`](client::AnthropicError::Other), with the code
/// 204 for [`Canceled`](BatchResult::Canceled), 408 (which is retryable) for
/// [`Expired`](BatchResult::Expired), and none for one that was
/// [`TooLong`](BatchResult::TooLong) or is unknown.
impl From<BatchResult> for Result<response::Message, client::AnthropicError> {
    fn from(result: BatchResult) -> Self {
        match result {
            BatchResult::Ok(msg) => Ok(msg),
            BatchResult::Error(e) => Err(e),
            BatchResult::Canceled => Err(client::AnthropicError::Other {
                code: Some(const { NonZeroU16::new(204).unwrap() }),
                message: "Batch result was cancelled.".into(),
                info: Default::default(),
            }),
            BatchResult::Expired => Err(client::AnthropicError::Other {
                code: Some(const { NonZeroU16::new(408).unwrap() }),
                message: "Batch result expired".into(),
                info: Default::default(),
            }),
            BatchResult::TooLong { limit } => {
                Err(client::AnthropicError::Other {
                    code: None,
                    message: format!(
                        "The batch result is longer than the limit of {limit} \
                         bytes, which `Client::buffer_limit` sets"
                    ),
                    info: Default::default(),
                })
            }
            BatchResult::Other(value) => Err(client::AnthropicError::Other {
                code: None,
                message: format!("Unknown batch result: {value}"),
                info: Default::default(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use crate::{Prompt, model, prompt::message::Content, response::Usage};

    use super::*;
    #[test]
    fn test_meta_serde() {
        const JSON: &str = r#"{
  "id": "msgbatch_013Zva2CMHLNnXjNJJKqJ2EF",
  "type": "message_batch",
  "processing_status": "in_progress",
  "request_counts": {
    "processing": 100,
    "succeeded": 50,
    "errored": 30,
    "canceled": 10,
    "expired": 10
  },
  "ended_at": "2024-08-20T18:37:24.100435Z",
  "created_at": "2024-08-20T18:37:24.100435Z",
  "expires_at": "2024-08-20T18:37:24.100435Z",
  "archived_at": "2024-08-20T18:37:24.100435Z",
  "cancel_initiated_at": "2024-08-20T18:37:24.100435Z",
  "results_url": "https://api.anthropic.com/v1/messages/batches/msgbatch_013Zva2CMHLNnXjNJJKqJ2EF/results"
}"#;

        let meta: Meta = serde_json::from_str(JSON).unwrap();
        let json = serde_json::to_string(&meta).unwrap();
        let meta2: Meta = serde_json::from_str(&json).unwrap();
        assert!(meta == meta2);
    }

    #[test]
    fn test_prompts_serialize() {
        let prompts: Prompts<Prompt> = Prompts {
            prompts: HashMap::new(),
        };
        let json = serde_json::to_string(&prompts).unwrap();
        assert_eq!(json, r#"{"requests":[]}"#);

        let id: Id = Uuid::nil().into();
        let prompts: Prompts<Prompt> = Prompts {
            prompts: [(id, Prompt::default())].into_iter().collect(),
        };

        let json = serde_json::to_string_pretty(&prompts).unwrap();
        assert_eq!(
            json,
            r#"{
  "requests": [
    {
      "custom_id": "00000000-0000-0000-0000-000000000000",
      "params": {
        "model": "claude-haiku-5-5",
        "messages": [],
        "max_tokens": 4096
      }
    }
  ]
}"#
        );
    }

    #[test]
    fn test_prompts_get_id() {
        let id: Id = Uuid::max().into();
        let prompts: Prompts<Prompt> = Prompts {
            prompts: [(id, Prompt::default())].into_iter().collect(),
        };

        assert_eq!(prompts.get_id(id), Some(&Prompt::default()));
    }

    #[test]
    fn test_prompts_try_get() {
        let id = Uuid::max();
        let prompts: Prompts<Prompt> = Prompts {
            prompts: [(id.into(), Prompt::default())].into_iter().collect(),
        };

        assert_eq!(
            prompts.try_get(id.to_string()),
            Ok(Some(&Prompt::default()))
        );
        assert_eq!(prompts.try_get("not_here"), Ok(None));
        assert!(prompts.try_get("not an id").is_err());
    }

    #[test]
    fn test_prompts_into_inner() {
        let id: Id = Uuid::max().into();
        let prompts: Prompts<Prompt> = Prompts {
            prompts: [(id, Prompt::default())].into_iter().collect(),
        };

        let inner = prompts.into_inner();
        assert_eq!(inner.len(), 1);
        assert_eq!(inner.get(&id), Some(&Prompt::default()));
    }

    #[test]
    fn test_prompt_from_iter() {
        let prompts: Prompts<Prompt> =
            [Prompt::default()].into_iter().collect();
        assert_eq!(prompts.len(), 1);
        let id = Id::default();
        let prompts: Prompts<Prompt> =
            [(id, Prompt::default())].into_iter().collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts.get_id(id), Some(&Prompt::default()));
    }

    #[test]
    fn test_prompt_into_iter() {
        // value
        let id = Id::default();
        let prompts: Prompts<Prompt> =
            [(id, Prompt::default())].into_iter().collect();
        let mut iter = prompts.into_iter();
        let (id2, prompt) = iter.next().unwrap();
        assert_eq!(id, id2);
        assert_eq!(prompt, Prompt::default());
        assert!(iter.next().is_none());

        // reference
        let id = Id::default();
        let prompts: Prompts<Prompt> =
            [(id, Prompt::default())].into_iter().collect();
        let mut iter = (&prompts).into_iter();
        let (id2, prompt) = iter.next().unwrap();
        assert_eq!(id, *id2);
        assert_eq!(prompt, &Prompt::default());
        assert!(iter.next().is_none());
    }

    #[test]
    fn test_prompts_format() {
        let id = Id::default();
        let prompts: Prompts<Prompt> = Prompts {
            prompts: [(id, Prompt::default())].into_iter().collect(),
        };

        assert_eq!(format!("{:?}", prompts), "Prompts { ... }");
    }

    #[test]
    fn test_id_deserialize() {
        let id: Id = Uuid::max().into();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, r#""ffffffff-ffff-ffff-ffff-ffffffffffff""#);

        let id2: Id = serde_json::from_str(&json).unwrap();
        assert_eq!(id, id2);
    }

    #[test]
    fn ids_are_what_the_api_takes() {
        // The bounds and the characters its pattern names, 2026-12-23.
        for id in ["a", "Order_4-2", &"x".repeat(64)] {
            let parsed: Id = id.parse().unwrap();
            assert_eq!(parsed.as_str(), id);
            assert_eq!(parsed.to_string(), id);
            assert_eq!(parsed.uuid(), None);
            assert_eq!(serde_json::to_value(parsed).unwrap(), id);
        }
        for id in ["", "has space", "dot.", "é", &"x".repeat(65)] {
            let error = id.parse::<Id>().unwrap_err();
            assert_eq!(error, IdError::Invalid { id: id.into() });
            let json = serde_json::to_string(id).unwrap();
            assert!(serde_json::from_str::<Id>(&json).is_err());
        }
        // Ordered as the strings are, one a prefix of another included.
        let mut ids = ["b", "a_", "a", "B"].map(|s| s.parse::<Id>().unwrap());
        ids.sort();
        assert_eq!(ids.map(|id| id.to_string()), ["B", "a", "a_", "b"]);
        // The generated ones are UUIDs, as before.
        let uuid = Uuid::from_u128(7);
        assert_eq!(Id::from(uuid).uuid(), Some(uuid));
        assert_eq!(uuid.to_string().parse(), Ok(Id::from(uuid)));
        assert!(Id::default().uuid().is_some());
    }

    /// Strings, not UUIDs: another spelling of one is another id.
    #[test]
    fn a_uuid_is_found_as_it_was_written() {
        let uuid = Uuid::from_u128(0xabc);
        let prompts = Prompts::tagged([(uuid, "one")]).unwrap();
        assert_eq!(prompts.try_get(uuid.to_string()), Ok(Some(&"one")));
        for other in
            [uuid.to_string().to_uppercase(), uuid.simple().to_string()]
        {
            assert_eq!(prompts.try_get(&other), Ok(None));
            let parsed: Uuid = other.parse().unwrap();
            assert_eq!(prompts.get_id(parsed), Some(&"one"));
        }
        // Owned names, borrowed for the ids.
        let names = ["a", "b"].map(String::from);
        let prompts = Prompts::tagged(names.iter().map(|n| (n, n))).unwrap();
        assert_eq!(prompts.len(), 2);
    }

    #[test]
    fn a_repeated_id_is_refused() {
        let twice = [("a", "one"), ("b", "two"), ("a", "three")];
        assert_eq!(
            Prompts::tagged(twice).unwrap_err(),
            IdError::Duplicate { id: "a".into() }
        );
        // An id that needs no check is taken too.
        let id = Id::default();
        assert_eq!(Prompts::tagged([(id, "one")]).unwrap()[&id], "one");
        let uuid = Uuid::new_v4();
        let prompts = Prompts::tagged([(uuid, "one")]).unwrap();
        assert_eq!(prompts.get_id(uuid), Some(&"one"));
    }

    /// A batch tagged with names rather than UUIDs, live (Haiku 4.5,
    /// 2026-12-23).
    #[test]
    fn captured_custom_ids() {
        let submitted: Meta = serde_json::from_str(include_str!(
            "../test/data/batches/create_custom_id.response.json"
        ))
        .unwrap();
        let results =
            include_str!("../test/data/batches/results_custom_id.jsonl")
                .lines()
                .map(|line| {
                    let line: serde_json::Value =
                        serde_json::from_str(line).unwrap();
                    let line: IdentifiedBatchResult =
                        serde_json::from_value(line).unwrap();
                    (line.id, line.result)
                });
        let prompts = Prompts::tagged([
            ("my-first-request", "Say one."),
            ("order_42", "Say two."),
        ])
        .unwrap();
        let ready = Ready::new(Pending::new(prompts, submitted), results);
        assert_eq!(ready.iter_missing().count(), 0);
        let said = |id: &str| {
            let result = ready.get_result(id.parse().unwrap()).unwrap();
            match result {
                BatchResult::Ok(message) => message.inner.content.to_string(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(said("my-first-request"), "One.");
        assert_eq!(said("order_42"), "Two.");
    }

    const PENDING_ID: &str = "msgbatch_013Zva2CMHLNnXjNJJKqJ2EF";
    const PENDING_RESULTS_URL: &str = "https://api.anthropic.com/v1/messages/batches/msgbatch_013Zva2CMHLNnXjNJJKqJ2EF/results";
    const PENDING_STATS: Stats = Stats {
        processing: 100,
        succeeded: 50,
        errored: 30,
        canceled: 10,
        expired: 10,
    };

    const fn const_id(id: &str) -> Id {
        let mut bytes = [0; Id::MAX_LEN];
        bytes
            .split_at_mut(id.len())
            .0
            .copy_from_slice(id.as_bytes());
        Id {
            bytes,
            len: id.len() as u8,
        }
    }

    const ERROR_ID: Id = const_id("00000000-0000-0000-0000-000000000000");
    const CANCELED_ID: Id = const_id("canceled");
    const EXPIRED_ID: Id = const_id("expired");

    // Generate a Pending instance and an Id guaranteed to be in it.
    fn gen_pending() -> (Id, Pending<Prompt>) {
        let id = Id::default();

        let prompts: Prompts<Prompt> = Prompts {
            prompts: [
                (id, Prompt::default()),
                (ERROR_ID, Prompt::default()),
                (CANCELED_ID, Prompt::default()),
                (EXPIRED_ID, Prompt::default()),
            ]
            .into_iter()
            .collect(),
        };

        let meta = Meta::new(PENDING_ID)
            .stats(PENDING_STATS)
            .ended_at(SystemTime::now())
            .cancel_initiated_at(SystemTime::now())
            .archived_at(SystemTime::now())
            .results_url(Url::parse(PENDING_RESULTS_URL).unwrap());

        (id, Pending::new(prompts, meta))
    }

    /// It serialized as its prompts alone, which can't be polled.
    #[test]
    fn a_saved_pending_batch_is_whole() {
        let (id, pending) = gen_pending();
        let json = serde_json::to_string(&pending).unwrap();
        let loaded: Pending<Prompt> = serde_json::from_str(&json).unwrap();
        assert!(loaded == pending);
        assert_eq!(loaded.meta().id.as_str(), PENDING_ID);
        assert!(loaded.prompts().get_id(id).is_some());

        let twice = r#"{"requests":[
            {"custom_id":"a","params":1},{"custom_id":"a","params":2}
        ]}"#;
        let error = serde_json::from_str::<Prompts<u8>>(twice).err().unwrap();
        assert!(error.to_string().contains("not unique"), "{error}");
    }

    /// A `P` that is deliberately not `Debug`, `Display` or `Clone`, to
    /// prove `batch::Error<P>` constrains none of them. A `#[derive(Debug)]`
    /// on `Error` would add a `P: Debug` bound and fail to compile here.
    struct NotDebug;

    #[test]
    fn batch_error_hands_the_pending_back() {
        use std::error::Error as _;

        let (_, pending) = gen_pending();
        let batch_id = pending.meta().id.clone();

        let error = Error {
            client_error: client::Error::NonJsonResponse {
                status: 503,
                body: "upstream connect error".to_string(),
                retry_after: None,
            },
            pending,
        };

        // The cause is reachable as a std error source, which is what lets
        // `anyhow`-based classifiers downcast to `client::Error` through it.
        assert!(error.source().is_some());
        // Debug does not require `P: Debug` and does not print prompt bodies.
        assert!(format!("{error:?}").contains("client_error"));

        // And the batch itself survives — that is the entire point.
        let (client_error, recovered) = error.decompose();
        assert!(matches!(
            client_error,
            client::Error::NonJsonResponse { status: 503, .. }
        ));
        assert_eq!(recovered.meta().id, batch_id);
        assert_eq!(recovered.prompts().len(), 4);
    }

    #[test]
    fn batch_error_is_debug_for_any_p() {
        let error: Error<NotDebug> = Error {
            client_error: client::Error::UnexpectedResponse { message: "nope" },
            pending: Pending {
                prompts: Prompts {
                    prompts: HashMap::new(),
                },
                meta: Meta::new(PENDING_ID).status(Status::Ended),
            },
        };

        let _ = format!("{error:?}");
        // `into_pending` / `From` give the batch back without the cause.
        let pending: Pending<NotDebug> = error.into();
        assert_eq!(pending.meta().id.as_str(), PENDING_ID);
    }

    /// Guards the rationale for `#[allow(clippy::result_large_err)]` on
    /// `Client::batch_poll`. The lint wants the `Err` variant boxed, but the
    /// `Ok` variant carries the same `Pending`, so boxing the error shrinks
    /// the `Result` by exactly nothing. If this ever stops holding — if
    /// `Batch` gets smaller than `Error` — the allow should be revisited.
    #[test]
    fn boxing_batch_error_would_not_shrink_the_result() {
        let ok = std::mem::size_of::<Batch<Prompt>>();
        let err = std::mem::size_of::<Error<Prompt>>();
        assert!(
            ok >= err,
            "Ok variant ({ok} bytes) is no longer at least as large as Err \
             ({err} bytes); boxing Error would now pay for itself"
        );
    }

    #[test]
    fn test_pending_meta() {
        let (_, pending) = gen_pending();
        let meta = pending.meta();
        assert_eq!(meta.id.as_str(), PENDING_ID);
    }

    #[test]
    fn test_pending_status() {
        let (_, pending) = gen_pending();
        assert!(pending.status() == Status::InProgress);
    }

    #[test]
    fn test_pending_is_done() {
        let (_, pending) = gen_pending();
        assert!(!pending.is_done());
    }

    #[test]
    fn test_pending_results_url() {
        let (_, pending) = gen_pending();
        assert_eq!(
            pending.results_url(),
            Some(&Url::parse(PENDING_RESULTS_URL).unwrap())
        );
    }

    #[test]
    fn test_pending_prompts() {
        let (id, pending) = gen_pending();
        let prompts = pending.prompts();
        assert_eq!(prompts.len(), 4);
        assert_eq!(prompts.get_id(id), Some(&Prompt::default()));
    }

    #[test]
    fn test_pending_decompose() {
        let (id, pending) = gen_pending();
        let (prompts, meta) = pending.decompose();
        assert_eq!(prompts.len(), 4);
        assert_eq!(prompts.get_id(id), Some(&Prompt::default()));
        assert_eq!(meta.id.as_str(), PENDING_ID);
    }

    fn gen_ready() -> (Id, Ready<Prompt>) {
        let (id, pending) = gen_pending();
        let mut results = HashMap::new();
        results.insert(
            id,
            BatchResult::Ok(response::Message {
                id: PENDING_ID.into(),
                kind: None,
                inner: Content::from("Hello roboto!").into(),
                model: model::Model::Anthropic(model::Id::Haiku45),
                stop_reason: None,
                stop_sequence: Some("potato".into()),
                stop_details: None,
                usage: Usage::default(),
                container: None,
                diagnostics: None,
                incomplete_content: None,
                context_management: None,
                input_transformations: None,
                meta: Default::default(),
                unknown_deltas: vec![],
            }),
        );
        results.insert(
            ERROR_ID,
            BatchResult::Error(client::AnthropicError::Billing {
                message: "you are too poor".into(),
                info: Default::default(),
            }),
        );
        results.insert(CANCELED_ID, BatchResult::Canceled);
        results.insert(EXPIRED_ID, BatchResult::Expired);

        let ready = Ready { pending, results };
        (id, ready)
    }

    #[test]
    fn test_ready_get_result() {
        let (id, ready) = gen_ready();
        assert!(ready.get_result(id).is_some());
        let result = ready.get_result(id).unwrap();
        if let BatchResult::Ok(msg) = result {
            assert_eq!(msg.id, PENDING_ID);
        } else {
            panic!("Expected Ok result");
        }
    }

    #[test]
    fn test_ready_decompose() {
        let (id, ready) = gen_ready();
        let (pending, results) = ready.decompose();
        assert!(results.contains_key(&id));
        assert_eq!(pending.meta.id.as_str(), PENDING_ID);
    }

    #[test]
    fn test_ready_iter_ok() {
        let (_, ready) = gen_ready();
        let mut iter = ready.iter_ok();
        let (prompt, msg) = iter.next().unwrap();
        assert_eq!(prompt, &Prompt::default());
        assert_eq!(msg.id, PENDING_ID);
        assert_eq!(msg.inner, Content::from("Hello roboto!").into());
        assert!(iter.next().is_none());
    }

    #[test]
    fn test_ready_into_iter_and_collect() {
        let (id, ready) = gen_ready();

        // By reference: borrows without consuming, and reports an exact size.
        assert_eq!(ready.iter().len(), 4);
        let ids: Vec<Id> = (&ready).into_iter().map(|(id, ..)| id).collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.contains(&id));

        // By value: consumes into owned triples.
        let owned: Vec<_> = ready.into_iter().collect();
        assert_eq!(owned.len(), 4);
        assert!(owned.iter().any(|(i, _p, _r)| *i == id));

        // Plays well with `FromIterator` — the point of the trait impl.
        let (id, ready) = gen_ready();
        let map: HashMap<Id, BatchResult> =
            ready.into_iter().map(|(id, _p, r)| (id, r)).collect();
        assert_eq!(map.len(), 4);
        assert!(map.contains_key(&id));
    }

    #[test]
    fn test_ready_remove_ok() {
        let (_, mut ready) = gen_ready();
        assert!(ready.results.len() == 4);
        let (prompt, msg) = ready.remove_ok().pop().unwrap();
        assert_eq!(prompt, Prompt::default());
        assert_eq!(msg.id, PENDING_ID);
        assert_eq!(msg.inner, Content::from("Hello roboto!").into());
        assert_eq!(ready.pending.meta.stats.succeeded, 49);
        assert_eq!(ready.results.len(), 3);
    }

    #[test]
    fn test_ready_iter_errors() {
        let (_, ready) = gen_ready();
        let mut iter = ready.iter_errors();
        let (prompt, err) = iter.next().unwrap();
        assert_eq!(prompt, &Prompt::default());
        assert_eq!(
            err,
            &client::AnthropicError::Billing {
                message: "you are too poor".into(),
                info: Default::default()
            }
        );
        assert!(iter.next().is_none());
    }

    #[test]
    fn test_ready_remove_errors() {
        let (_, mut ready) = gen_ready();
        assert!(ready.results.len() == 4);
        let (prompt, err) = ready.remove_errors().pop().unwrap();
        assert_eq!(prompt, Prompt::default());
        assert_eq!(
            err,
            client::AnthropicError::Billing {
                message: "you are too poor".into(),
                info: Default::default()
            }
        );
        assert_eq!(ready.pending.meta.stats.errored, 29);
        assert_eq!(ready.results.len(), 3);
    }

    #[test]
    fn test_ready_iter_canceled() {
        let (_, ready) = gen_ready();
        let mut iter = ready.iter_canceled();
        let prompt = iter.next().unwrap();
        assert_eq!(prompt, &Prompt::default());
        assert!(iter.next().is_none());
    }

    #[test]
    fn test_ready_remove_canceled() {
        let (_, mut ready) = gen_ready();
        assert!(ready.results.len() == 4);
        let prompt = ready.remove_canceled().pop().unwrap();
        assert_eq!(prompt, Prompt::default());
        assert_eq!(ready.pending.meta.stats.canceled, 9);
        assert_eq!(ready.results.len(), 3);
    }

    #[test]
    fn test_ready_iter_expired() {
        let (_, ready) = gen_ready();
        let mut iter = ready.iter_expired();
        let prompt = iter.next().unwrap();
        assert_eq!(prompt, &Prompt::default());
        assert!(iter.next().is_none());
    }

    #[test]
    fn test_ready_remove_expired() {
        let (_, mut ready) = gen_ready();
        assert!(ready.results.len() == 4);
        let prompt = ready.remove_expired().pop().unwrap();
        assert_eq!(prompt, Prompt::default());
        assert_eq!(ready.pending.meta.stats.expired, 9);
        assert_eq!(ready.results.len(), 3);
    }

    #[test]
    fn test_ready_iter() {
        let (id, ready) = gen_ready();
        let results: HashMap<Id, (&Prompt, &BatchResult)> = ready
            .iter()
            .map(|(id, prompt, result)| (id, (prompt, result)))
            .collect();
        assert_eq!(results.len(), 4);
        assert!(results.contains_key(&id));
        assert!(results.contains_key(&ERROR_ID));
        assert!(results.contains_key(&CANCELED_ID));
        assert!(results.contains_key(&EXPIRED_ID));
    }

    #[test]
    fn test_ready_into_iter() {
        let (id, ready) = gen_ready();
        let results: HashMap<Id, (Prompt, BatchResult)> = ready
            .into_iter()
            .map(|(id, prompt, result)| (id, (prompt, result)))
            .collect();
        assert_eq!(results.len(), 4);
        assert!(results.contains_key(&id));
        assert!(results.contains_key(&ERROR_ID));
        assert!(results.contains_key(&CANCELED_ID));
        assert!(results.contains_key(&EXPIRED_ID));
    }

    #[test]
    fn test_batch_result_into_result() {
        let ok = Result::from(BatchResult::Ok(response::Message {
            id: PENDING_ID.into(),
            kind: None,
            inner: Content::from("Hello roboto!").into(),
            model: model::Model::Anthropic(model::Id::Haiku45),
            stop_reason: None,
            stop_sequence: Some("potato".into()),
            stop_details: None,
            usage: Usage::default(),
            container: None,
            diagnostics: None,
            incomplete_content: None,
            context_management: None,
            input_transformations: None,
            meta: Default::default(),
            unknown_deltas: vec![],
        }));
        assert!(ok.is_ok());

        let err =
            Result::from(BatchResult::Error(client::AnthropicError::Billing {
                message: "you are too poor".into(),
                info: Default::default(),
            }));
        assert!(err.is_err());

        let canceled = Result::from(BatchResult::Canceled);
        assert!(canceled.is_err());

        let expired = Result::from(BatchResult::Expired);
        assert!(expired.is_err());
    }

    // Regression coverage for the 2026-08-29 incident: a batch item's real
    // error ("prompt is too long: 212096 tokens > 200000 maximum") was
    // logged only as "unknown error: error: " because the errored arm fed
    // the whole `{"type":"error","error":{...}}` envelope to
    // `client::AnthropicError`'s Deserialize, which expects the inner
    // object directly and so fell through to `Other` with an empty
    // message.

    #[test]
    fn test_batch_result_errored_nested_envelope() {
        // A realistic line from the batch results JSONL download: the
        // `error` field is the full HTTP-style envelope, not the bare
        // error object.
        const JSONL_LINE: &str = r#"{
  "custom_id": "00000000-0000-0000-0000-000000000000",
  "result": {
    "type": "errored",
    "error": {
      "type": "error",
      "error": {
        "type": "invalid_request_error",
        "message": "prompt is too long: 212096 tokens > 200000 maximum"
      }
    }
  }
}"#;

        let identified: IdentifiedBatchResult =
            serde_json::from_str(JSONL_LINE).unwrap();
        assert_eq!(identified.id, ERROR_ID);
        match identified.result {
            BatchResult::Error(client::AnthropicError::InvalidRequest {
                message,
                ..
            }) => {
                assert_eq!(
                    message,
                    "prompt is too long: 212096 tokens > 200000 maximum"
                );
            }
            other => panic!("expected InvalidRequest error, got {other:?}"),
        }
    }

    #[test]
    fn test_batch_result_errored_bare_shape_fallback() {
        // Without the envelope (older/synthetic fixtures), the errored arm
        // should still deserialize the error object directly.
        const JSON: &str = r#"{
  "type": "errored",
  "error": {
    "type": "invalid_request_error",
    "message": "x"
  }
}"#;

        let result: BatchResult = serde_json::from_str(JSON).unwrap();
        match result {
            BatchResult::Error(client::AnthropicError::InvalidRequest {
                message,
                ..
            }) => {
                assert_eq!(message, "x");
            }
            other => panic!("expected InvalidRequest error, got {other:?}"),
        }
    }

    #[test]
    fn test_batch_result_deserialize_succeeded() {
        const JSON: &str = r#"{
  "type": "succeeded",
  "message": {
    "content": [
      {
        "text": "Hi! My name is Claude.",
        "type": "text"
      }
    ],
    "id": "msg_013Zva2CMHLNnXjNJJKqJ2EF",
    "model": "claude-3-5-sonnet-20240620",
    "role": "assistant",
    "stop_reason": "end_turn",
    "stop_sequence": null,
    "type": "message",
    "usage": {
      "input_tokens": 2095,
      "output_tokens": 503
    }
  }
}"#;

        let result: BatchResult = serde_json::from_str(JSON).unwrap();
        match result {
            BatchResult::Ok(message) => {
                assert_eq!(message.id, "msg_013Zva2CMHLNnXjNJJKqJ2EF");
            }
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[test]
    fn test_batch_result_deserialize_canceled() {
        const JSON: &str = r#"{ "type": "canceled" }"#;
        let result: BatchResult = serde_json::from_str(JSON).unwrap();
        assert!(result.is_canceled());
    }

    #[test]
    fn test_batch_result_deserialize_expired() {
        const JSON: &str = r#"{ "type": "expired" }"#;
        let result: BatchResult = serde_json::from_str(JSON).unwrap();
        assert!(result.is_expired());
    }

    /// The captured batches write UTC as `+00:00`; we write `Z`, which the
    /// docs show and [`SystemTime`] cannot tell apart. Nothing else differs.
    fn roundtrip<T: Serialize + serde::de::DeserializeOwned>(raw: &str) -> T {
        crate::utils::roundtrip(&raw.replace("+00:00", "Z"))
    }

    /// Live (Haiku 4.5, 2026-12-23): one batch from submission to its end,
    /// and one that was canceled.
    #[test]
    fn captured_metadata_round_trips() {
        let created: Meta = roundtrip(include_str!(
            "../test/data/batches/create.response.json"
        ));
        assert_eq!(created.status, Status::InProgress);
        assert_eq!(created.stats, Stats::default().processing(2));
        assert_eq!(created.results_url, None);
        // Fidelity of `Meta::new`: a batch as it is when just submitted.
        let new = Meta::new(created.id.clone())
            .created_at(created.created_at)
            .expires_at(created.expires_at)
            .stats(created.stats);
        assert_eq!(new, created);
        assert_eq!(created.expires_at, created.created_at + Meta::LIFETIME);

        let ended: Meta = roundtrip(include_str!(
            "../test/data/batches/retrieve_ended.response.json"
        ));
        assert_eq!(ended.id, created.id);
        assert_eq!(ended.status, Status::Ended);
        assert_eq!(ended.stats, Stats::default().succeeded(1).errored(1));
        assert!(ended.ended_at.is_some() && ended.results_url.is_some());

        let canceling: Meta = roundtrip(include_str!(
            "../test/data/batches/cancel.response.json"
        ));
        assert_eq!(canceling.status, Status::Canceling);
        assert!(canceling.cancel_initiated_at.is_some());
        assert_eq!(canceling.stats, Stats::default().processing(2));

        let canceled: Meta = roundtrip(include_str!(
            "../test/data/batches/retrieve_canceled.response.json"
        ));
        assert_eq!(canceled.status, Status::Ended);
        assert_eq!(canceled.stats, Stats::default().canceled(2));
        assert!(canceled.results_url.is_some());
    }

    /// Live (2026-12-23): pages of one, asked for with `after_id` and
    /// `before_id`, and an empty one.
    #[test]
    fn captured_pages_round_trip() {
        use crate::page::Query;

        let older: Batches = roundtrip(include_str!(
            "../test/data/batches/list_after.response.json"
        ));
        assert_eq!(older.len(), 1);
        let id = older[0].id.clone();
        assert_eq!(older.next(), Some(Query::default().after(id)));

        let newer: Batches = roundtrip(include_str!(
            "../test/data/batches/list_before.response.json"
        ));
        assert_eq!(newer[0].status, Status::Canceling);
        assert_eq!(newer.previous(), None);

        let empty: Batches = roundtrip(include_str!(
            "../test/data/batches/list_empty.response.json"
        ));
        assert!(empty.is_empty() && empty.next().is_none());
    }

    /// Live (2026-12-23). The wire also repeats the id under a deprecated
    /// key, which is dropped on purpose.
    #[test]
    fn captured_deletion_parses() {
        let mut raw: serde_json::Value = serde_json::from_str(include_str!(
            "../test/data/batches/delete.response.json"
        ))
        .unwrap();
        let id = raw.as_object_mut().unwrap().remove("id").unwrap();
        assert_eq!(raw["message_batch_id"], id);
        let deleted: Deleted = roundtrip(&raw.to_string());
        assert_eq!(deleted, Deleted::new(id.as_str().unwrap().to_owned()));
    }

    /// Live (Haiku 4.5, 2026-12-23): a result of each kind but `expired`,
    /// which takes a day to capture. Each serializes as it came (it used to
    /// write two `type` keys).
    #[test]
    fn captured_results_round_trip() {
        let results: Vec<BatchResult> = [
            include_str!("../test/data/batches/results.jsonl"),
            include_str!("../test/data/batches/results_canceled.jsonl"),
        ]
        .into_iter()
        .flat_map(str::lines)
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            roundtrip(&line["result"].to_string())
        })
        .collect();

        let [ok, error, canceled, also_canceled] = &results[..] else {
            panic!("four results: {results:?}");
        };
        let BatchResult::Ok(message) = ok else {
            panic!("expected a message: {ok:?}");
        };
        assert_eq!(message.usage.service_tier.as_deref(), Some("batch"));
        assert_eq!(message.usage.speed, Some(crate::prompt::Speed::Standard));
        assert_eq!(
            *error,
            BatchResult::Error(client::AnthropicError::new(
                "invalid_request_error",
                "messages: at least one message is required"
            ))
        );
        assert!(canceled.is_canceled() && also_canceled.is_canceled());
    }

    /// A status or a kind of result added later is kept as it came, and
    /// neither ends a batch nor passes for a success.
    #[test]
    fn unknown_statuses_and_results_round_trip() {
        let status: Status = roundtrip(r#""paused""#);
        assert_eq!(status, Status::Other("paused".into()));
        let meta = Meta::new(PENDING_ID).status(status);
        let pending = Pending::new(Vec::<(Id, Prompt)>::new(), meta);
        assert!(!pending.is_done());

        let result: BatchResult =
            roundtrip(r#"{ "type": "skipped", "reason": "x" }"#);
        assert!(result.is_other());
        let error = Result::from(result).unwrap_err().to_string();
        assert!(error.contains("skipped"), "{error}");
    }

    #[test]
    fn ready_drops_a_result_with_no_prompt() {
        let (id, pending) = gen_pending();
        let ready = Ready::new(
            pending,
            [
                (id, BatchResult::Expired),
                (Id::default(), BatchResult::Expired),
            ],
        );
        assert_eq!(ready.iter().count(), 1);
        // And the three prompts with no result are not lost either.
        assert_eq!(ready.iter_missing().count(), 3);
        assert!(ready.iter_missing().all(|(missing, _)| missing != id));
        assert_eq!(ready.meta().id.as_str(), PENDING_ID);
        assert_eq!(BatchId::from(&ready).as_str(), PENDING_ID);
    }

    /// The request id is the envelope's, on the way out too.
    #[test]
    fn an_errored_result_keeps_its_request_id_on_the_envelope() {
        let result: BatchResult = crate::utils::roundtrip(
            r#"{"type":"errored","error":{"type":"error",
                "error":{"type":"overloaded_error","message":"m"},
                "request_id":"req_1"}}"#,
        );
        let BatchResult::Error(error) = result else {
            panic!("expected an error, got {result:?}");
        };
        assert_eq!(error.request_id(), Some("req_1"));
    }

    /// How long to wait is kept for an error of any kind, as it is outside of
    /// a batch.
    #[test]
    fn an_errored_result_keeps_its_retry_after() {
        for kind in ["api_error", "overloaded_error", "teapot_error"] {
            let result: BatchResult = crate::utils::roundtrip(&format!(
                r#"{{"type":"errored","error":{{"type":"error",
                    "error":{{"type":"{kind}","message":"m",
                              "retry_after":30}}}}}}"#,
            ));
            let BatchResult::Error(error) = result else {
                panic!("expected an error, got {result:?}");
            };
            let wait = std::time::Duration::from_secs(30);
            assert_eq!(error.retry_after(), Some(wait), "{kind}");
        }
    }

    /// However the network cuts them, and with a limit that one just meets.
    #[cfg(feature = "client")]
    #[test]
    fn results_are_cut_into_lines() {
        const WIRE: &str = "{\"custom_id\":\"é1\"}\r\n\n\
            {\"custom_id\":\"b\",\"x\":12345678}\n{\"custom_id\":\"c\"}\n\
            {\"x\":\"01234567890123456789\"}\n{\"custom_id\":\"d\"}";
        let shown = |line| match line {
            Line::Whole(line) => line,
            Line::TooLong(id) => format!("{:?}", id.map(|id| id.to_string())),
        };
        let wire = WIRE.as_bytes();
        for at in 0..=wire.len() {
            let (a, b) = wire.split_at(at);
            let mut lines = Lines::with_limit("{\"custom_id\":\"é1\"}\r".len());
            let mut all = lines.push(a);
            all.extend(lines.push(b));
            all.extend(lines.end());
            let all: Vec<_> = all.into_iter().map(shown).collect();
            assert_eq!(
                all,
                [
                    "{\"custom_id\":\"é1\"}\r",
                    "Some(\"b\")",
                    "{\"custom_id\":\"c\"}",
                    "None",
                    "{\"custom_id\":\"d\"}",
                ],
                "cut at {at}"
            );
        }
    }

    /// Ours, not the API's: it lasts through a save, and is no reply.
    #[test]
    fn a_result_too_long_to_keep_is_saved_as_such() {
        let result = BatchResult::too_long(5);
        let json = serde_json::to_string(&result).unwrap();
        assert_eq!(json, r#"{"type":"too_long","limit":5}"#);
        assert_eq!(serde_json::from_str::<BatchResult>(&json).unwrap(), result);
        let error = Result::from(result).unwrap_err().to_string();
        assert!(error.contains("limit of 5 bytes"), "{error}");
    }
}
