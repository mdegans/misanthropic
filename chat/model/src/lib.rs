//! Wire types shared by the chat backend and its web frontend.
//!
//! The backend holds the conversation; the browser only ever sees a
//! [`view::View`] of it (the recap and what was said since) and the live
//! stream of the turn in progress.

pub mod response;
pub mod view;
