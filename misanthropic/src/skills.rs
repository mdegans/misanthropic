//! The [Skills API]: upload an [Agent Skill] once with
//! [`Client::create_skill`], then load it into the [code execution] container
//! of any number of requests.
//!
//! ```rust,no_run
//! # #[cfg(feature = "client")]
//! # async fn example(
//! #     client: misanthropic::Client,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! use misanthropic::{Prompt, skills::Files, tool::ServerMethodDef};
//!
//! let skill = client.create_skill(Files::from_dir("brand-voice")?).await?;
//!
//! let prompt = Prompt::user("Write our launch announcement.")
//!     .add_tool(ServerMethodDef::code_execution())
//!     .container(&skill);
//! println!("{}", client.message(&prompt).await?);
//! # Ok(())
//! # }
//! ```
//!
//! A skill is a directory with a `SKILL.md`, whose YAML frontmatter gives its
//! `name` and `description`. The model sees those two, and reads the rest when
//! they fit the task. Every upload after the first is a new
//! [version](Client::create_skill_version) of the whole directory; a request
//! loads the most recent one unless [`prompt::Skill::version`] pins another.
//!
//! Every API key of a workspace can read, change and delete every skill in
//! it, so keep the skills of different tenants in different workspaces. For
//! the same reason [`Files::from_dir`] refuses a directory
//! with a hidden file in it, like `.env` or `.git`; add one that belongs in
//! the skill with [`Files::file`].
//!
//! [Skills API]: <https://platform.claude.com/docs/en/build-with-claude/skills-guide>
//! [Agent Skill]: <https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
//! [`Client::create_skill`]: crate::Client
//! [code execution]: crate::tool::ServerMethodDef::code_execution
//! [`prompt::Skill::version`]: crate::prompt::Skill::version

use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(feature = "client")]
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

#[cfg(feature = "client")]
use crate::{
    Client,
    client::{Body, Repeat, Result, accepted, file_name, parse_json, under},
    page,
};
use crate::{
    page::{TokenPage, TokenQuery},
    prompt::SkillSource,
};

/// An id newtype that converts from a string or from what `$has` it.
macro_rules! id {
    ($(#[$meta:meta])* $id:ident, $has:ident) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            Serialize,
            Deserialize,
            Hash,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            derive_more::Display,
        )]
        #[serde(transparent)]
        #[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
        pub struct $id(Cow<'static, str>);

        impl $id {
            /// The id as it is on the wire.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $id {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl<T> From<T> for $id
        where
            T: Into<Cow<'static, str>>,
        {
            fn from(id: T) -> Self {
                Self(id.into())
            }
        }

        impl From<&$id> for $id {
            fn from(id: &$id) -> Self {
                id.clone()
            }
        }

        impl From<$has> for $id {
            fn from(has: $has) -> Self {
                has.id
            }
        }

        impl From<&$has> for $id {
            fn from(has: &$has) -> Self {
                has.id.clone()
            }
        }
    };
}

id!(
    /// The id of a skill: `skill_…` for one you uploaded, a short name like
    /// `xlsx` for one of Anthropic's. Converts from a string or a
    /// [`SkillInfo`].
    SkillId,
    SkillInfo
);
id!(
    /// The id (`skver_…`) of one version of a skill. Converts from a string or
    /// a [`SkillVersion`].
    ///
    /// Where a version is loaded or looked up, it may also be `latest` or, for
    /// one of Anthropic's skills, a date like `20251013`.
    SkillVersionId,
    SkillVersion
);

/// A skill in the workspace, as the [Skills API](self) describes it. Load it
/// with [`Prompt::container`], or as a [`prompt::Skill`].
///
/// [`Prompt::container`]: crate::Prompt::container
/// [`prompt::Skill`]: crate::prompt::Skill
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "skill")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "SkillInfo",
        transform = crate::json_schema::Tag("skill")
    )
)]
#[non_exhaustive]
pub struct SkillInfo {
    /// What requests and the other endpoints refer to the skill by.
    pub id: SkillId,
    /// A label for people: the one it was created with, or the `name` in its
    /// `SKILL.md`. Not unique.
    pub display_name: Cow<'static, str>,
    /// Who provides the skill.
    #[serde(with = "source")]
    #[cfg_attr(feature = "json-schema", schemars(with = "source::Source"))]
    pub source: SkillSource,
    /// The most recent version, which a request loads by default. Pin it with
    /// [`prompt::Skill::version`](crate::prompt::Skill::version), but not for
    /// one of Anthropic's: those are pinned by date.
    pub latest_version_id: SkillVersionId,
    /// When the skill was created.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub created_at: SystemTime,
    /// When the skill last changed, a new version included.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub updated_at: SystemTime,
}

impl SkillInfo {
    /// A [`Custom`](SkillSource::Custom) skill, for tests: the
    /// [`Client`](crate::Client) returns real ones. The other fields are
    /// public.
    pub fn new<I, N, V>(id: I, display_name: N, latest_version: V) -> Self
    where
        I: Into<SkillId>,
        N: Into<Cow<'static, str>>,
        V: Into<SkillVersionId>,
    {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            source: SkillSource::Custom,
            latest_version_id: latest_version.into(),
            created_at: SystemTime::UNIX_EPOCH,
            updated_at: SystemTime::UNIX_EPOCH,
        }
    }
}

/// [`SkillSource`] as this endpoint sends it: an object, `{"type": "custom"}`,
/// where a [`prompt::Skill`](crate::prompt::Skill) has the bare string.
mod source {
    use super::*;
    use serde::{Deserializer, Serializer};

    #[derive(Serialize, Deserialize)]
    #[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
    #[cfg_attr(feature = "json-schema", schemars(inline))]
    pub(super) struct Source<S = SkillSource> {
        #[serde(rename = "type")]
        source: S,
    }

    pub(super) fn serialize<S: Serializer>(
        source: &SkillSource,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        Source { source }.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<SkillSource, D::Error> {
        Source::deserialize(deserializer).map(|Source { source }| source)
    }
}

/// One version of a skill: its metadata, not its files (see
/// [`Client::download_skill_version`](crate::Client)).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "skill_version")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "SkillVersion",
        transform = crate::json_schema::Tag("skill_version")
    )
)]
#[non_exhaustive]
pub struct SkillVersion {
    /// What pins this version, with
    /// [`prompt::Skill::version`](crate::prompt::Skill::version).
    pub id: SkillVersionId,
    /// The skill this is a version of.
    pub skill_id: SkillId,
    /// The `name` in its `SKILL.md`, the same for every version of a skill,
    /// and the directory its files are in: `/skills/{name}`.
    pub name: Cow<'static, str>,
    /// The `description` in its `SKILL.md`, by which the model decides when to
    /// use the skill.
    pub description: Cow<'static, str>,
    /// When the version was created.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub created_at: SystemTime,
}

impl SkillVersion {
    /// A version of a skill, for tests: the [`Client`](crate::Client) returns
    /// real ones. The other fields are public.
    pub fn new<I, S, N>(id: I, skill_id: S, name: N) -> Self
    where
        I: Into<SkillVersionId>,
        S: Into<SkillId>,
        N: Into<Cow<'static, str>>,
    {
        Self {
            id: id.into(),
            skill_id: skill_id.into(),
            name: name.into(),
            description: Cow::Borrowed(""),
            created_at: SystemTime::UNIX_EPOCH,
        }
    }
}

/// What [`Client::delete_skill`](crate::Client) deleted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "skill_deleted")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "SkillDeleted",
        transform = crate::json_schema::Tag("skill_deleted")
    )
)]
#[non_exhaustive]
pub struct Deleted {
    /// The [`SkillInfo::id`] of the skill that is gone, with every version of
    /// it. The wire repeats it under the deprecated key `id`, which is
    /// ignored.
    #[serde(rename = "skill_id")]
    pub id: SkillId,
}

impl Deleted {
    /// The deletion of the skill with this id, for tests.
    pub fn new(id: impl Into<SkillId>) -> Self {
        Self { id: id.into() }
    }
}

/// What [`Client::delete_skill_version`](crate::Client) deleted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "skill_version_deleted")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "SkillVersionDeleted",
        transform = crate::json_schema::Tag("skill_version_deleted")
    )
)]
#[non_exhaustive]
pub struct VersionDeleted {
    /// The [`SkillVersion::id`] of the version that is gone. The wire repeats
    /// it under the deprecated key `id`, which is ignored.
    #[serde(rename = "skill_version_id")]
    pub id: SkillVersionId,
}

impl VersionDeleted {
    /// The deletion of the version with this id, for tests.
    pub fn new(id: impl Into<SkillVersionId>) -> Self {
        Self { id: id.into() }
    }
}

/// The files of a skill, each a path and its content: what a
/// [version](Client::create_skill_version) is made of. With a
/// [`display_name`](Self::display_name) it is an [`Upload`].
///
/// ```rust
/// use misanthropic::skills::Files;
///
/// let files = Files::default()
///     .file(
///         "SKILL.md",
///         "---\n\
///          name: roll-dice\n\
///          description: Rolls dice. Use for any dice notation, like 2d6.\n\
///          ---\n\
///          Run `python scripts/roll.py 2d6`.",
///     )
///     .file("scripts/roll.py", "…");
/// ```
///
/// One of them must be a `SKILL.md`, at the top or in the one directory that
/// holds everything. A zip archive of the skill, as the only file, is unpacked.
/// All of them together may take 30 MB ([`Self::MAX_BYTES`]).
///
/// [`Self::from_dir`] reads them from disk, and refuses a hidden file rather
/// than upload it or leave it out; [`Self::file`] adds any file.
#[derive(Clone, Default)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Files {
    /// See [`Self::directory`](fn@Self::directory).
    pub directory: Option<Cow<'static, str>>,
    /// Each file's path in the skill, separated by `/`, and its content.
    pub files: Vec<(Cow<'static, str>, Vec<u8>)>,
}

impl Files {
    /// Add a file.
    pub fn file<P, D>(mut self, path: P, data: D) -> Self
    where
        P: Into<Cow<'static, str>>,
        D: Into<Vec<u8>>,
    {
        self.files.push((path.into(), data.into()));
        self
    }

    /// Set the name of the skill's directory, which goes before every path on
    /// upload, whenever the file was added. [`Self::from_dir`] sets it to the
    /// name on disk.
    ///
    /// The API calls the skill after it if the `SKILL.md` has no `name`, and
    /// needs one or the other. If both are there, the `name` wins.
    pub fn directory<N>(mut self, name: N) -> Self
    where
        N: Into<Cow<'static, str>>,
    {
        self.directory = Some(name.into());
        self
    }

    /// The most the files of a skill may take together, uncompressed: the
    /// [documented] 30 MB, which the API counts as 30 × 1024 × 1024 bytes.
    ///
    /// [documented]: <https://platform.claude.com/docs/en/build-with-claude/skills-guide#request-limits>
    pub const MAX_BYTES: u64 = 30 * 1024 * 1024;

    /// Read a skill's directory from disk: every file in it, at any depth, in
    /// order of path.
    ///
    /// Everyone with a key to the workspace can read what is uploaded, so
    /// nothing goes up by accident, and nothing is left out in silence. Each
    /// of these is an error that names the path:
    ///
    /// - a hidden file or directory (`.env`, `.git`): remove it, or build the
    ///   rest and add it with [`Self::file`] if the skill needs it;
    /// - a symbolic link, `dir` itself included, or anything else that is not
    ///   a regular file or a directory;
    /// - a name that is not UTF-8, or has a control character (a line break,
    ///   say) in it;
    /// - more than [`Self::MAX_BYTES`] in all, before the file that would pass
    ///   it is read.
    ///
    /// An empty directory is no error, but an upload holds only files, so the
    /// skill won't have it: a script that writes to one should make it.
    pub fn from_dir(dir: impl AsRef<Path>) -> io::Result<Self> {
        fn refuse(path: &Path, why: &str) -> io::Error {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{path:?} {why}"),
            )
        }

        fn read(
            dir: &Path,
            prefix: &str,
            files: &mut Files,
            left: &mut u64,
        ) -> io::Result<()> {
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                let refuse = |why| refuse(&path, why);
                let name = entry.file_name();
                let name =
                    name.to_str().ok_or_else(|| refuse("is not UTF-8"))?;
                if name.starts_with('.') {
                    return Err(refuse(
                        "is hidden: remove it, or add it with `Files::file`",
                    ));
                }
                if name.contains(char::is_control) {
                    return Err(refuse("has a control character in its name"));
                }
                let name = format!("{prefix}{name}");
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    read(&path, &format!("{name}/"), files, left)?;
                } else if kind.is_file() {
                    *left = left
                        .checked_sub(entry.metadata()?.len())
                        .ok_or_else(|| {
                            refuse("takes the skill over the limit of 30 MB")
                        })?;
                    files.files.push((name.into(), std::fs::read(&path)?));
                } else {
                    return Err(refuse("is not a regular file"));
                }
            }
            Ok(())
        }

        // Without a trailing slash, by which a link would be followed.
        let dir: PathBuf = dir.as_ref().components().collect();
        if std::fs::symlink_metadata(&dir)?.is_symlink() {
            return Err(refuse(&dir, "is a symbolic link"));
        }
        // The full path, since `.` has no name of its own.
        let path = std::fs::canonicalize(&dir)?;
        let name = path
            .file_name()
            .ok_or_else(|| refuse(&path, "has no name"))?
            .to_str()
            .ok_or_else(|| refuse(&path, "is not UTF-8"))?;
        if name.contains(char::is_control) {
            return Err(refuse(&path, "has a control character in its name"));
        }
        let mut files = Self::default().directory(name.to_owned());
        let mut left = Self::MAX_BYTES;
        read(&dir, "", &mut files, &mut left)?;
        files.files.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(files)
    }

    /// Give a new skill a label for people, of up to 255 characters, in place
    /// of the `name` in its `SKILL.md`. It is set once, so a new version takes
    /// [`Files`] and not an [`Upload`].
    pub fn display_name<N>(self, display_name: N) -> Upload
    where
        N: Into<Cow<'static, str>>,
    {
        Upload {
            files: self,
            display_name: Some(display_name.into()),
        }
    }

    /// The multipart form both uploads send.
    #[cfg(feature = "client")]
    fn into_form(self) -> Result<reqwest::multipart::Form> {
        use reqwest::multipart::{Form, Part};

        let directory = self.directory;
        self.files
            .into_iter()
            .try_fold(Form::new(), |form, (path, data)| {
                let path = match &directory {
                    Some(directory) => format!("{directory}/{path}").into(),
                    None => path,
                };
                let part = Part::bytes(data).file_name(file_name(path)?);
                Ok(form.part("files[]", part))
            })
    }
}

/// One file, `(path, data)`: a `SKILL.md`, or a zip archive of the skill.
impl<P, D> From<(P, D)> for Files
where
    P: Into<Cow<'static, str>>,
    D: Into<Vec<u8>>,
{
    fn from((path, data): (P, D)) -> Self {
        Self::default().file(path, data)
    }
}

impl<P, D, const N: usize> From<[(P, D); N]> for Files
where
    P: Into<Cow<'static, str>>,
    D: Into<Vec<u8>>,
{
    fn from(files: [(P, D); N]) -> Self {
        files.into_iter().collect()
    }
}

impl<P, D> FromIterator<(P, D)> for Files
where
    P: Into<Cow<'static, str>>,
    D: Into<Vec<u8>>,
{
    fn from_iter<I: IntoIterator<Item = (P, D)>>(files: I) -> Self {
        files
            .into_iter()
            .fold(Self::default(), |all, (path, data)| all.file(path, data))
    }
}

/// Shows the size of each file, not its content.
impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let sizes: Vec<_> = self
            .files
            .iter()
            .map(|(path, data)| (path, format!("[{} bytes]", data.len())))
            .collect();
        f.debug_struct("Files")
            .field("directory", &self.directory)
            .field("files", &sizes)
            .finish()
    }
}

/// A new skill to [create](self): its [`Files`], and a label if the `name` in
/// its `SKILL.md` won't do. Converts from anything [`Files`] does.
#[derive(Clone, Debug, Default)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Upload {
    /// The files of its first version.
    pub files: Files,
    /// See [`Files::display_name`].
    pub display_name: Option<Cow<'static, str>>,
}

impl<T> From<T> for Upload
where
    T: Into<Files>,
{
    fn from(files: T) -> Self {
        Self {
            files: files.into(),
            display_name: None,
        }
    }
}

/// Which [`Page`] of the [skill list] to fetch: a [`TokenQuery`] with a
/// [`source`](Self::source) to filter by.
///
/// [skill list]: <https://platform.claude.com/docs/en/api/skills/list>
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Query {
    /// The page, and how many skills are on it.
    pub page: TokenQuery,
    /// See [`Self::source`](fn@Self::source).
    pub source: Option<SkillSource>,
}

impl Query {
    /// Continue from a [`Page::next_page`](TokenPage::next_page).
    pub fn page<T>(mut self, page: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.page = self.page.page(page);
        self
    }

    /// Set the number of skills per page, see [`TokenQuery::limit`].
    pub fn limit(mut self, limit: impl Into<Option<u16>>) -> Self {
        self.page = self.page.limit(limit);
        self
    }

    /// Only list skills from this source. The API filters by
    /// [`Custom`](SkillSource::Custom) and
    /// [`Anthropic`](SkillSource::Anthropic), and refuses the others.
    pub fn source(mut self, source: impl Into<Option<SkillSource>>) -> Self {
        self.source = source.into();
        self
    }

    /// The query for the page after `page`, which this one fetched, or `None`
    /// if it was the last. It keeps the [`limit`](Self::limit) and the
    /// [`source`](Self::source): the API refuses the token of a filtered page
    /// without its filter.
    ///
    /// ```rust,no_run
    /// # #[cfg(feature = "client")]
    /// # async fn example(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use misanthropic::{prompt::SkillSource, skills::Query};
    ///
    /// let query = Query::default().source(SkillSource::Custom).limit(5);
    /// let first = client.skills_page(query.clone()).await?;
    /// if let Some(query) = query.next(&first) {
    ///     let second = client.skills_page(query).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn next(&self, page: &Page) -> Option<Self> {
        Some(self.clone().page(page.next_page.clone()?))
    }

    /// Add this to `url`'s query string.
    #[cfg(feature = "client")]
    fn append_to(self, url: &mut reqwest::Url) {
        self.page.append_to(url);
        if let Some(source) = self.source {
            let source = ("source", source.name().into());
            page::set_query(url, &["source"], [source]);
        }
    }
}

/// One page of the skill list, newest first, from
/// [`Client::skills_page`](crate::Client).
pub type Page = TokenPage<SkillInfo>;

/// One page of a skill's versions, newest first, from
/// [`Client::skill_versions_page`](crate::Client).
pub type VersionPage = TokenPage<SkillVersion>;

/// Items per page of the streams: a few dozen kilobytes.
#[cfg(feature = "client")]
const LIMIT: u16 = 100;

/// The [Skills API](crate::skills). The methods take a skill by its
/// [`SkillId`] and a version by its [`SkillVersionId`], which convert from a
/// `&SkillInfo`, a `&SkillVersion` or a string.
#[cfg(feature = "client")]
impl Client {
    /// Upload a new skill, to load into a request's container (see
    /// [`crate::skills`]). Takes the skill's [`Files`], with a
    /// [`display_name`](Files::display_name) if you like.
    ///
    /// Each call makes a new skill, even from the same files; to update one,
    /// see [`Self::create_skill_version`].
    pub async fn create_skill<U>(&self, upload: U) -> Result<SkillInfo>
    where
        U: Into<Upload>,
    {
        let upload = upload.into();

        #[cfg(feature = "log")]
        log::debug!(
            "POST({}):{:?}",
            crate::client::without_login(&self.skills_url),
            upload
        );

        let form = upload.files.into_form()?;
        let form = match upload.display_name {
            Some(name) => form.text("display_name", name),
            None => form,
        };
        let url = (*self.skills_url).clone();
        parse_json(&self.post_form(url, form).await?, "skills::SkillInfo")
    }

    /// [Every skill] the workspace can load, Anthropic's included, newest
    /// first, as a stream that fetches pages as it is read. See
    /// [`Self::skills_from`] for only yours, and [`Self::skills_page`] for one
    /// page at a time.
    ///
    /// [Every skill]: <https://platform.claude.com/docs/en/api/skills/list>
    pub fn skills(&self) -> BoxStream<'_, Result<SkillInfo>> {
        self.stream_skills(None)
    }

    /// [`Self::skills`] from one source.
    ///
    /// ```rust,no_run
    /// # async fn example(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use futures::TryStreamExt;
    /// use misanthropic::prompt::SkillSource;
    ///
    /// let mut skills = client.skills_from(SkillSource::Custom);
    /// while let Some(skill) = skills.try_next().await? {
    ///     println!("{} {}", skill.id, skill.display_name);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn skills_from(
        &self,
        source: SkillSource,
    ) -> BoxStream<'_, Result<SkillInfo>> {
        self.stream_skills(Some(source))
    }

    fn stream_skills(
        &self,
        source: Option<SkillSource>,
    ) -> BoxStream<'_, Result<SkillInfo>> {
        futures::StreamExt::boxed(async_stream::try_stream! {
            let first = Query::default().limit(LIMIT).source(source);
            let mut query = Some(first);
            let mut walk = page::Walk::default();
            while let Some(asked) = query {
                let page = self.skills_page(asked.clone()).await?;
                let ids = page.iter().map(|skill| skill.id.as_str());
                let step = walk.step(ids, page.next_page.as_deref());
                query = asked.next(&page);
                for skill in page {
                    yield skill;
                }
                step?;
            }
        })
    }

    /// One [`Page`] of the skills, newest first. [`Query::next`] is the query
    /// for the one after it; [`Self::skills`] walks them all.
    pub async fn skills_page(&self, query: Query) -> Result<Page> {
        let mut url = (*self.skills_url).clone();
        query.append_to(&mut url);
        parse_json(&self.get(url).await?, "skills::Page")
    }

    /// One skill's description.
    pub async fn skill<S>(&self, skill: S) -> Result<SkillInfo>
    where
        S: Into<SkillId>,
    {
        let url = under(&self.skills_url, [skill.into().as_str()])?;
        parse_json(&self.get(url).await?, "skills::SkillInfo")
    }

    /// [Delete] a skill and **every version of it**, for good.
    ///
    /// [Delete]: <https://platform.claude.com/docs/en/api/skills/delete>
    pub async fn delete_skill<S>(&self, skill: S) -> Result<Deleted>
    where
        S: Into<SkillId>,
    {
        let url = under(&self.skills_url, [skill.into().as_str()])?;
        parse_json(&self.delete(url).await?, "skills::Deleted")
    }

    /// Upload a [new version] of a skill, which requests that don't pin one
    /// load from then on. It replaces the files as a whole: send those that
    /// didn't change too, and keep the `name` in its `SKILL.md`.
    ///
    /// ```rust,no_run
    /// # async fn example(
    /// #     client: misanthropic::Client,
    /// #     skill: misanthropic::skills::SkillInfo,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// use misanthropic::{prompt::Skill, skills::Files};
    ///
    /// let files = Files::from_dir("brand-voice")?;
    /// let version = client.create_skill_version(&skill, files).await?;
    ///
    /// // Load this version, whatever is uploaded later.
    /// let pinned = Skill::custom(&skill).version(&version);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [new version]: <https://platform.claude.com/docs/en/build-with-claude/skills-guide#versioning>
    pub async fn create_skill_version<S, F>(
        &self,
        skill: S,
        files: F,
    ) -> Result<SkillVersion>
    where
        S: Into<SkillId>,
        F: Into<Files>,
    {
        let files = files.into();
        let url = under(&self.skills_url, [skill.into().as_str(), "versions"])?;

        #[cfg(feature = "log")]
        log::debug!("POST({}):{files:?}", crate::client::without_login(&url));

        let form = files.into_form()?;
        parse_json(&self.post_form(url, form).await?, "skills::SkillVersion")
    }

    /// [Every version] of a skill, newest first, as a stream that fetches
    /// pages as it is read. For one page at a time, see
    /// [`Self::skill_versions_page`].
    ///
    /// [Every version]: <https://platform.claude.com/docs/en/api/skills/versions/list>
    pub fn skill_versions<S>(
        &self,
        skill: S,
    ) -> BoxStream<'_, Result<SkillVersion>>
    where
        S: Into<SkillId>,
    {
        let skill = skill.into();
        futures::StreamExt::boxed(async_stream::try_stream! {
            let mut query = Some(TokenQuery::default());
            let mut walk = page::Walk::default();
            while let Some(asked) = query {
                let limited = asked.limit(LIMIT);
                let page = self.skill_versions_page(&skill, limited).await?;
                let ids = page.iter().map(|version| version.id.as_str());
                let step = walk.step(ids, page.next_page.as_deref());
                query = page.next();
                for version in page {
                    yield version;
                }
                step?;
            }
        })
    }

    /// One [`VersionPage`] of a skill's versions, newest first.
    /// [`TokenPage::next`] is the query for the one after it;
    /// [`Self::skill_versions`] walks them all.
    pub async fn skill_versions_page<S>(
        &self,
        skill: S,
        query: TokenQuery,
    ) -> Result<VersionPage>
    where
        S: Into<SkillId>,
    {
        let mut url =
            under(&self.skills_url, [skill.into().as_str(), "versions"])?;
        query.append_to(&mut url);
        parse_json(&self.get(url).await?, "skills::VersionPage")
    }

    /// One version of a skill, by its [`SkillVersionId`] or as `"latest"`.
    pub async fn skill_version<S, V>(
        &self,
        skill: S,
        version: V,
    ) -> Result<SkillVersion>
    where
        S: Into<SkillId>,
        V: Into<SkillVersionId>,
    {
        let (skill, version) = (skill.into(), version.into());
        let url = under(
            &self.skills_url,
            [skill.as_str(), "versions", version.as_str()],
        )?;
        parse_json(&self.get(url).await?, "skills::SkillVersion")
    }

    /// The files of one version of a skill you uploaded, as a zip archive.
    /// The API answers a `403` for one of Anthropic's. One larger than the
    /// [`buffer_limit`](Self::buffer_limit) is an
    /// [`Error::TooLong`](crate::client::Error::TooLong).
    pub async fn download_skill_version<S, V>(
        &self,
        skill: S,
        version: V,
    ) -> Result<Vec<u8>>
    where
        S: Into<SkillId>,
        V: Into<SkillVersionId>,
    {
        let (skill, version) = (skill.into(), version.into());
        let url = under(
            &self.skills_url,
            [skill.as_str(), "versions", version.as_str(), "content"],
        )?;
        let response = accepted(self.get_raw(url).await?).await?;
        self.whole(response).await
    }

    /// [Delete] one version of a skill, for good, by its [`SkillVersionId`]:
    /// the API refuses `latest` here, and a skill's only version (see
    /// [`Self::delete_skill`]).
    ///
    /// [Delete]: <https://platform.claude.com/docs/en/api/skills/versions/delete>
    pub async fn delete_skill_version<S, V>(
        &self,
        skill: S,
        version: V,
    ) -> Result<VersionDeleted>
    where
        S: Into<SkillId>,
        V: Into<SkillVersionId>,
    {
        let (skill, version) = (skill.into(), version.into());
        let url = under(
            &self.skills_url,
            [skill.as_str(), "versions", version.as_str()],
        )?;
        parse_json(&self.delete(url).await?, "skills::VersionDeleted")
    }

    /// POST a multipart form.
    async fn post_form(
        &self,
        url: reqwest::Url,
        form: reqwest::multipart::Form,
    ) -> Result<Body> {
        let method = reqwest::Method::POST;
        let send = self.send(Repeat::Never, method, url, |request| {
            request.multipart(form)
        });
        self.ok_body(send.await?).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        prompt::{Container, Skill},
        utils::roundtrip,
    };

    const CREATED: &str = include_str!("../test/data/skills/created.json");
    const VERSION: &str = include_str!("../test/data/skills/version.json");
    const LIST: &str = include_str!("../test/data/skills/list.json");
    const VERSIONS: &str = include_str!("../test/data/skills/versions.json");

    /// The API writes every microsecond digit, and we no trailing zero: the
    /// same instant, but not the same bytes.
    fn trim_zero(raw: &str) -> String {
        raw.replace("0Z\"", "Z\"")
    }

    /// `raw` without the `id` that repeats `key`.
    fn without_repeated_id(raw: &str, key: &str) -> String {
        let mut raw: serde_json::Value = serde_json::from_str(raw).unwrap();
        let id = raw.as_object_mut().unwrap().remove("id").unwrap();
        assert_eq!(raw[key], id);
        raw.to_string()
    }

    /// Captured live 2026-12-23, from a skill since deleted.
    #[test]
    fn captured_skills_round_trip() {
        let skill: SkillInfo = roundtrip(CREATED);
        assert_eq!(skill.display_name, "Zorblax greeting");
        assert_eq!(skill.source, SkillSource::Custom);

        let version: SkillVersion = roundtrip(&trim_zero(VERSION));
        assert_eq!(version.skill_id, skill.id);
        assert_eq!(version.name, "zorblax-greeting");

        let list: Page = roundtrip(&trim_zero(LIST));
        assert_eq!(list[0].id, skill.id);
        assert_eq!(list[1].id, SkillId::from("xlsx"));
        assert_eq!(list[1].source, SkillSource::Anthropic);
        let next = list.next().expect("not the last page");
        assert!(next.page.unwrap().starts_with("page_"));

        let versions: VersionPage = roundtrip(VERSIONS);
        assert_eq!(versions.len(), 1);
        assert!(versions.next().is_some());

        let deleted: Deleted = roundtrip(&without_repeated_id(
            include_str!("../test/data/skills/deleted.json"),
            "skill_id",
        ));
        assert_eq!(deleted, Deleted::new(&skill));
        let deleted: VersionDeleted = roundtrip(&without_repeated_id(
            include_str!("../test/data/skills/version_deleted.json"),
            "skill_version_id",
        ));
        assert_eq!(deleted, VersionDeleted::new(&version));
    }

    /// The documented sources, and one the crate doesn't know.
    #[test]
    fn a_source_is_an_object_here_and_a_string_there() {
        for source in ["anthropic_example", "plugin", "a_future_source"] {
            let raw = CREATED.replace(
                r#""source":{"type":"custom"}"#,
                &format!(r#""source":{{"type":"{source}"}}"#),
            );
            let skill: SkillInfo = roundtrip(&raw);
            assert_eq!(skill.source.name(), source);
            let loaded = serde_json::to_value(Skill::from(&skill)).unwrap();
            assert_eq!(loaded["type"], source);
        }
    }

    /// Captured live (Haiku 4.5, 2026-12-23): the container a pinned upload
    /// was loaded into, from both paths, and the request that asks for it.
    #[test]
    fn an_upload_is_loaded_by_what_describes_it() {
        let container = |message: crate::response::Message| {
            message.container.expect("a container").skills.unwrap()
        };
        let sync = container(roundtrip(include_str!(
            "../test/data/skills/custom.response.json"
        )));
        #[cfg(feature = "client")]
        assert_eq!(
            sync,
            container(crate::stream::tests::assembled_sse(include_str!(
                "../test/data/skills/custom.sse.stream.txt"
            )))
        );

        let [loaded] = &sync[..] else {
            panic!("one skill: {sync:?}")
        };
        let version = loaded.version.clone().unwrap();
        let version = SkillVersion::new(version, &loaded.id, "zorblax");
        let skill = SkillInfo::new(&loaded.id, "Zorblax", &version);
        assert_eq!(&Skill::custom(&skill).version(&version), loaded);
        assert_eq!(&Skill::from(&skill).version(&version), loaded);

        let request: serde_json::Value = serde_json::from_str(include_str!(
            "../test/data/requests/custom_skill.json"
        ))
        .unwrap();
        let pinned = Container::from(Skill::from(&skill).version(&version));
        assert_eq!(serde_json::to_value(pinned).unwrap(), request["container"]);
        assert_eq!(
            Container::from(&skill),
            Container::default().add_skill(&skill)
        );
    }

    #[test]
    fn files_read_a_directory_and_hide_their_content() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("greeting");
        let scripts = skill.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("greet.py"), "print()").unwrap();
        std::fs::write(skill.join("SKILL.md"), "a secret").unwrap();

        let files = Files::from_dir(&skill).unwrap();
        assert_eq!(
            files,
            Files::from([
                ("SKILL.md", "a secret"),
                ("scripts/greet.py", "print()"),
            ])
            .directory("greeting")
        );
        assert_eq!(Files::from_dir(scripts.join("..")).unwrap(), files);
        let shown = format!("{:?}", Upload::from(files));
        assert!(shown.contains("[8 bytes]"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(Files::from_dir(dir.path().join("nope")).is_err());
    }

    /// `from_dir` refuses `dir`, naming `path` and saying `why`.
    fn refused(dir: &Path, path: &str, why: &str) {
        let error = Files::from_dir(dir).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let error = error.to_string();
        assert!(error.contains(path) && error.contains(why), "{error}");
    }

    #[test]
    fn a_hidden_file_is_refused_unless_added_by_hand() {
        for (hidden, named) in [
            (".env", ".env"),
            (".git/config", ".git"),
            ("docs/.notes", ".notes"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("SKILL.md"), "x").unwrap();
            let path = dir.path().join(hidden);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "KEY=1").unwrap();
            refused(dir.path(), named, "Files::file");
        }
        let files = Files::from(("SKILL.md", "x")).file(".env", "KEY=1");
        assert_eq!(files.files.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_line_breaks_are_refused() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("skill");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "x").unwrap();

        // The root itself, with and without the slash that follows a link.
        let root = dir.path().join("root");
        symlink(&skill, &root).unwrap();
        refused(&root, "root", "symbolic link");
        refused(&root.join(""), "root", "symbolic link");

        let link = skill.join("link.md");
        symlink("/etc/hostname", &link).unwrap();
        refused(&skill, "link.md", "not a regular file");
        std::fs::remove_file(link).unwrap();

        for name in ["a\nb.md", "a\rb.md"] {
            let path = skill.join(name);
            std::fs::write(&path, "x").unwrap();
            refused(&skill, &name.escape_debug().to_string(), "control");
            std::fs::remove_file(path).unwrap();
        }
        assert_eq!(Files::from_dir(&skill).unwrap().files.len(), 1);
    }

    /// The one thing `from_dir` leaves out, as it says: an upload is of files.
    #[test]
    fn an_empty_directory_is_not_uploaded() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("SKILL.md"), "x").unwrap();
        std::fs::create_dir_all(dir.path().join("output/deep")).unwrap();
        let files = Files::from_dir(dir.path()).unwrap().files;
        assert_eq!(files, [("SKILL.md".into(), b"x".to_vec())]);
    }

    /// By its size on disk, so before it is read: these are sparse.
    #[test]
    fn a_directory_over_the_limit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let sparse = |name: &str, len| {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            file.set_len(len).unwrap();
        };
        sparse("a.bin", 1);
        sparse("b.bin", Files::MAX_BYTES - 1);
        assert_eq!(Files::from_dir(dir.path()).unwrap().files.len(), 2);
        sparse("a.bin", 2);
        refused(dir.path(), ".bin", "30 MB");
        sparse("b.bin", 1 << 32);
        refused(dir.path(), "b.bin", "30 MB");
    }

    /// What the endpoints take: a version can't be passed for a skill, nor the
    /// other way about.
    #[test]
    fn a_skill_and_its_version_do_not_mix() {
        use static_assertions::{assert_impl_all, assert_not_impl_any};

        assert_impl_all!(&'static SkillInfo: Into<SkillId>);
        assert_impl_all!(&'static SkillVersion: Into<SkillVersionId>);
        assert_not_impl_any!(
            &'static SkillVersion: Into<SkillId>, AsRef<str>
        );
        assert_not_impl_any!(
            &'static SkillInfo: Into<SkillVersionId>, AsRef<str>
        );
        assert_not_impl_any!(SkillVersionId: Into<SkillId>);
        assert_not_impl_any!(SkillId: Into<SkillVersionId>);
    }

    #[test]
    fn one_file_is_a_skill() {
        let files = Files::from(("SKILL.md", "x"));
        assert_eq!(files, Files::default().file("SKILL.md", "x"));
        assert_eq!(Upload::from(files.clone()), ("SKILL.md", "x").into());
        let upload = files.display_name("A label");
        assert_eq!(upload.display_name.as_deref(), Some("A label"));
    }

    /// The whole life of a skill: uploaded from a directory, listed, given a
    /// second version, loaded into a container, and deleted.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_skill_lifecycle() {
        use crate::{
            Prompt,
            client::{AnthropicError, Error},
            tool::ServerMethodDef,
        };
        use futures::TryStreamExt;

        // No `name`: the skill is called after its directory.
        let skill_md = |word: &str| {
            format!(
                "---\ndescription: How to greet the \
                 people of planet Zorblax.\n---\n\nGreet them with \"{word}\".\n"
            )
        };
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("zorblax-greeting");
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/greet.py"), "print('florp')").unwrap();
        std::fs::write(dir.join("SKILL.md"), skill_md("florp")).unwrap();

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();
        let upload = Files::from_dir(&dir)
            .unwrap()
            .display_name("Zorblax greeting");
        let skill = client.create_skill(upload).await.unwrap();

        // Collect every outcome before asserting on any, so that the skill is
        // deleted whatever happens.
        let first = client.skill_version(&skill, "latest").await;
        let second = client
            .create_skill_version(
                &skill,
                Files::from(("SKILL.md", skill_md("glorp")))
                    .directory("zorblax-greeting"),
            )
            .await;
        let listed = client
            .skills_from(SkillSource::Custom)
            .try_collect::<Vec<_>>()
            .await;
        let all = client.skills().try_collect::<Vec<_>>().await;
        let found = client.skill(&skill).await;
        let versions =
            client.skill_versions(&skill).try_collect::<Vec<_>>().await;
        let archive = client
            .download_skill_version(&skill, &skill.latest_version_id)
            .await;
        let prompt = Prompt::user(
            "Use your zorblax-greeting skill to greet Zorblax in one line.",
        )
        .add_tool(ServerMethodDef::code_execution())
        .container(Skill::from(&skill).version(&skill.latest_version_id));
        let answer =
            crate::utils::retry_transient("live_skill_lifecycle", || {
                client.message(&prompt)
            })
            .await;
        let version_deleted = client
            .delete_skill_version(&skill, &skill.latest_version_id)
            .await;
        // The first version is gone, so `latest` is the only one left.
        let only = client.skill_version(&skill, "latest").await;
        let only = match only {
            Ok(only) => client.delete_skill_version(&skill, only).await,
            Err(error) => Err(error),
        };
        assert_eq!(client.delete_skill(&skill).await.unwrap().id, skill.id);

        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(first.id, skill.latest_version_id);
        assert_eq!(first.name, "zorblax-greeting");
        assert_eq!(skill.display_name, "Zorblax greeting");
        let found = found.unwrap();
        assert_eq!(found.latest_version_id, second.id);
        assert!(listed.unwrap().contains(&found));
        let all = all.unwrap();
        assert!(all.contains(&found));
        assert!(all.iter().any(|s| s.source == SkillSource::Anthropic));
        assert_eq!(versions.unwrap(), [second, first.clone()]);

        // A zip archive names its files in the clear.
        let archive = archive.unwrap();
        let path = b"zorblax-greeting/scripts/greet.py";
        assert!(archive.windows(path.len()).any(|name| name == path));

        let answer = answer.unwrap();
        let said = answer.to_string().to_lowercase();
        assert!(said.contains("florp"), "{answer:#?}");
        let container = answer.container.as_ref().unwrap();
        let loaded = &container.skills.as_ref().unwrap()[0];
        assert_eq!(loaded, &Skill::custom(&skill).version(&first));

        assert_eq!(version_deleted.unwrap().id, first.id);
        assert!(matches!(
            only.unwrap_err(),
            Error::Anthropic(AnthropicError::InvalidRequest { .. })
        ));
        assert!(matches!(
            client.skill(&skill).await.unwrap_err(),
            Error::Anthropic(AnthropicError::NotFound { .. })
        ));
    }

    /// The skill is called after the directory, so its name is checked too.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_directory_needs_a_name_that_can_be_sent() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let dir = tempfile::tempdir().unwrap();
        let named = |name: &[u8]| {
            let path = dir.path().join(OsStr::from_bytes(name));
            std::fs::create_dir(&path).unwrap();
            path
        };
        for (path, why) in [
            (PathBuf::from("/"), "has no name"),
            (named(&[b'a', 0xff]), "is not UTF-8"),
            (named(b"a\nb"), "has a control character in its name"),
        ] {
            let error = Files::from_dir(&path).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().ends_with(why), "{error}");
        }
    }
}
