//! Tool *callbacks*: a [`Tool`] pushes free-standing [`Content`] into the
//! conversation through a [`Mailbox`], and the driver drains the pushes via
//! [`Notifications`].
//!
//! Tool use is a *pair* — a [`Use`](crate::tool::Use) answered by one
//! [`Result`](crate::tool::Result) in the next message. A [`Notification`] is
//! the *other* shape: a beat a tool emits on its own schedule (a backgrounded
//! job reporting in, a periodic reminder), seated by the driver as a [`Message`]
//! at whichever [`Role`] the model supports. One that reports the outcome of an
//! earlier call [names it](Notification::completes).
//!
//! A [`Mailbox`] *owns* a channel: a [`Tool`] sends through it and the owner
//! takes the consumer end once via [`subscribe`](Mailbox::subscribe). Clones and
//! [`derive`](Mailbox::derive)d children are **send-only** (an `mpsc` has one
//! receiver). A standalone tool holds its own mailbox and exposes the receiver
//! through [`Tool::subscribe`](crate::tool::Tool::subscribe); a
//! [`ToolBox`](crate::tool::ToolBox) hands each of its tools a derived,
//! send-only mailbox and owns the single aggregate receiver itself.
//!
//! [`Message`]: crate::prompt::message::Message

use std::{borrow::Cow, collections::VecDeque, sync::Arc};

use futures::{StreamExt, channel::mpsc, stream::FusedStream};

use crate::prompt::message::{Content, Role};

/// A free-standing push into the conversation, outside the
/// [`Use`](crate::tool::Use)/[`Result`](crate::tool::Result) pairing.
///
/// The [`source`](Self::source) is stamped by the emitting [`Mailbox`], so a
/// tool cannot impersonate another — routing may trust it. [`preferred_roles`]
/// is a *preference*: the driver picks the first the current model supports (see
/// [`Prompt::resolve_role`](crate::Prompt::resolve_role)).
///
/// [`preferred_roles`]: Self::preferred_roles
#[derive(Debug, Clone)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Notification {
    /// Authoritative origin, stamped by the [`Mailbox`]. A nested
    /// [`ToolBox`](crate::tool::ToolBox) composes it as `parent/child/leaf`.
    pub source: Arc<str>,
    /// The pushed content.
    pub content: Content,
    /// Roles the tool would like this seated as, best first. The driver resolves
    /// it against the model; an empty list defers entirely to the driver.
    pub preferred_roles: Vec<Role>,
    /// The [`Use::id`](crate::tool::Use::id) of the call whose background work
    /// this completes, or [`None`] for a push no call started (a reminder, a
    /// tool that is only subscribed to).
    ///
    /// On a model with [async tools], a driver that answered that call with
    /// [`Result::running`](crate::tool::Result::running) may use this to seat
    /// the push as the call's late result. [`Chat`] doesn't: it seats every
    /// push as a message.
    ///
    /// [async tools]: crate::model::Capabilities::async_tools
    /// [`Chat`]: <https://docs.rs/misanthropic/latest/misanthropic/chat/struct.Chat.html>
    pub completes: Option<Cow<'static, str>>,
}

/// A [`Mailbox`] makes them; these are for a driver's tests.
impl Notification {
    /// A push from `source` that [completes](Self::completes) no call.
    pub fn new(
        source: impl Into<Arc<str>>,
        content: impl Into<Content>,
        preferred_roles: impl Into<Vec<Role>>,
    ) -> Self {
        Self {
            source: source.into(),
            content: content.into(),
            preferred_roles: preferred_roles.into(),
            completes: None,
        }
    }

    /// Set the id of the call this [completes](Self::completes).
    pub fn completes(mut self, call: impl Into<Cow<'static, str>>) -> Self {
        self.completes = Some(call.into());
        self
    }
}

/// [`Mailbox::send`] failed because every [`Notifications`] consumer has been
/// dropped. Carries the un-sent [`Notification`] back so the caller may retry or
/// discard.
#[derive(Debug)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
pub struct MailboxClosed(pub Notification);

impl std::fmt::Display for MailboxClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("notification channel closed (no subscriber)")
    }
}

impl std::error::Error for MailboxClosed {}

/// An outbox owning a [`Notification`] channel. A [`Tool`](crate::tool::Tool)
/// [`send`](Self::send)s through it (sync — callable from a spawned task, an SSE
/// follower, or inside [`call`](crate::tool::Tool::call)), and the owner takes
/// the consumer end once via [`subscribe`](Self::subscribe).
///
/// [`Clone`] and `derive` produce **send-only** handles: an
/// `mpsc` has exactly one receiver, so only the original owner can subscribe.
pub struct Mailbox {
    source: Arc<str>,
    tx: mpsc::UnboundedSender<Notification>,
    /// The consumer end, until [`subscribe`](Self::subscribe) takes it. `None`
    /// on a send-only handle (a clone or a `derive`d child).
    rx: Option<mpsc::UnboundedReceiver<Notification>>,
}

impl Clone for Mailbox {
    /// A **send-only** clone — the receiver is not shared (an `mpsc` has exactly
    /// one). [`subscribe`](Self::subscribe) first if you also need the consumer
    /// end, then clone for a task that only pushes.
    fn clone(&self) -> Self {
        Self {
            source: Arc::clone(&self.source),
            tx: self.tx.clone(),
            rx: None,
        }
    }
}

impl Mailbox {
    /// Create a fresh mailbox owning a new channel, stamping `source`. The owner
    /// takes the consumer end once via [`subscribe`](Self::subscribe); clones and
    /// `derive`d children are send-only.
    pub fn new(source: impl Into<Arc<str>>) -> Self {
        let (tx, rx) = mpsc::unbounded();
        Self {
            source: source.into(),
            tx,
            rx: Some(rx),
        }
    }

    /// The authoritative source string this mailbox stamps onto every
    /// [`Notification`].
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Push a [`Notification`], stamping the [`source`](Self::source). Errors
    /// only if the consumer has dropped — see [`MailboxClosed`]. Until one
    /// [subscribes](Self::subscribe), pushes queue without a limit.
    ///
    /// `completes` is the id of the call whose background work this reports,
    /// or [`None`] if no call started it: see [`Notification::completes`]. A
    /// `#[method]` gets its call's id from a `#[call_id]` parameter, and
    /// [`Tool::call`](crate::tool::Tool::call) from its [`Use`].
    ///
    /// [`Use`]: crate::tool::Use
    pub fn send(
        &self,
        content: impl Into<Content>,
        preferred_roles: impl Into<Vec<Role>>,
        completes: Option<Cow<'static, str>>,
    ) -> Result<(), MailboxClosed> {
        let note = Notification {
            completes,
            ..Notification::new(self.source.clone(), content, preferred_roles)
        };
        self.tx
            .unbounded_send(note)
            .map_err(|e| MailboxClosed(e.into_inner()))
    }

    /// Take the consumer end of this mailbox's channel, **once**. `None` if it
    /// has already been taken, or this is a send-only handle (a clone or a
    /// `derive`d child).
    ///
    /// Not generally called directly: a driver gets [`Notifications`] from a
    /// tool via [`Tool::subscribe`](crate::tool::Tool::subscribe), which
    /// delegates here.
    pub fn subscribe(&mut self) -> Option<Notifications> {
        self.rx.take().map(Notifications::new)
    }

    /// A send-only child handle on the same channel, re-stamped with `source` —
    /// for a [`ToolBox`](crate::tool::ToolBox) to give each tool a mailbox whose
    /// source composes under the box's path.
    pub(crate) fn derive(&self, source: impl Into<Arc<str>>) -> Self {
        Self {
            source: source.into(),
            tx: self.tx.clone(),
            rx: None,
        }
    }
}

/// The single consumer end of a [`Mailbox`], handed out once by
/// [`subscribe`](Mailbox::subscribe) (usually via
/// [`Tool::subscribe`](crate::tool::Tool::subscribe)). Drain it with
/// [`recv`](Self::recv) (await), [`try_recv`](Self::try_recv) (non-blocking), or
/// as a [`Stream`](futures::Stream); all are cancel-safe under `select!`.
pub struct Notifications {
    /// Pushes a driver handed back unseated, delivered before the channel's.
    returned: VecDeque<Notification>,
    rx: mpsc::UnboundedReceiver<Notification>,
}

impl Notifications {
    pub(crate) fn new(rx: mpsc::UnboundedReceiver<Notification>) -> Self {
        Self {
            returned: VecDeque::new(),
            rx,
        }
    }

    /// Await the next push. `None` once every [`Mailbox`] sender has dropped
    /// (a [`ToolBox`](crate::tool::ToolBox) drops its own in
    /// [`teardown_tools`](crate::tool::ToolBox::teardown_tools)).
    pub async fn recv(&mut self) -> Option<Notification> {
        match self.returned.pop_front() {
            Some(note) => Some(note),
            None => self.rx.next().await,
        }
    }

    /// The next already-queued push without blocking, or why there isn't one
    /// ([`Empty`](TryRecvError::Empty) vs [`Closed`](TryRecvError::Closed)).
    pub fn try_recv(&mut self) -> Result<Notification, TryRecvError> {
        match self.returned.pop_front() {
            Some(note) => Ok(note),
            None => self.rx.try_recv().map_err(Into::into),
        }
    }

    /// Hand back a push the driver took but couldn't seat, to come next.
    #[cfg(any(feature = "chat", test))]
    pub(crate) fn put_back(&mut self, note: Notification) {
        self.returned.push_front(note);
    }
}

/// Why [`Notifications::try_recv`] had nothing to return.
#[derive(thiserror::Error, Debug)]
pub enum TryRecvError {
    /// No push queued, but the channel is still open.
    #[error("no notifications ready")]
    Empty,
    /// Every sender has dropped; no further pushes will arrive.
    #[error("notifications channel closed")]
    Closed,
}

impl From<mpsc::TryRecvError> for TryRecvError {
    fn from(value: mpsc::TryRecvError) -> Self {
        match value {
            mpsc::TryRecvError::Empty => Self::Empty,
            mpsc::TryRecvError::Closed => Self::Closed,
        }
    }
}

impl futures::Stream for Notifications {
    type Item = Notification;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        match self.returned.pop_front() {
            Some(note) => std::task::Poll::Ready(Some(note)),
            None => self.rx.poll_next_unpin(cx),
        }
    }
}

impl FusedStream for Notifications {
    fn is_terminated(&self) -> bool {
        self.returned.is_empty() && self.rx.is_terminated()
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;

    use super::*;

    #[tokio::test]
    async fn notes_arrive_by_recv_and_stream() {
        let mut mailbox = Mailbox::new("tool");
        let mut notes = mailbox.subscribe().unwrap();
        assert!(mailbox.subscribe().is_none(), "one consumer end");

        // Clones share the channel but never the consumer end.
        let mut clone = mailbox.clone();
        assert!(clone.subscribe().is_none());
        assert_eq!(clone.source(), "tool");

        mailbox.send("one", [Role::User], None).unwrap();
        clone.send("two", [], Some("toolu_1".into())).unwrap();
        let one = notes.recv().await.unwrap();
        assert_eq!(one.content.to_string(), "one");
        assert_eq!(one.completes, None);
        let two = notes.next().await.unwrap();
        assert!(two.preferred_roles.is_empty());
        assert_eq!(two.completes.as_deref(), Some("toolu_1"));
        assert!(matches!(notes.try_recv(), Err(TryRecvError::Empty)));

        drop((mailbox, clone));
        assert!(notes.recv().await.is_none());
        assert!(notes.is_terminated());
        assert!(matches!(notes.try_recv(), Err(TryRecvError::Closed)));
    }

    /// A driver's test makes the same note the mailbox does.
    #[test]
    fn a_note_can_be_built() {
        let mut mailbox = Mailbox::new("bash");
        let mut notes = mailbox.subscribe().unwrap();
        mailbox
            .send("done", [Role::User], Some("toolu_1".into()))
            .unwrap();
        assert_eq!(
            notes.try_recv().unwrap(),
            Notification::new("bash", "done", [Role::User])
                .completes("toolu_1")
        );
    }

    #[test]
    fn send_without_a_subscriber_hands_the_note_back() {
        let mut mailbox = Mailbox::new("tool");
        drop(mailbox.subscribe());

        let MailboxClosed(note) = mailbox.send("lost", [], None).unwrap_err();
        assert_eq!(note.content.to_string(), "lost");
        assert_eq!(
            MailboxClosed(note).to_string(),
            "notification channel closed (no subscriber)"
        );
    }
}
