//! Client-side execution of the [text editor tool]
//! ([`ServerMethodDef::TextEditor`]).
//!
//! The text editor is *predefined* (you add it by versioned name via
//! [`TextEditor::latest`], no schema of your own) but *client-executed*: the
//! model emits an ordinary [`Use`] (`name: "str_replace_based_edit_tool"`)
//! whose [`input`](Use::input) is one of a small set of file operations
//! (`view` / `create` / `str_replace` / `insert`), and you run it against a
//! working tree you control. This module provides the typed
//! [`Command`](crate::tool::text_editor::Command) those
//! inputs deserialize into and [`FsEditorBackend`], a filesystem-backed
//! reference executor jailed to a single directory.
//!
//! Like [`memory`](crate::tool::memory), it *defines* like a server tool and
//! *executes* like a custom one — the two are siblings and share the path/text
//! plumbing in `fs`.
//!
//! ```no_run
//! # #[cfg(feature = "text-editor-fs")] // backend is feature-gated; doc isn't
//! # async fn f() -> Result<(), Box<dyn std::error::Error>> {
//! use misanthropic::{Prompt, tool::{TextEditor, Tool, text_editor::FsEditorBackend}};
//!
//! let mut backend = FsEditorBackend::new("./workspace").await?;
//! let mut prompt = Prompt::default().add_tool(TextEditor::latest());
//! // ... when an assistant `tool_use` named "str_replace_based_edit_tool"
//! // arrives as `call`:
//! # let call: misanthropic::tool::Use = todo!();
//! let result = backend.call(call).await; // typed dispatch + canonical reply
//! # let _ = (result, &mut prompt); Ok(())
//! # }
//! ```
//!
//! [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
//! [`ServerMethodDef::TextEditor`]: crate::tool::ServerMethodDef::TextEditor
//! [`TextEditor::latest`]: crate::tool::TextEditor::latest
//! [`Use`]: crate::tool::Use

use std::borrow::Cow;
#[cfg(feature = "text-editor-fs")]
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[cfg(feature = "text-editor-fs")]
use super::{MethodDef, ServerMethodDef, Tool, Use, fs};

/// A typed text-editor command, deserialized from an editor [`Use`]'s
/// [`input`](Use::input).
///
/// A known/unknown union (à la [`model::Model`]/[`Caller`]): commands this crate
/// has typed support for land in [`Known`]; anything else (e.g. the `undo_edit`
/// of an older tool version, dropped from `text_editor_20250728`) round-trips
/// through [`Other`](Command::Other) rather than failing to deserialize a
/// live response.
///
/// [`model::Model`]: crate::model::Model
/// [`Caller`]: crate::tool::Caller
#[derive(Clone, Debug, Deserialize, Serialize, derive_more::From)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
pub enum Command {
    /// A command with typed support.
    #[from]
    Known(Known),
    /// An unrecognized command, kept verbatim so it round-trips. Handle it
    /// yourself or return an error to the model.
    Other {
        /// The raw `command` discriminant.
        command: Cow<'static, str>,
        /// The command's remaining fields.
        #[serde(flatten)]
        rest: serde_json::Map<String, serde_json::Value>,
    },
}

/// The text-editor commands this crate models, internally tagged on `command`.
/// See the [text editor tool] reference for the full semantics of each.
///
/// [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "command", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Known {
    /// Show a file's contents (with line numbers) or list a directory.
    View {
        /// Path to the file or directory to view.
        path: Cow<'static, str>,
        /// Optional inclusive 1-indexed `[start, end]` line range for files
        /// (`-1` as the end reads to EOF).
        #[serde(skip_serializing_if = "Option::is_none")]
        view_range: Option<[i64; 2]>,
    },
    /// Create (or overwrite) a file with the given contents.
    Create {
        /// Destination path.
        path: Cow<'static, str>,
        /// Full contents of the new file.
        file_text: Cow<'static, str>,
    },
    /// Replace the single verbatim occurrence of `old_str` with `new_str`.
    StrReplace {
        /// Path of the file to edit.
        path: Cow<'static, str>,
        /// Text to find — must appear exactly once.
        old_str: Cow<'static, str>,
        /// Replacement text.
        new_str: Cow<'static, str>,
    },
    /// Insert text after a given (0-indexed-from-top) line.
    Insert {
        /// Path of the file to edit.
        path: Cow<'static, str>,
        /// Line after which to insert (`0` = beginning), in `[0, n_lines]`.
        insert_line: u64,
        /// Text to insert.
        insert_text: Cow<'static, str>,
    },
}

/// The `command` names of [`Known`], to tell a malformed command from an
/// unsupported one.
#[cfg(feature = "text-editor-fs")]
const KNOWN: [&str; 4] = ["view", "create", "str_replace", "insert"];

impl TryFrom<serde_json::Value> for Command {
    type Error = serde_json::Error;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        serde_json::from_value(value)
    }
}

/// Why a text-editor operation failed. Its [`Display`](std::fmt::Display) is
/// written for the model — it says what went wrong and (where useful) how to
/// recover, matching the strings the text editor tool is trained on.
#[cfg(feature = "text-editor-fs")]
#[derive(Debug)]
#[non_exhaustive]
pub enum EditorError {
    /// A path escaped the working directory (traversal / absolute).
    Traversal(String),
    /// A path is a symbolic link, or goes through one, below the root.
    Symlink(String),
    /// The path does not exist.
    NotFound(String),
    /// `old_str` did not appear in the file.
    NoMatch {
        /// The text that was searched for.
        old_str: String,
        /// The file searched.
        path: String,
    },
    /// `old_str` appeared more than once (ambiguous).
    MultipleMatches {
        /// The text that was searched for.
        old_str: String,
        /// 1-indexed lines where it occurred.
        lines: Vec<usize>,
    },
    /// `insert_line` was out of range.
    InvalidLine {
        /// The offending line number.
        insert_line: u64,
        /// The file's line count.
        n_lines: usize,
    },
    /// A command this crate does not model (e.g. `undo_edit`).
    UnknownCommand(String),
    /// A command this crate models, with a missing or malformed field.
    Malformed {
        /// The command's name.
        command: String,
        /// What is wrong with it.
        error: serde_json::Error,
    },
    /// An underlying I/O error.
    Io(std::io::Error),
}

#[cfg(feature = "text-editor-fs")]
impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Traversal(p) => write!(
                f,
                "Error: the path {p} is outside the working directory."
            ),
            Self::Symlink(p) => write!(
                f,
                "Error: the path {p} is a symbolic link, or goes through one. \
                 Links are not followed. Use another path."
            ),
            Self::NotFound(p) => write!(f, "Error: File {p} not found"),
            Self::NoMatch { old_str, path } => write!(
                f,
                "Error: No match found for `{old_str}` in {path}. Please check \
                 your text and try again."
            ),
            Self::MultipleMatches { old_str, lines } => {
                let count = lines.len();
                let lines = super::list_lines(lines);
                write!(
                    f,
                    "Error: Found {count} matches for `{old_str}` (lines: \
                     {lines}). Please provide more context to make a unique \
                     match."
                )
            }
            Self::InvalidLine {
                insert_line,
                n_lines,
            } => write!(
                f,
                "Error: Invalid `insert_line` parameter: {insert_line}. It \
                 should be within the range of lines of the file: \
                 [0, {n_lines}]"
            ),
            Self::UnknownCommand(c) => {
                write!(f, "Error: unsupported text editor command `{c}`")
            }
            Self::Malformed { command, error } => {
                write!(f, "Error: could not parse `{command}`: {error}")
            }
            Self::Io(e) => write!(f, "Error: {e}"),
        }
    }
}

#[cfg(feature = "text-editor-fs")]
impl std::error::Error for EditorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Malformed { error, .. } => Some(error),
            _ => None,
        }
    }
}

#[cfg(feature = "text-editor-fs")]
impl From<std::io::Error> for EditorError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// A filesystem-backed [text editor tool] executor, jailed to a single working
/// directory. Implements [`Tool`] so an editor `tool_use` dispatches through
/// [`Tool::call`] exactly like a custom tool.
///
/// Drop it into a [`ToolBox`](crate::tool::ToolBox) like any other tool, or
/// **use it directly**: add the definition to the prompt with
/// [`TextEditor::latest`](crate::tool::TextEditor::latest), and call
/// [`Tool::call`] with the editor `tool_use`.
/// Like [`FsMemoryBackend`], it contributes a [`Server`](crate::tool::MethodDef)
/// def (via [`definitions`](Tool::definitions)) routed by its fixed bare wire
/// name `"str_replace_based_edit_tool"` rather than namespaced — so a `ToolBox`
/// installs the def *and* dispatches the resulting `tool_use` back here, with no
/// per-tool special-casing.
///
/// Every path the model sends is taken as root-relative and validated to stay
/// within [`root`] (no `..` or absolute escapes). Unlike the memory backend
/// there is no extension allowlist — the editor edits files of any type.
///
/// **No symbolic link below the root is followed**, wherever it leads: a path
/// that is one, or goes through one, is refused, and a listing shows it as what
/// it is. The root itself can be one. This is looked up just before the file is
/// used, so it holds against the model, which can't make a link with this tool,
/// but not against another program that swaps a directory for a link at that
/// very moment. Don't let one you don't trust, such as a shell you give the
/// model, write to the same directory. Hard links can't be told from files.
///
/// [text editor tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool>
/// [`FsMemoryBackend`]: crate::tool::memory::FsMemoryBackend
/// [`root`]: FsEditorBackend::root
#[cfg(feature = "text-editor-fs")]
#[derive(Clone, Debug)]
pub struct FsEditorBackend {
    /// The working directory all paths are jailed to.
    root: PathBuf,
    /// Truncate a `view`'s file contents to this many characters, if set.
    /// Mirrored onto the advertised [`definitions`](Tool::definitions).
    max_characters: Option<u32>,
}

#[cfg(feature = "text-editor-fs")]
impl FsEditorBackend {
    /// A backend rooted at `root` (created if missing). Every path the model
    /// sends is resolved under it.
    pub async fn new(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        tokio::fs::create_dir_all(&root).await?;
        Ok(Self {
            root,
            max_characters: None,
        })
    }

    /// Show at most `max` characters of a file per `view` (advertised on the
    /// tool definition as `max_characters`, and enforced locally). A view that
    /// this cuts says which lines are missing, for a `view_range` to read.
    pub fn with_max_characters(mut self, max: u32) -> Self {
        self.max_characters = Some(max);
        self
    }

    /// The working directory all paths are jailed to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Map a model-supplied (root-relative) path onto [`root`](Self::root),
    /// rejecting anything that would escape it. See [`fs::resolve_jailed`]. By
    /// its text alone: use [`locate`](Self::locate) for a path to do something
    /// with.
    fn resolve(&self, path: &str) -> Result<PathBuf, EditorError> {
        fs::resolve_jailed(&self.root, path, None)
            .ok_or_else(|| EditorError::Traversal(path.to_string()))
    }

    /// [`resolve`](Self::resolve) a path, rejecting one that is a symbolic
    /// link or goes through one.
    async fn locate(&self, path: &str) -> Result<PathBuf, EditorError> {
        let resolved = self.resolve(path)?;
        match fs::symlink_below(&self.root, &resolved).await? {
            Some(_) => Err(EditorError::Symlink(path.to_string())),
            None => Ok(resolved),
        }
    }

    /// Run one [`Command`], returning the canonical model-facing string.
    async fn run(&self, command: Command) -> Result<String, EditorError> {
        match command {
            Command::Known(Known::View { path, view_range }) => {
                self.view(&path, view_range).await
            }
            Command::Known(Known::Create { path, file_text }) => {
                self.create(&path, &file_text).await
            }
            Command::Known(Known::StrReplace {
                path,
                old_str,
                new_str,
            }) => self.str_replace(&path, &old_str, &new_str).await,
            Command::Known(Known::Insert {
                path,
                insert_line,
                insert_text,
            }) => self.insert(&path, insert_line, &insert_text).await,
            Command::Other { command, rest } => {
                let error = fs::malformed::<Known>(&KNOWN, &command, rest);
                let command = command.into_owned();
                Err(match error {
                    Some(error) => EditorError::Malformed { command, error },
                    None => EditorError::UnknownCommand(command),
                })
            }
        }
    }

    /// Whether `path` is an existing regular file (async stat).
    async fn is_file(&self, path: &Path) -> bool {
        tokio::fs::metadata(path)
            .await
            .map(|m| m.is_file())
            .unwrap_or(false)
    }

    async fn view(
        &self,
        path: &str,
        range: Option<[i64; 2]>,
    ) -> Result<String, EditorError> {
        let resolved = self.locate(path).await?;
        match tokio::fs::metadata(&resolved).await {
            Ok(meta) if meta.is_dir() => self.list_dir(&resolved).await,
            Ok(meta) if meta.is_file() => {
                let content = tokio::fs::read_to_string(&resolved).await?;
                let range = fs::normalize_range(range);
                Ok(match self.max_characters {
                    Some(max) => fs::with_line_numbers_capped(
                        &content,
                        range,
                        max as usize,
                    ),
                    None => fs::with_line_numbers(&content, range),
                })
            }
            _ => Err(EditorError::NotFound(path.to_string())),
        }
    }

    /// A plain, sorted directory listing (one level), directories suffixed with
    /// `/` and symbolic links marked — enough for the model to navigate without
    /// the memory tool's richer JSON-with-mtime shape.
    async fn list_dir(&self, real: &Path) -> Result<String, EditorError> {
        let mut read_dir = tokio::fs::read_dir(real).await?;
        let mut names = Vec::new();
        while let Some(entry) = read_dir.next_entry().await? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // Of the entry itself, not of what a link leads to.
            names.push(match entry.file_type().await {
                Ok(kind) if kind.is_dir() => format!("{name}/"),
                Ok(kind) if kind.is_symlink() => {
                    format!("{name} (symbolic link, not followed)")
                }
                _ => name.into_owned(),
            });
        }
        names.sort();
        Ok(names.join("\n"))
    }

    async fn create(
        &self,
        path: &str,
        file_text: &str,
    ) -> Result<String, EditorError> {
        let resolved = self.locate(path).await?;
        if let Some(parent) = resolved.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&resolved, file_text).await?;
        Ok(format!("File created successfully at: {path}"))
    }

    async fn str_replace(
        &self,
        path: &str,
        old_str: &str,
        new_str: &str,
    ) -> Result<String, EditorError> {
        let resolved = self.locate(path).await?;
        if !self.is_file(&resolved).await {
            return Err(EditorError::NotFound(path.to_string()));
        }
        let content = tokio::fs::read_to_string(&resolved).await?;
        let matches = fs::match_lines(&content, old_str);
        match matches.len() {
            0 => Err(EditorError::NoMatch {
                old_str: old_str.to_string(),
                path: path.to_string(),
            }),
            1 => {
                let updated = content.replacen(old_str, new_str, 1);
                tokio::fs::write(&resolved, &updated).await?;
                Ok("Successfully replaced text at exactly one location."
                    .to_string())
            }
            _ => Err(EditorError::MultipleMatches {
                old_str: old_str.to_string(),
                lines: matches,
            }),
        }
    }

    async fn insert(
        &self,
        path: &str,
        insert_line: u64,
        insert_text: &str,
    ) -> Result<String, EditorError> {
        let resolved = self.locate(path).await?;
        if !self.is_file(&resolved).await {
            return Err(EditorError::NotFound(path.to_string()));
        }
        let content = tokio::fs::read_to_string(&resolved).await?;
        let updated = fs::insert_after(&content, insert_line, insert_text)
            .ok_or_else(|| EditorError::InvalidLine {
                insert_line,
                n_lines: content.lines().count(),
            })?;
        tokio::fs::write(&resolved, &updated).await?;
        Ok(format!("The file {path} has been edited."))
    }
}

#[cfg(feature = "text-editor-fs")]
#[async_trait::async_trait]
impl Tool for FsEditorBackend {
    fn name(&self) -> &str {
        "str_replace_based_edit_tool"
    }

    /// The predefined [`text_editor`](ServerMethodDef::TextEditor) tool def,
    /// carrying this backend's [`max_characters`](Self::with_max_characters).
    /// Contributing it here (rather than expecting the caller to
    /// [`add_tool`](crate::Prompt::add_tool) it separately) is what lets the
    /// backend drop into a [`ToolBox`](crate::tool::ToolBox): the box installs
    /// this def and routes the resulting bare `"str_replace_based_edit_tool"`
    /// `tool_use` straight back to [`call`](Self::call).
    fn definitions(&self) -> Vec<MethodDef> {
        vec![MethodDef::Server(ServerMethodDef::TextEditor(
            crate::tool::TextEditor {
                max_characters: self.max_characters,
                ..Default::default()
            },
        ))]
    }

    async fn call(&mut self, call: Use) -> crate::tool::Result {
        let id = call.id;
        let command = match Command::try_from(call.input) {
            Ok(command) => command,
            Err(e) => {
                return crate::tool::Result::new(
                    id,
                    format!("Error: could not parse editor command: {e}"),
                )
                .error();
            }
        };
        match self.run(command).await {
            Ok(content) => crate::tool::Result::new(id, content),
            Err(e) => crate::tool::Result::new(id, e.to_string()).error(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_known_roundtrips() {
        for raw in [
            r#"{"command":"view","path":"primes.py"}"#,
            r#"{"command":"view","path":"primes.py","view_range":[1,10]}"#,
            r#"{"command":"create","path":"a.py","file_text":"x = 1\n"}"#,
            r#"{"command":"str_replace","path":"a.py","old_str":"x","new_str":"y"}"#,
            r##"{"command":"insert","path":"a.py","insert_line":0,"insert_text":"# top\n"}"##,
        ] {
            let cmd: Command = serde_json::from_str(raw).unwrap();
            assert!(matches!(cmd, Command::Known(_)), "{raw}");
        }
    }

    /// [`KNOWN`] is every command [`Known`] has, by serde's own list.
    #[cfg(feature = "text-editor-fs")]
    #[test]
    fn known_names_match_the_enum() {
        let error = serde_json::from_str::<Known>(r#"{"command":""}"#)
            .unwrap_err()
            .to_string();
        let names: Vec<&str> = error.split('`').skip(3).step_by(2).collect();
        assert_eq!(names, KNOWN, "{error}");
    }

    #[test]
    fn command_unknown_is_caught_not_dropped() {
        // `undo_edit` was removed in text_editor_20250728; it must round-trip
        // through `Other` rather than fail to deserialize.
        let raw = r#"{"command":"undo_edit","path":"a.py"}"#;
        let cmd: Command = serde_json::from_str(raw).unwrap();
        match cmd {
            Command::Other { command, rest } => {
                assert_eq!(command, "undo_edit");
                assert_eq!(rest["path"], "a.py");
            }
            other => panic!("expected Other, got {other:?}"),
        }
    }

    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn rejects_path_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let backend = FsEditorBackend::new(dir.path()).await.unwrap();
        for evil in ["../escape.py", "/etc/passwd", "a/../../b"] {
            assert!(matches!(
                backend.resolve(evil),
                Err(EditorError::Traversal(_))
            ));
        }
    }

    /// The bug: only the text of a path was looked at, so a link below the root
    /// led out of it, one to nothing too.
    #[cfg(all(feature = "text-editor-fs", unix))]
    #[tokio::test]
    async fn a_symlink_is_not_followed() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.py");
        std::fs::write(&secret, "TOPSECRET").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        symlink(outside.path(), real.join("link")).unwrap();
        symlink(&secret, real.join("secret.py")).unwrap();
        symlink(outside.path().join("new.py"), real.join("new.py")).unwrap();
        // The root itself may be a link.
        let root = dir.path().join("root");
        symlink(&real, &root).unwrap();
        let backend = FsEditorBackend::new(&root).await.unwrap();

        for path in [
            "link",
            "link/secret.py",
            "link/new.py",
            "secret.py",
            "new.py",
        ] {
            for command in [
                Known::View {
                    path: path.into(),
                    view_range: None,
                },
                Known::Create {
                    path: path.into(),
                    file_text: "x".into(),
                },
                Known::StrReplace {
                    path: path.into(),
                    old_str: "TOPSECRET".into(),
                    new_str: "x".into(),
                },
                Known::Insert {
                    path: path.into(),
                    insert_line: 0,
                    insert_text: "x".into(),
                },
            ] {
                let case = format!("{command:?}");
                let error = backend.run(command.into()).await.unwrap_err();
                assert!(
                    matches!(&error, EditorError::Symlink(p) if p == path),
                    "{case}: {error}"
                );
            }
        }
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "TOPSECRET");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);

        let listing = backend
            .run(Command::Known(Known::View {
                path: "".into(),
                view_range: None,
            }))
            .await
            .unwrap();
        assert_eq!(
            listing,
            "link (symbolic link, not followed)\n\
             new.py (symbolic link, not followed)\n\
             secret.py (symbolic link, not followed)\n\
             sub/"
        );
    }

    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn create_view_replace_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let backend = FsEditorBackend::new(dir.path()).await.unwrap();

        backend
            .run(Command::Known(Known::Create {
                path: "primes.py".into(),
                file_text: "alpha\nbeta\n".into(),
            }))
            .await
            .unwrap();

        // Any extension is allowed (no memory-style allowlist).
        backend
            .run(Command::Known(Known::Create {
                path: "notes.txt".into(),
                file_text: "x".into(),
            }))
            .await
            .unwrap();

        let viewed = backend
            .run(Command::Known(Known::View {
                path: "primes.py".into(),
                view_range: None,
            }))
            .await
            .unwrap();
        assert!(viewed.contains("     1\talpha"));
        assert!(viewed.contains("     2\tbeta"));

        let ok = backend
            .run(Command::Known(Known::StrReplace {
                path: "primes.py".into(),
                old_str: "beta".into(),
                new_str: "gamma".into(),
            }))
            .await
            .unwrap();
        assert!(ok.contains("exactly one location"));
        let body =
            std::fs::read_to_string(dir.path().join("primes.py")).unwrap();
        assert_eq!(body, "alpha\ngamma\n");
    }

    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn str_replace_reports_ambiguity() {
        let dir = tempfile::tempdir().unwrap();
        let backend = FsEditorBackend::new(dir.path()).await.unwrap();
        backend
            .run(Command::Known(Known::Create {
                path: "d.py".into(),
                file_text: "dup\ndup\n".into(),
            }))
            .await
            .unwrap();
        match backend
            .run(Command::Known(Known::StrReplace {
                path: "d.py".into(),
                old_str: "dup".into(),
                new_str: "x".into(),
            }))
            .await
        {
            Err(EditorError::MultipleMatches { lines, .. }) => {
                assert_eq!(lines, vec![1, 2]);
            }
            other => panic!("expected MultipleMatches, got {other:?}"),
        }
    }

    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn view_range_and_max_characters() {
        let dir = tempfile::tempdir().unwrap();
        let backend = FsEditorBackend::new(dir.path())
            .await
            .unwrap()
            .with_max_characters(3);
        backend
            .run(Command::Known(Known::Create {
                path: "f.txt".into(),
                file_text: "abcdefgh\n".into(),
            }))
            .await
            .unwrap();
        // max_characters counts the file's text, not the line numbers, and
        // the model is told of the cut.
        let viewed = backend
            .run(Command::Known(Known::View {
                path: "f.txt".into(),
                view_range: None,
            }))
            .await
            .unwrap();
        assert!(viewed.starts_with("     1\tabc\n[Cut at"), "{viewed}");
        // The def advertises the cap.
        let defs = backend.definitions();
        let json = serde_json::to_value(&defs[0]).unwrap();
        assert_eq!(json["max_characters"], 3);
    }

    #[test]
    fn text_editor_definition_roundtrips() {
        use crate::tool::{MethodDef, ServerMethodDef, TextEditor};
        // Request-side wire shape: a bare versioned `type` + `name`, no schema.
        let server: ServerMethodDef = crate::utils::roundtrip(
            r#"{"type":"text_editor_20250728","name":"str_replace_based_edit_tool"}"#,
        );
        assert!(matches!(server, ServerMethodDef::TextEditor(_)));
        // `add_tool(TextEditor::latest())` wraps it as a `MethodDef::Server`.
        let def: MethodDef = TextEditor::latest().into();
        assert_eq!(
            serde_json::to_value(&def).unwrap(),
            serde_json::json!({
                "type": "text_editor_20250728",
                "name": "str_replace_based_edit_tool",
            }),
        );
    }

    /// Dropping the backend into a [`ToolBox`] must surface *exactly* the def
    /// you'd otherwise hand to `add_tool(TextEditor::latest())` — bare-named and
    /// un-namespaced — so the wire bytes don't change, only who supplies them.
    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn toolbox_editor_def_matches_hand_added() {
        use crate::tool::{MethodDef, TextEditor, Tool, ToolBox};

        let dir = tempfile::tempdir().unwrap();
        let tools =
            ToolBox::new().add(FsEditorBackend::new(dir.path()).await.unwrap());

        let hand: MethodDef = TextEditor::latest().into();
        assert_eq!(tools.definitions(), vec![hand]);
    }

    /// A bare `"str_replace_based_edit_tool"` `tool_use` — exactly what the
    /// model emits — routes through the box to the backend with no namespacing.
    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn toolbox_routes_bare_editor_name() {
        use crate::tool::{Tool, ToolBox, Use};

        let dir = tempfile::tempdir().unwrap();
        let mut tools =
            ToolBox::new().add(FsEditorBackend::new(dir.path()).await.unwrap());

        let result = tools
            .call(
                Use::new(
                    "str_replace_based_edit_tool",
                    serde_json::json!({
                        "command": "create",
                        "path": "note.py",
                        "file_text": "print('hi')\n",
                    }),
                )
                .with_id("id"),
            )
            .await;

        assert!(!result.is_error(), "{}", result.content);
        assert!(dir.path().join("note.py").exists());
    }

    /// Dispatch one editor command through [`Tool::call`], returning whether
    /// it errored and the raw model-facing text.
    #[cfg(feature = "text-editor-fs")]
    async fn call(
        backend: &mut FsEditorBackend,
        input: serde_json::Value,
    ) -> (bool, String) {
        let result = backend
            .call(Use::new("str_replace_based_edit_tool", input).with_id("id"))
            .await;
        let text = match result.content.iter().next() {
            Some(crate::prompt::message::Block::Text { text, .. }) => {
                text.to_string()
            }
            other => panic!("expected one text block, got {other:?}"),
        };
        (result.is_error(), text)
    }

    #[cfg(feature = "text-editor-fs")]
    #[tokio::test]
    async fn every_command_and_its_errors() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let mut backend = FsEditorBackend::new(dir.path())
            .await
            .unwrap()
            .with_max_characters(9);
        assert_eq!(backend.root(), dir.path());
        let Some(MethodDef::Server(ServerMethodDef::TextEditor(def))) =
            backend.definitions().pop()
        else {
            panic!("expected the text editor def");
        };
        assert_eq!(def.max_characters, Some(9));

        let (err, text) = call(
            &mut backend,
            json!({ "command": "create", "path": "src/a.py",
                "file_text": "one\ntwo\nthree\n" }),
        )
        .await;
        assert!(!err && text.contains("src/a.py"), "{text}");

        // Views: a directory (sorted, dirs suffixed), a ranged file view to
        // EOF, the character cap, and a missing file.
        std::fs::write(dir.path().join("b.txt"), "").unwrap();
        let (err, text) =
            call(&mut backend, json!({ "command": "view", "path": "." })).await;
        assert!(!err);
        assert_eq!(text, "b.txt\nsrc/");
        let (_, text) = call(
            &mut backend,
            json!({ "command": "view", "path": "src/a.py",
                "view_range": [2, -1] }),
        )
        .await;
        assert!(text.contains("2\ttwo") && !text.contains("one"), "{text}");
        let (_, text) = call(
            &mut backend,
            json!({ "command": "view", "path": "src/a.py" }),
        )
        .await;
        assert!(!text.contains("three"), "capped at 9 chars: {text}");
        assert!(text.contains("view_range [3, 3]"), "{text}");
        let (err, text) = call(
            &mut backend,
            json!({ "command": "view", "path": "src/a.py",
                "view_range": [3, 3] }),
        )
        .await;
        assert!(!err);
        assert_eq!(text, "     3\tthree\n", "what the cap hid");
        let (err, text) =
            call(&mut backend, json!({ "command": "view", "path": "x.py" }))
                .await;
        assert!(err && text.contains("not found"), "{text}");

        // str_replace: unique, missing, ambiguous, absent file.
        let replace = |old: &str, path: &str| {
            json!({ "command": "str_replace", "path": path,
                "old_str": old, "new_str": "2" })
        };
        let (err, text) = call(&mut backend, replace("two", "src/a.py")).await;
        assert!(!err && text.contains("exactly one"), "{text}");
        let (err, text) = call(&mut backend, replace("zzz", "src/a.py")).await;
        assert!(err && text.contains("No match"), "{text}");
        std::fs::write(dir.path().join("d.py"), "x\nx\n").unwrap();
        let (err, text) = call(&mut backend, replace("x", "d.py")).await;
        assert!(err && text.contains("Found 2 matches"), "{text}");
        let (err, _) = call(&mut backend, replace("x", "gone.py")).await;
        assert!(err);

        // insert: valid, out of range, absent file.
        let insert = |line: u64, path: &str| {
            json!({ "command": "insert", "path": path,
                "insert_line": line, "insert_text": "# top\n" })
        };
        let (err, _) = call(&mut backend, insert(0, "d.py")).await;
        assert!(!err);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("d.py")).unwrap(),
            "# top\nx\nx\n"
        );
        let (err, text) = call(&mut backend, insert(99, "d.py")).await;
        assert!(err && text.contains("[0, 3]"), "{text}");
        let (err, _) = call(&mut backend, insert(0, "gone.py")).await;
        assert!(err);

        // Traversal, an unmodeled command, and input that isn't a command.
        let (err, text) = call(
            &mut backend,
            json!({ "command": "view", "path": "../escape" }),
        )
        .await;
        assert!(err && text.contains("outside the working"), "{text}");
        let (err, text) = call(
            &mut backend,
            json!({ "command": "undo_edit", "path": "d.py" }),
        )
        .await;
        assert!(err && text.contains("unsupported"), "{text}");
        assert!(text.contains("`undo_edit`"), "{text}");
        // One it does model, badly formed, isn't called unsupported.
        let (err, text) = call(
            &mut backend,
            json!({ "command": "str_replace", "path": "d.py", "old_str": "x" }),
        )
        .await;
        assert!(err && text.contains("missing field `new_str`"), "{text}");
        assert!(!text.contains("unsupported"), "{text}");
        let (err, text) = call(&mut backend, json!("view")).await;
        assert!(err && text.contains("could not parse"), "{text}");
    }

    #[cfg(feature = "text-editor-fs")]
    #[test]
    fn errors_display_for_the_model() {
        use std::error::Error as _;

        let io = EditorError::from(std::io::Error::other("disk"));
        assert_eq!(io.to_string(), "Error: disk");
        assert!(io.source().is_some());
        let multiple = EditorError::MultipleMatches {
            old_str: "x".into(),
            lines: vec![1, 2],
        };
        assert!(multiple.to_string().contains("(lines: 1, 2)"));
        assert!(multiple.source().is_none());
    }

    #[cfg(feature = "text-editor-fs")]
    #[test]
    fn view_ranges_normalize() {
        assert_eq!(fs::normalize_range(None), None);
        assert_eq!(fs::normalize_range(Some([0, -1])), Some([1, u64::MAX]));
        assert_eq!(fs::normalize_range(Some([3, 5])), Some([3, 5]));
    }

    #[tokio::test]
    #[cfg(all(feature = "client", feature = "text-editor-fs"))]
    #[ignore = "This test requires a real API key."]
    async fn live_text_editor_fixes_file_on_disk() {
        // The live counterpart to `examples/text_editor.rs`: plant a `primes.py`
        // with a syntax error (a `for` line missing its colon), give the model
        // the text editor tool, execute each `tool_use` locally through
        // `FsEditorBackend` (jailed to a tempdir), and assert the file on disk
        // is actually repaired. The editor is a Claude-4 tool, supported on
        // Haiku 4.5 (the cheapest model).
        use crate::{Client, Id, Prompt, prompt::message::Role};

        const BUGGY: &str = "\
def get_primes(limit):
    primes = []
    for num in range(2, limit + 1)
        if is_prime(num):
            primes.append(num)
    return primes
";

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();

        let dir = tempfile::tempdir().unwrap();
        tokio::fs::write(dir.path().join("primes.py"), BUGGY)
            .await
            .unwrap();
        let mut editor = FsEditorBackend::new(dir.path()).await.unwrap();

        let mut chat = Prompt::default()
            .model(Id::Haiku45)
            .add_tool(crate::tool::TextEditor::latest())
            .add_message((
                Role::User,
                "There's a syntax error in primes.py. Please fix it.",
            ))
            .unwrap();

        // Drive the tool loop exactly as the example does.
        let mut turns = 0;
        loop {
            let message = crate::utils::retry_transient(
                "live_text_editor_fixes_file_on_disk",
                || client.message(&chat),
            )
            .await
            .unwrap();
            turns += 1;
            assert!(turns <= 12, "runaway editor loop ({turns} turns)");
            let Some(call) = message.tool_use() else {
                break;
            };
            let call = call.clone();
            assert_eq!(call.name, "str_replace_based_edit_tool");
            chat.push_message(message).unwrap();
            let result = editor.call(call).await;
            chat.push_message(result).unwrap();
        }

        // The buggy `for` line must be gone, and a colon-terminated one present.
        let fixed =
            std::fs::read_to_string(dir.path().join("primes.py")).unwrap();
        assert!(
            !fixed.contains("for num in range(2, limit + 1)\n"),
            "the broken `for` line should be gone:\n{fixed}"
        );
        assert!(
            fixed.contains("for num in range(2, limit + 1):"),
            "the `for` line should end with a colon:\n{fixed}"
        );
    }
}
