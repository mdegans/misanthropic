use serde::{Deserialize, Serialize};

use crate::view::View;

/// One server-sent event from the backend.
pub type Response = Result<Success, Error>;

/// What the backend has to say.
#[derive(Debug, Deserialize, Serialize, derive_more::Unwrap)]
#[serde(rename_all = "snake_case")]
// A `View` dwarfs the other variants, but one is sent per change, not in
// bulk, and boxing would ripple through every construction site.
#[allow(clippy::large_enum_variant)]
pub enum Success {
    /// The conversation as the browser should show it. Sent on connect and
    /// after every change; it replaces whatever the browser assembled from
    /// [`Success::Stream`] since the last one.
    View(View),
    /// A [`misanthropic::stream::Event`] of the turn in progress, forwarded
    /// from Anthropic.
    Stream(misanthropic::stream::Event),
    /// Something the person chatting should know: a turn that was dropped, a
    /// tool budget that ran out, a load that was refused.
    Notice(String),
}

/// What went wrong in the backend.
#[derive(
    Debug, Deserialize, Serialize, thiserror::Error, derive_more::Display,
)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    /// The request to Anthropic failed. The beat that sent it was undone.
    #[display("the request failed: {message}")]
    Request {
        /// Error message
        message: String,
    },
    /// The stream from Anthropic failed part way. The beat was undone.
    #[display("the stream failed: {message}")]
    Stream {
        /// Error message
        message: String,
    },
    /// The message could not be added to the conversation.
    #[display("the message could not be seated: {message}")]
    TurnOrder {
        /// Error message
        message: String,
    },
}
