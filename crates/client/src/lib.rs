//! Chat state the front ends share: chat order and flags, message history and older pages,
//! notification decisions, typing indicators, text cleaning, the keymap and the demo backend.
//! Nothing is drawn here: the TUI and the window app draw it their own way. The keymap uses
//! crossterm's key types as plain data; the window app converts its key events to them.

pub mod chats;
pub mod demo;
pub mod history;
pub mod keymap;
pub mod notify;
pub mod older;
pub mod reader;
pub mod state;
pub mod text;
pub mod typing;
