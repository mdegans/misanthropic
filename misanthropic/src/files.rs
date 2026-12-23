//! The [Files API]: upload a file once with [`Client::upload_file`], then
//! refer to it by [`FileId`] in any number of messages.
//!
//! ```rust,no_run
//! # #[cfg(feature = "client")]
//! # async fn example(
//! #     client: misanthropic::Client,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! use misanthropic::{Prompt, prompt::message::{Block, Role}};
//!
//! let facts = client
//!     .upload_file(("facts.txt", "The sky on planet Zorblax is purple."))
//!     .await?;
//!
//! let prompt = Prompt::default().add_message((
//!     Role::User,
//!     [
//!         Block::document_with_citations(&facts),
//!         "What color is the sky on planet Zorblax?".into(),
//!     ],
//! ))?;
//! println!("{}", client.message(&prompt).await?);
//!
//! client.delete_file(&facts).await?;
//! # Ok(())
//! # }
//! ```
//!
//! | The file | The block |
//! | --- | --- |
//! | a PDF or plain text | [`Block::Document`] |
//! | an image | [`Block::Image`] |
//! | data for the [code execution] container | [`Block::ContainerUpload`] |
//!
//! `Block::from(&file)` picks one by the file's
//! [media type](File::media_type).
//!
//! Every API key of a workspace can read every file in it, so a [`FileId`]
//! must never come from an untrusted user.
//!
//! [Files API]: <https://platform.claude.com/docs/en/build-with-claude/files>
//! [`Client::upload_file`]: crate::Client
//! [`Block::Document`]: crate::prompt::message::Block::Document
//! [`Block::Image`]: crate::prompt::message::Block::Image
//! [`Block::ContainerUpload`]: crate::prompt::message::Block::ContainerUpload
//! [code execution]: crate::tool::ServerMethodDef::code_execution

use std::{
    borrow::Cow,
    path::Path,
    time::{Duration, SystemTime},
};

#[cfg(feature = "client")]
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

use crate::prompt::message::{Block, DocumentSource, Image};
#[cfg(feature = "client")]
use crate::{
    Client,
    client::{Result, accepted, ok_body, parse_json},
};

/// The id (`file_…`) of a file in the [Files API](self). Converts from a
/// string or a [`File`], and is what [`DocumentSource::File`],
/// [`Image::File`] and [`Block::ContainerUpload`] refer to.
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
pub struct FileId(Cow<'static, str>);

impl FileId {
    /// The id as it is on the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FileId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<T> From<T> for FileId
where
    T: Into<Cow<'static, str>>,
{
    fn from(id: T) -> Self {
        Self(id.into())
    }
}

impl From<&FileId> for FileId {
    fn from(id: &FileId) -> Self {
        id.clone()
    }
}

impl From<File> for FileId {
    fn from(file: File) -> Self {
        file.id
    }
}

impl From<&File> for FileId {
    fn from(file: &File) -> Self {
        file.id.clone()
    }
}

/// An uploaded or generated file, as the [Files API](self) describes it: its
/// metadata, not its content.
///
/// Converts to a [`FileId`], a [`DocumentSource`], an [`Image`] or a
/// [`Block`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "file")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "File",
        transform = crate::json_schema::Tag("file")
    )
)]
#[non_exhaustive]
pub struct File {
    /// What messages and the other endpoints refer to the file by.
    pub id: FileId,
    /// The name it was uploaded or generated under.
    pub filename: Cow<'static, str>,
    /// The MIME type, given at upload or detected.
    #[serde(rename = "mime_type")]
    pub media_type: Cow<'static, str>,
    /// Size of the content in bytes.
    #[serde(rename = "size_bytes")]
    pub size: u64,
    /// When the file was created.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "crate::json_schema::DateTime")
    )]
    #[serde(with = "crate::timestamp")]
    pub created_at: SystemTime,
    /// When the content becomes unavailable (see [`Upload::expires_in`]), or
    /// `None` if it is kept until deleted. The metadata stays listed for up
    /// to 30 days after.
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "Option<crate::json_schema::DateTime>")
    )]
    #[serde(default, with = "crate::timestamp::option")]
    pub expires_at: Option<SystemTime>,
    /// Whether [`Client::download_file`](crate::Client) can fetch the
    /// content: true only of files a tool generated, never of an upload.
    #[serde(default)]
    pub downloadable: bool,
}

impl File {
    /// The metadata of a file, for tests: the [`Client`](crate::Client)
    /// returns real ones. The other fields are public.
    pub fn new<I, N, M>(id: I, filename: N, media_type: M) -> Self
    where
        I: Into<FileId>,
        N: Into<Cow<'static, str>>,
        M: Into<Cow<'static, str>>,
    {
        Self {
            id: id.into(),
            filename: filename.into(),
            media_type: media_type.into(),
            size: 0,
            created_at: SystemTime::UNIX_EPOCH,
            expires_at: None,
            downloadable: false,
        }
    }
}

/// The file's [`id`](File::id), which is how a [`Client`](crate::Client)
/// method takes it.
impl AsRef<str> for File {
    fn as_ref(&self) -> &str {
        self.id.as_str()
    }
}

/// What [`Client::delete_file`](crate::Client) deleted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "file_deleted")]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "json-schema",
    schemars(
        rename = "FileDeleted",
        transform = crate::json_schema::Tag("file_deleted")
    )
)]
#[non_exhaustive]
pub struct Deleted {
    /// The [`File::id`] of the file that is gone. The wire repeats it under
    /// the undocumented key `file_id`, which is ignored.
    pub id: FileId,
}

impl Deleted {
    /// The deletion of the file with this id, for tests.
    pub fn new(id: impl Into<FileId>) -> Self {
        Self { id: id.into() }
    }
}

// Not generic over `Into<FileId>`: a string could as well be the text or the
// URL of a source.
macro_rules! from_file {
    ($($file:ty),*) => {$(
        impl From<$file> for DocumentSource {
            fn from(file: $file) -> Self {
                Self::from_file_id(file)
            }
        }

        impl From<$file> for Image {
            fn from(file: $file) -> Self {
                Self::from_file_id(file)
            }
        }
    )*};
}

from_file!(FileId, &FileId, File, &File);

/// The block that suits the file's [media type](File::media_type): an image,
/// a document (PDF or plain text), or else a
/// [container upload](Block::ContainerUpload).
impl From<&File> for Block {
    fn from(file: &File) -> Self {
        // A type may carry parameters, like `text/plain; charset=utf-8`.
        let essence = file.media_type.split(';').next().unwrap_or_default();
        match essence.trim() {
            "application/pdf" | "text/plain" => Self::document(file),
            "image/jpeg" | "image/png" | "image/gif" | "image/webp" => {
                Image::from(file).into()
            }
            _ => Self::container_upload(file),
        }
    }
}

impl From<File> for Block {
    fn from(file: File) -> Self {
        Self::from(&file)
    }
}

/// A file to [upload](self): a name and its content, `(name, data)` for
/// short.
///
/// ```rust
/// use std::time::Duration;
/// use misanthropic::files::Upload;
///
/// let scores = Upload::new("scores.csv", "name,score\nada,3\n")
///     .media_type("text/csv")
///     .expires_in(Duration::from_secs(60 * 60));
/// ```
#[derive(Clone)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Upload {
    /// The name to keep the file under.
    pub filename: Cow<'static, str>,
    /// The content.
    pub data: Vec<u8>,
    /// See [`Self::media_type`].
    pub media_type: Option<Cow<'static, str>>,
    /// See [`Self::expires_in`].
    pub expires_in: Option<Duration>,
}

impl Upload {
    /// A file with this name and content, kept until deleted.
    pub fn new<N, D>(filename: N, data: D) -> Self
    where
        N: Into<Cow<'static, str>>,
        D: Into<Vec<u8>>,
    {
        Self {
            filename: filename.into(),
            data: data.into(),
            media_type: None,
            expires_in: None,
        }
    }

    /// Read a file from disk, keeping its name.
    pub fn from_path(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref();
        let data = std::fs::read(path)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Self::new(name, data))
    }

    /// Set the MIME type, which the API otherwise detects from the content:
    /// any text, Markdown and CSV included, is then `text/plain`, which a
    /// [`Document`](Block::Document) takes.
    pub fn media_type<T>(mut self, media_type: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.media_type = Some(media_type.into());
        self
    }

    /// Have the file [expire] this long after upload, in whole seconds. The
    /// API takes an hour to 90 days, and it can't be changed later.
    ///
    /// [expire]: <https://platform.claude.com/docs/en/build-with-claude/files#file-expiration>
    pub fn expires_in(mut self, after: Duration) -> Self {
        self.expires_in = Some(after);
        self
    }
}

impl<N, D> From<(N, D)> for Upload
where
    N: Into<Cow<'static, str>>,
    D: Into<Vec<u8>>,
{
    fn from((filename, data): (N, D)) -> Self {
        Self::new(filename, data)
    }
}

/// Shows the size of the content, not the content.
impl std::fmt::Debug for Upload {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Upload")
            .field("filename", &self.filename)
            .field("data", &format_args!("[{} bytes]", self.data.len()))
            .field("media_type", &self.media_type)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// Which [`Page`] of the [file list] to fetch. The default is the first
/// page at the API's own size (20).
///
/// Not [`page::Query`](crate::page::Query): this endpoint pages by an opaque
/// token, forward only, where the batches page by item id in either
/// direction.
///
/// [file list]: <https://platform.claude.com/docs/en/api/files/list>
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Query {
    /// The [`Page::next_page`] of the page before; the first page when
    /// `None`.
    pub page: Option<Cow<'static, str>>,
    /// Files per page. The API accepts 1 to 1000 and answers any other
    /// number with a `400`.
    pub limit: Option<u16>,
}

impl Query {
    /// Continue from a [`Page::next_page`].
    pub fn page<T>(mut self, page: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.page = Some(page.into());
        self
    }

    /// Set [`limit`](Self::limit), the number of files per page.
    pub fn limit(mut self, limit: impl Into<Option<u16>>) -> Self {
        self.limit = limit.into();
        self
    }

    /// Add this to `url`'s query string.
    #[cfg(feature = "client")]
    fn append_to(self, url: &mut reqwest::Url) {
        // Nothing to add, no `?`.
        if self == Self::default() {
            return;
        }
        let limit = self.limit.map(|n| ("limit", Cow::from(n.to_string())));
        let page = self.page.map(|page| ("page", page));
        url.query_pairs_mut()
            .extend_pairs(limit.into_iter().chain(page));
    }
}

/// One page of the file list, newest first, from
/// [`Client::files_page`](crate::Client): a thin wrapper that derefs to its
/// [`File`]s, as [`crate::Page`] does for the other lists. The Files API has
/// its own shape: a [`next_page`](Self::next_page) token, and none of the
/// `has_more`, `first_id` and `last_id` the others send.
#[derive(
    Clone,
    Debug,
    Default,
    Serialize,
    Deserialize,
    derive_more::Deref,
    derive_more::DerefMut,
)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "FilePage"))]
#[non_exhaustive]
pub struct Page {
    /// The files.
    #[deref]
    #[deref_mut]
    pub data: Vec<File>,
    /// The cursor of the next page, for [`Query::page`]; `None` on the last.
    #[serde(default)]
    pub next_page: Option<Cow<'static, str>>,
}

impl Page {
    /// The [`Query`] for the page after this one, or `None` on the last. Set
    /// a [`limit`](Query::limit) again if you want one.
    pub fn next(&self) -> Option<Query> {
        Some(Query::default().page(self.next_page.clone()?))
    }
}

impl From<Vec<File>> for Page {
    fn from(data: Vec<File>) -> Self {
        Self {
            data,
            next_page: None,
        }
    }
}

impl FromIterator<File> for Page {
    fn from_iter<I: IntoIterator<Item = File>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}

impl IntoIterator for Page {
    type Item = File;
    type IntoIter = std::vec::IntoIter<File>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.into_iter()
    }
}

impl<'a> IntoIterator for &'a Page {
    type Item = &'a File;
    type IntoIter = std::slice::Iter<'a, File>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.iter()
    }
}

impl<'a> IntoIterator for &'a mut Page {
    type Item = &'a mut File;
    type IntoIter = std::slice::IterMut<'a, File>;

    fn into_iter(self) -> Self::IntoIter {
        self.data.iter_mut()
    }
}

/// The [Files API](crate::files). The methods take a file by its id or by
/// anything that has one: a [`File`], a [`FileId`] or a string.
#[cfg(feature = "client")]
impl Client {
    /// Upload a file, to refer to by [`FileId`] in messages. Takes an
    /// [`Upload`] or a `(name, data)` pair, of up to 500 MB.
    pub async fn upload_file<U>(&self, upload: U) -> Result<File>
    where
        U: Into<Upload>,
    {
        use reqwest::multipart::{Form, Part};

        let upload = upload.into();

        #[cfg(feature = "log")]
        log::debug!("POST({}):{:?}", self.files_url, upload);

        let part = Part::bytes(upload.data).file_name(upload.filename);
        let part = match upload.media_type {
            Some(media_type) => part.mime_str(&media_type)?,
            None => part,
        };
        let form = Form::new().part("file", part);
        let form = match upload.expires_in {
            Some(after) => {
                form.text("expires_in_seconds", after.as_secs().to_string())
            }
            None => form,
        };

        let response = self
            .request_raw(reqwest::Method::POST, self.files_url.as_str())
            .multipart(form)
            .send()
            .await?;
        parse_json(&ok_body(response).await?, "files::File")
    }

    /// [Every file] in the workspace, newest first, as a stream that fetches
    /// pages as it is read. For one page at a time, see
    /// [`Self::files_page`].
    ///
    /// ```rust,no_run
    /// # async fn example(
    /// #     client: misanthropic::Client,
    /// # ) -> misanthropic::client::Result<()> {
    /// use futures::TryStreamExt;
    ///
    /// let mut files = client.files();
    /// while let Some(file) = files.try_next().await? {
    ///     println!("{} {}", file.id, file.filename);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [Every file]: <https://platform.claude.com/docs/en/api/files/list>
    pub fn files(&self) -> BoxStream<'_, Result<File>> {
        /// Items per page: a few dozen kilobytes.
        const LIMIT: u16 = 100;

        futures::StreamExt::boxed(async_stream::try_stream! {
            let mut query = Some(Query::default());
            while let Some(asked) = query {
                let page = self.files_page(asked.limit(LIMIT)).await?;
                query = page.next();
                for file in page {
                    yield file;
                }
            }
        })
    }

    /// One [`Page`] of the files in the workspace, newest first.
    /// [`Page::next`] is the query for the one after it; [`Self::files`]
    /// walks them all.
    pub async fn files_page(&self, query: Query) -> Result<Page> {
        let mut url = (*self.files_url).clone();
        query.append_to(&mut url);
        parse_json(&self.get(url).await?, "files::Page")
    }

    /// The files with these ids, up to 100 of them, newest first. An id the
    /// API doesn't know is left out, without an error.
    pub async fn files_by_id<I>(&self, ids: I) -> Result<Vec<File>>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let mut ids = ids.into_iter().peekable();
        // Without the filter the endpoint would list every file.
        if ids.peek().is_none() {
            return Ok(Vec::new());
        }
        let mut url = (*self.files_url).clone();
        url.query_pairs_mut()
            .extend_pairs(ids.map(|id| ("ids[]", id)));
        let page: Page = parse_json(&self.get(url).await?, "files::Page")?;
        Ok(page.data)
    }

    /// The metadata of one file. See [`Self::download_file`] for its
    /// content.
    pub async fn file<F>(&self, file: F) -> Result<File>
    where
        F: AsRef<str>,
    {
        let url = self.file_url(file.as_ref());
        parse_json(&self.get(url).await?, "files::File")
    }

    /// The content of a [`downloadable`](File::downloadable) file: one the
    /// [code execution] tool generated (see [`BashCodeExecutionOutput`]).
    /// The API answers a `400` for a file you uploaded. A generated file is
    /// kept until [deleted](Self::delete_file).
    ///
    /// [code execution]: crate::tool::ServerMethodDef::code_execution
    /// [`BashCodeExecutionOutput`]: crate::prompt::message::BashCodeExecutionOutput
    pub async fn download_file<F>(&self, file: F) -> Result<Vec<u8>>
    where
        F: AsRef<str>,
    {
        let mut url = self.file_url(file.as_ref());
        url.path_segments_mut()
            .expect("the files URL has a host")
            .push("content");
        let response = accepted(self.get_raw(url).await?).await?;
        Ok(response.bytes().await?.into())
    }

    /// [Delete] a file, for good.
    ///
    /// [Delete]: <https://platform.claude.com/docs/en/api/files/delete>
    pub async fn delete_file<F>(&self, file: F) -> Result<Deleted>
    where
        F: AsRef<str>,
    {
        let url = self.file_url(file.as_ref());
        let response = self
            .request_raw(reqwest::Method::DELETE, url)
            .send()
            .await?;
        parse_json(&ok_body(response).await?, "files::Deleted")
    }

    /// The file's URL: its id as one escaped path segment.
    fn file_url(&self, id: &str) -> reqwest::Url {
        let mut url = (*self.files_url).clone();
        url.path_segments_mut()
            .expect("the files URL has a host")
            .pop_if_empty()
            .push(id);
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::roundtrip;

    const UPLOADED: &str = include_str!("../test/data/files/uploaded.json");
    const GENERATED: &str = include_str!("../test/data/files/generated.json");
    const LIST: &str = include_str!("../test/data/files/list.json");

    /// Captured live 2026-12-23: an upload with `expires_in_seconds`, a file
    /// the code execution tool generated, and a page of the list.
    #[test]
    fn captured_files_round_trip() {
        let uploaded: File = roundtrip(UPLOADED);
        assert_eq!(uploaded.filename, "zorblax.txt");
        assert_eq!(uploaded.media_type, "text/plain");
        assert_eq!(uploaded.size, 76);
        assert!(!uploaded.downloadable);
        assert_eq!(
            uploaded.expires_at,
            Some(uploaded.created_at + Duration::from_secs(3600))
        );

        let generated: File = roundtrip(GENERATED);
        assert!(generated.downloadable);
        assert_eq!(generated.expires_at, None);

        // The undocumented `file_id` repeats `id`, and is not kept.
        let mut raw: serde_json::Value = serde_json::from_str(include_str!(
            "../test/data/files/deleted.json"
        ))
        .unwrap();
        let id = raw.as_object_mut().unwrap().remove("file_id").unwrap();
        assert_eq!(raw["id"], id);
        let deleted: Deleted = roundtrip(&raw.to_string());
        assert_eq!(deleted, Deleted::new(id.as_str().unwrap().to_owned()));

        let page: Page = roundtrip(LIST);
        assert_eq!(page.len(), 1);
        let next = page.next().expect("not the last page");
        assert!(next.page.unwrap().starts_with("page_"));
        assert_eq!(page.into_iter().collect::<Page>().next(), None);
    }

    #[test]
    fn an_id_converts_from_strings_and_files() {
        let id = FileId::from("file_1");
        let file = File::new("file_1", "a.txt", "text/plain");
        assert_eq!(FileId::from(String::from("file_1")), id);
        assert_eq!(FileId::from(&file), id);
        assert_eq!(FileId::from(&id), id);
        assert_eq!(FileId::from(file), id);
        assert_eq!(id.to_string(), id.as_ref());
        assert_eq!(serde_json::to_string(&id).unwrap(), r#""file_1""#);
    }

    #[test]
    fn a_file_becomes_the_block_for_its_type() {
        let block = |media_type: &'static str| {
            Block::from(File::new("file_1", "a", media_type))
        };
        assert!(block("text/plain").is_document());
        assert!(block("text/plain; charset=utf-8").is_document());
        assert!(block("application/pdf").is_document());
        assert!(block("image/png").is_image());
        assert!(block("text/csv").is_container_upload());
        assert!(block("image/svg+xml").is_container_upload());
    }

    #[test]
    fn an_upload_reads_a_path_and_hides_its_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "a secret").unwrap();

        let upload = Upload::from_path(&path).unwrap();
        assert_eq!(upload, Upload::from(("notes.txt", "a secret")));
        let shown = format!("{upload:?}");
        assert!(shown.contains("[8 bytes]"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(Upload::from_path(dir.path().join("nope")).is_err());
    }

    /// The other direction: a file goes into the code execution container,
    /// and the one a command makes of it is downloaded.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_generated_file_downloads() {
        use crate::{
            Client, Prompt,
            prompt::message::{BashCodeExecutionResultContent, Role},
            tool::ServerMethodDef,
        };

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();
        let hour = Duration::from_secs(3600);
        let scores = Upload::new("scores.csv", "bob,4\nada,3\n")
            .media_type("text/csv")
            .expires_in(hour);
        let scores = client.upload_file(scores).await.unwrap();
        let prompt = Prompt::default()
            .add_message((
                Role::User,
                [
                    Block::from(&scores),
                    "Run one bash command: sort $INPUT_DIR/scores.csv into \
                     $OUTPUT_DIR/sorted.csv. Then say done."
                        .into(),
                ],
            ))
            .unwrap()
            .add_tool(ServerMethodDef::code_execution());
        let answer = crate::utils::retry_transient(
            "live_generated_file_downloads",
            || client.message(&prompt),
        )
        .await;
        client.delete_file(&scores).await.unwrap();

        let answer = answer.unwrap();
        let mut downloads = Vec::new();
        for block in answer.inner.content.iter() {
            if let Block::BashCodeExecutionToolResult {
                content: BashCodeExecutionResultContent::Result { content, .. },
                ..
            } = block
            {
                for output in content {
                    downloads.push(client.download_file(&output.file_id).await);
                    client.delete_file(&output.file_id).await.unwrap();
                }
            }
        }
        let data = downloads.pop().expect("an output file").unwrap();
        assert_eq!(data, b"ada,3\nbob,4\n");
    }

    /// The whole life of a file: uploaded, listed, looked up, cited from a
    /// document, refused for download, and deleted.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_file_lifecycle() {
        use crate::{
            Client, Prompt,
            client::{AnthropicError, Error},
            prompt::message::Role,
        };
        use futures::TryStreamExt;

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();
        let upload =
            Upload::new("zorblax.md", "The sky on planet Zorblax is purple.")
                .media_type("text/plain")
                .expires_in(Duration::from_secs(3600));
        let file = client.upload_file(upload).await.unwrap();

        // Collect every outcome before asserting on any, so that the file is
        // deleted whatever happens.
        let listed = client.files().try_collect::<Vec<_>>().await;
        let by_id = client.files_by_id([&file]).await;
        let found = client.file(&file).await;
        let download = client.download_file(&file).await;
        let prompt = Prompt::default()
            .add_message((
                Role::User,
                [
                    Block::document_with_citations(&file),
                    "What color is the sky on planet Zorblax? \
                     Answer in one short sentence."
                        .into(),
                ],
            ))
            .unwrap();
        let answer =
            crate::utils::retry_transient("live_file_lifecycle", || {
                client.message(&prompt)
            })
            .await;
        assert_eq!(client.delete_file(&file).await.unwrap().id, file.id);

        assert!(listed.unwrap().contains(&file));
        assert_eq!(by_id.unwrap(), std::slice::from_ref(&file));
        assert_eq!(found.unwrap(), file);
        assert!(matches!(
            download.unwrap_err(),
            Error::Anthropic(AnthropicError::InvalidRequest { .. })
        ));
        let answer = answer.unwrap();
        let cited = answer.inner.content.iter().any(|block| {
            matches!(block, Block::Text { citations: Some(cs), .. }
                if cs.iter().any(|c| c.file_id() == Some(&file.id)))
        });
        assert!(cited, "expected a citation of the file: {answer:#?}");
        assert!(matches!(
            client.file(&file).await.unwrap_err(),
            Error::Anthropic(AnthropicError::NotFound { .. })
        ));
    }
}
