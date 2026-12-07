//! Chat state the front ends share: chat order and flags, message history and older pages,
//! notification decisions, typing indicators, text cleaning and the demo backend. No terminal
//! or window types: the TUI and the window app draw it their own way.

pub mod chats;
pub mod demo;
pub mod history;
pub mod notify;
pub mod older;
pub mod reader;
pub mod state;
pub mod text;
pub mod typing;
