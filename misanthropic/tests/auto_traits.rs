//! The auto traits of the main public types. They are part of the API, and
//! nothing in a type's declaration shows them: a private field can take `Send`
//! away from everyone who spawns a task with it. If one fails here, that is a
//! breaking change.
//!
//! What a type is *not* isn't pinned: `Response`, `Stream`, `ToolBox` and
//! `Chat` are not `Sync` today, and may become it.

use std::panic::{RefUnwindSafe, UnwindSafe};

use static_assertions::assert_impl_all;

/// Plain data, of which nothing is shared or running.
macro_rules! plain {
    ($($type:ty),* $(,)?) => {
        $(assert_impl_all!(
            $type: Send, Sync, Unpin, UnwindSafe, RefUnwindSafe
        );)*
    };
}

/// To share between tasks.
macro_rules! shared {
    ($($type:ty),* $(,)?) => {
        $(assert_impl_all!($type: Send, Sync, Unpin);)*
    };
}

/// To move from one task to another.
macro_rules! moved {
    ($($type:ty),* $(,)?) => {
        $(assert_impl_all!($type: Send, Unpin);)*
    };
}

mod always {
    use misanthropic::{
        ApiVersion, Beta, CachedPrompt, FileId, Id, Key, Model, ModelInfo,
        Page, Prompt, SkillId, Stream, Text, UserProfileId, WorkspaceId,
        client::{AnthropicError, Error},
        files::File,
        prompt::{
            TurnOrderError,
            message::{
                AssistantMessage, Block, Content, DocumentSource, Image,
                Message, SystemMessage, UserMessage,
            },
        },
        response::{self, Response, StopReason, Usage},
        skills::SkillInfo,
        sse,
        stream::{self, Delta, DeltaError, Event},
        tool::{self, CustomMethodDef, MethodDef, ToolBox},
    };

    use super::*;

    plain![
        Prompt,
        CachedPrompt,
        Message,
        UserMessage,
        AssistantMessage,
        SystemMessage,
        Content,
        Block,
        Text,
        Image,
        DocumentSource,
        response::Message,
        StopReason,
        Usage,
        Event,
        Delta,
        MethodDef,
        CustomMethodDef,
        tool::Choice,
        tool::Use,
        tool::Result,
        Key,
        Model,
        Id,
        ModelInfo,
        Page<ModelInfo>,
        Beta,
        ApiVersion,
        File,
        FileId,
        SkillInfo,
        SkillId,
        WorkspaceId,
        UserProfileId,
        AnthropicError,
        DeltaError,
        TurnOrderError,
        sse::Parser,
    ];
    shared![Error, stream::Error];
    moved![Response, Stream, ToolBox];
    assert_impl_all!(dyn tool::Tool: Send);
}

#[cfg(feature = "client")]
mod client {
    use misanthropic::{
        Client, Credential, Federation, Prompt, credential, federation,
        model::Query,
    };

    use super::*;

    shared![
        Client,
        Credential,
        credential::AccessToken,
        credential::Error,
        Federation,
        federation::IdentityToken,
    ];

    fn is_send<T: Send>(_: T) {}

    /// So that a request can be made in a spawned task. Compiled, not run.
    #[allow(dead_code)]
    fn requests_are_send(client: &Client, prompt: Prompt) {
        is_send(client.message(prompt.clone()));
        is_send(client.stream(prompt.clone()));
        is_send(client.count_tokens(prompt));
        is_send(client.models());
        is_send(client.models_page(Query::default()));
        is_send(client.files());
        is_send(client.download_file("file_1"));
        is_send(client.skills());
    }
}

#[cfg(feature = "batch")]
mod batch {
    use misanthropic::{
        BatchId, Client, Prompt,
        batch::{
            Batch, BatchResult, Error, Id, IdError, Meta, Pending, Prompts,
            Ready,
        },
    };

    use super::*;

    plain![
        BatchId,
        Id,
        IdError,
        Meta,
        BatchResult,
        Prompts<Prompt>,
        Pending<Prompt>,
        Ready<Prompt>,
        Batch<Prompt>,
    ];
    shared![Error<Prompt>];

    fn is_send<T: Send>(_: T) {}

    /// As [`super::client`]'s.
    #[allow(dead_code)]
    fn requests_are_send(client: &Client, pending: Pending<Prompt>) {
        is_send(client.batch([Prompt::default()]));
        is_send(client.batch_meta(&pending));
        is_send(client.batch_results(&pending));
        is_send(client.batch_cancel(&pending));
        is_send(client.batch_delete(&pending));
        is_send(client.batch_poll(pending));
        is_send(client.batches());
    }
}

#[cfg(feature = "chat")]
mod chat {
    use misanthropic::chat::{Error, Parts, Stop};

    use super::*;

    shared![Stop, Error<()>];
    moved![Parts<()>];
}

#[cfg(all(feature = "chat", feature = "client"))]
moved![misanthropic::Chat<(), misanthropic::Client>];

#[cfg(feature = "mock")]
shared![misanthropic::MockTransport];

#[cfg(feature = "markdown")]
plain![
    misanthropic::markdown::Markdown,
    misanthropic::markdown::Options,
    misanthropic::markdown::Error,
];

#[cfg(feature = "html")]
plain![misanthropic::html::Html];

#[cfg(feature = "dioxus")]
plain![misanthropic::dioxus::Options];

#[cfg(feature = "bash")]
mod bash {
    use misanthropic::tool::bash::{
        BashError, Command, ExecResult, Outcome, Ready, Reply,
    };

    use super::*;

    plain![Command, ExecResult, Ready, Outcome, Reply];
    shared![BashError];
}

#[cfg(feature = "bash-container")]
shared![misanthropic::tool::bash::DockerSandbox];

#[cfg(feature = "memory-fs")]
shared![misanthropic::tool::memory::FsMemoryBackend];

#[cfg(feature = "text-editor-fs")]
shared![misanthropic::tool::text_editor::FsEditorBackend];
