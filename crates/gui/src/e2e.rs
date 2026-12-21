//! The whole client on the demo backends, in a window with no screen: sign in, move through
//! the chat list, the message box and a selection with the terminal's keys, open a chat,
//! read it only once the window has focus, send a message, then reply to it, react (and take
//! the reaction back), edit and delete it (after the question), open and close the settings, and
//! use the quick switcher. Then pictures and files: a picture loads and shows as a thumbnail,
//! a failed one and an executable say so, files dropped on the window become cards (a folder
//! says it cannot go), Enter sends the good one after the OneDrive question, with its upload progress, and the message's
//! "more" menu copies its text. Last, a group: the members panel, an `@` pick that is sent as a
//! mention, a `:sm` pick, the emoji button, and Ctrl+F finding a word in a chat of the other
//! network that was never opened, which the jump then reads from the store and selects. Last,
//! the Teams page's Live updates: save a relay URL, make the secrets (fake ones, shown once, one
//! copied), Done drops them, Check shows its lines, new secrets ask first, and Restart now goes
//! as far as the demo goes. Last, a voice note on WhatsApp: the microphone button, a note
//! recorded from the demo's tone, Enter sends it, it plays, and a second one is cancelled with
//! Esc. The timers are real, so this takes a few seconds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chatcli_core::model::{MessageState, Network};
use chatcli_launch::Session;
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model, Timer, TimerMode};

use crate::app::GuiApp;
use crate::clip::{Clipboard, Rgba};
use crate::driver::Shell;
use crate::prefs::Page;
use crate::ui::{FileCard, MainWindow, MsgRow, Theme};
use crate::winstate::Drag;

const CHAT: &str = "demo-teams-0";
/// The demo's group chat on Teams, and the first chat of its WhatsApp (never opened here).
const GROUP: &str = "demo-teams-1";
const WA_CHAT: &str = "demo-whatsapp-0";
const TADA: &str = "\u{1F389}";
/// The relay URL the setup steps save. Nothing is made at it: the demo's relay is a fake.
const RELAY_URL: &str = "https://relay.example.dev";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    SignIn,
    WaitChats,
    // The terminal's keys: the list, the box, a selection and back, with no chat read.
    KeysDown,
    KeysBox,
    KeysHistory,
    KeysBack,
    KeysBackAgain,
    KeysClose,
    WaitHistory,
    Unfocused,
    WaitRead,
    WaitPending,
    WaitSent,
    // Reply.
    Selected,
    ReplyBar,
    WaitReply,
    // React.
    PickerOpen,
    WaitReact,
    WaitUnreact,
    // Edit.
    EditBar,
    WaitEdit,
    // Delete.
    Asked,
    WaitDelete,
    // Settings and the switcher.
    Settings,
    Back,
    SwitcherOpen,
    SwitcherFound,
    SwitcherPicked,
    SwitcherEsc,
    // Pictures and files.
    PicOpen,
    PicIdle,
    Blocked,
    Expired,
    ExpiredWait,
    Hovering,
    DroppedFile,
    DroppedFolder,
    Refused,
    Removed,
    Question,
    Uploading,
    Uploaded,
    MenuOpen,
    Done,
    // A group: members, @, :, the emoji button.
    GroupOpen,
    MembersShown,
    MentionList,
    MentionPicked,
    MentionSent,
    EmojiList,
    EmojiPicked,
    EmojiButton,
    // Ctrl+F and the jump.
    FindOpen,
    FindResults,
    FindJumped,
    FindSettled,
    // The relay setup on the Teams page.
    RelayOpen,
    RelaySaved,
    RelayMade,
    RelayCopied,
    RelayDropped,
    RelayChecked,
    RelayAsked,
    RelayRotated,
    RelayYes,
    RelayRestarted,
    // A voice note.
    VoiceChat,
    VoiceReady,
    VoiceRecording,
    VoiceSent,
    VoicePlaying,
    VoiceCancel,
    VoiceCancelled,
    // Stickers: one received, `:L` in the box, Enter, and the picker's Stickers tab.
    StickerBox,
    StickerList,
    StickerSent,
    StickerPicker,
    StickerTab,
    /// The loop was asked to end; the timer may still fire once more.
    Finished,
}

/// A clipboard that keeps what is copied to it and counts how often it is read, so the run never
/// touches the real one.
struct FakeClipboard(Rc<RefCell<Vec<String>>>, Rc<Cell<u32>>);

impl Clipboard for FakeClipboard {
    fn text(&mut self) -> Option<String> {
        self.1.set(self.1.get() + 1);
        None
    }

    fn image(&mut self) -> Option<Rgba> {
        self.1.set(self.1.get() + 1);
        None
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.0.borrow_mut().push(text.to_string());
        Ok(())
    }
}

/// The file card `name` of the message that has one, with the message id.
fn file_of(win: &MainWindow, name: &str) -> Option<(String, FileCard)> {
    win.get_messages()
        .iter()
        .filter(|r| r.kind == "msg")
        .find_map(|r| {
            r.files
                .iter()
                .find(|f| f.name == name)
                .map(|f| (r.id.to_string(), f))
        })
}

fn key(win: &MainWindow, key: Key) {
    win.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    win.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}

/// A character typed with Ctrl held.
fn ctrl_text(win: &MainWindow, text: &str) {
    win.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    type_text(win, text);
    win.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
}

/// Presses and releases keys: one per character.
fn type_text(win: &MainWindow, text: &str) {
    for c in text.chars() {
        let t: slint::SharedString = c.into();
        win.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        win.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// Ctrl and a letter, as the keyboard sends them.
fn ctrl(win: &MainWindow, letter: &str) {
    win.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    type_text(win, letter);
    win.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
}

/// Unread messages in the chat the steps read. The demo also drops a message of its own into it
/// some seconds after the sign-in, so while a step waits the count can rise from 2 to 3; only a
/// drop below 2 is a read.
fn unread(shell: &Shell) -> u32 {
    let app = shell.app();
    app.ns(Network::Teams)
        .data
        .chats
        .iter()
        .find(|c| c.id == CHAT)
        .map_or(u32::MAX, |c| c.unread)
}

/// The last message of yours (the demo also sends a message of its own some seconds after the
/// sign-in, so the last row is not always yours).
fn my_last(win: &MainWindow) -> Option<MsgRow> {
    win.get_messages()
        .iter()
        .filter(|r| r.kind == "msg" && r.mine)
        .last()
}

/// One key press towards having message `mine` selected. True once it is. The demo's own
/// message can arrive after yours, so the newest message is not always the one wanted.
fn steer(win: &MainWindow, mine: &str) -> bool {
    let sel = win.get_selected();
    if sel.as_str() == mine {
        return true;
    }
    let ids: Vec<String> = win
        .get_messages()
        .iter()
        .filter(|r| r.kind == "msg")
        .map(|r| r.id.to_string())
        .collect();
    let at = |id: &str| ids.iter().position(|i| i == id);
    if sel.is_empty() || at(sel.as_str()) > at(mine) {
        key(win, Key::UpArrow);
    } else {
        key(win, Key::DownArrow);
    }
    false
}

fn row_of(win: &MainWindow, id: &str) -> Option<MsgRow> {
    win.get_messages()
        .iter()
        .find(|r| r.kind == "msg" && r.id == id)
}

#[test]
fn the_demo_signs_in_reads_only_when_focused_sends_acts_on_messages_and_switches() {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let _in_runtime = rt.enter();
    let session = Session::demo(false).expect("the demo starts");
    let Session {
        ctx,
        events,
        commands,
        stop,
    } = session;

    let window = MainWindow::new().expect("a window");
    let shell = Shell::new(
        &window,
        GuiApp::from_ctx(&ctx, chatcli_core::model::now_ms()),
        commands,
    );
    let copied: Rc<RefCell<Vec<String>>> = Rc::default();
    let reads: Rc<Cell<u32>> = Rc::default();
    shell.set_clipboard(Box::new(FakeClipboard(copied.clone(), reads.clone())));
    shell.start(&window, events);
    window.show().expect("shown");
    // Files for the drop steps, in a folder of their own.
    let files = std::env::temp_dir().join(format!("chatcli-gui-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&files);
    std::fs::create_dir_all(files.join("folder")).expect("a temp folder");
    std::fs::write(files.join("hello.txt"), b"hello from the e2e run").expect("a temp file");

    let failures: Rc<RefCell<Vec<String>>> = Rc::default();
    let phase = Rc::new(Cell::new(Phase::SignIn));
    let since = Rc::new(Cell::new(Instant::now()));
    let began = Instant::now();
    // The message id the current step works on, kept between phases.
    let mine: Rc<RefCell<String>> = Rc::default();
    let timer = Timer::default();
    {
        let (shell, window, failures, phase, since, mine, copied, reads, files) = (
            shell.clone(),
            window.as_weak(),
            failures.clone(),
            phase.clone(),
            since.clone(),
            mine.clone(),
            copied.clone(),
            reads.clone(),
            files.clone(),
        );
        timer.start(TimerMode::Repeated, Duration::from_millis(25), move || {
            let Some(win) = window.upgrade() else { return };
            let go = |p: Phase| {
                phase.set(p);
                since.set(Instant::now());
            };
            let fail = |text: String| {
                failures.borrow_mut().push(text);
                let _ = slint::quit_event_loop();
            };
            let rows = || win.get_messages().iter().collect::<Vec<_>>();
            let chat_at = |i: usize| {
                shell
                    .app()
                    .ns(Network::Teams)
                    .data
                    .chats
                    .get(i)
                    .map(|c| c.id.clone())
            };
            // A step that needs the screen to settle first.
            let waited = |ms: u64| since.get().elapsed() >= Duration::from_millis(ms);
            let timed_out = |s: u64| since.get().elapsed() > Duration::from_secs(s);
            if began.elapsed() > Duration::from_secs(120) {
                fail(format!("stuck in {:?}", phase.get()));
                return;
            }
            match phase.get() {
                Phase::SignIn => {
                    if win.get_screen() != "signin" && shell.app().screen() != "signin" {
                        return;
                    }
                    // Enter on the sign-in screen is the Sign in button.
                    key(&win, Key::Return);
                    go(Phase::WaitChats);
                }
                Phase::WaitChats => {
                    if shell.app().ns(Network::Teams).data.chats.is_empty() {
                        return;
                    }
                    if win.get_chats().row_count() < 8 {
                        return fail("the list did not show the chats".into());
                    }
                    if unread(&shell) != 2 {
                        return fail(format!(
                            "the chat starts with 2 unread, not {}",
                            unread(&shell)
                        ));
                    }
                    // The Unread chip narrows the list, and All brings every chat back.
                    let all = win.get_chats().row_count();
                    win.invoke_filter_picked("unread".into());
                    if win.get_list_filter() != "unread" || win.get_chats().row_count() >= all {
                        return fail("the Unread chip did not narrow the list".into());
                    }
                    win.invoke_filter_picked("all".into());
                    if win.get_list_filter() != "all" || win.get_chats().row_count() != all {
                        return fail("the All chip did not bring the list back".into());
                    }
                    // The list holds the keys from the start: j j shows the second chat.
                    if !win.get_list_keys() {
                        return fail("the list does not hold the keys at the start".into());
                    }
                    type_text(&win, "jj");
                    go(Phase::KeysDown);
                }
                Phase::KeysDown => {
                    if !waited(100) {
                        return;
                    }
                    if shell.app().ns(Network::Teams).open != chat_at(1) {
                        return fail("j j did not show the second chat".into());
                    }
                    if !win.get_list_keys() {
                        return fail("moving in the list gave the keys away".into());
                    }
                    type_text(&win, "i");
                    go(Phase::KeysBox);
                }
                Phase::KeysBox => {
                    if !waited(100) {
                        return;
                    }
                    if win.get_list_keys() {
                        return fail("i left the keys on the list".into());
                    }
                    type_text(&win, "hey");
                    if win.get_draft() != "hey" {
                        return fail(format!("typing after i: {:?}", win.get_draft()));
                    }
                    for _ in 0..3 {
                        key(&win, Key::Backspace);
                    }
                    go(Phase::KeysHistory);
                }
                Phase::KeysHistory => {
                    let held = shell
                        .app()
                        .ns(Network::Teams)
                        .data
                        .messages
                        .get(&chat_at(1).unwrap_or_default())
                        .map_or(0, Vec::len);
                    if held == 0 {
                        return;
                    }
                    if !win.get_draft().is_empty() {
                        return fail("Backspace did not empty the box".into());
                    }
                    key(&win, Key::Escape);
                    go(Phase::KeysBack);
                }
                Phase::KeysBack => {
                    if !waited(100) {
                        return;
                    }
                    if win.get_selected().is_empty() {
                        return fail("Esc in the box did not select the newest message".into());
                    }
                    key(&win, Key::Escape);
                    go(Phase::KeysBackAgain);
                }
                Phase::KeysBackAgain => {
                    if !waited(100) {
                        return;
                    }
                    if !win.get_selected().is_empty() || !win.get_list_keys() {
                        return fail("Esc in a selection did not go back to the list".into());
                    }
                    type_text(&win, "k");
                    if shell.app().ns(Network::Teams).open != chat_at(0) {
                        return fail("k in the list did not show the first chat".into());
                    }
                    // Esc in the list closes the chat: the steps below open theirs afresh.
                    key(&win, Key::Escape);
                    go(Phase::KeysClose);
                }
                Phase::KeysClose => {
                    if !waited(100) {
                        return;
                    }
                    if shell.app().ns(Network::Teams).open.is_some() || win.get_screen() != "empty"
                    {
                        return fail("Esc in the list did not close the chat".into());
                    }
                    if unread(&shell) < 2 {
                        return fail("the keys read a chat in an unfocused window".into());
                    }
                    shell.pick_chat(CHAT);
                    go(Phase::WaitHistory);
                }
                Phase::WaitHistory => {
                    let held = shell
                        .app()
                        .ns(Network::Teams)
                        .data
                        .messages
                        .get(CHAT)
                        .map_or(0, Vec::len);
                    if held < 8 {
                        return;
                    }
                    if win.get_screen() != "chat" {
                        return fail(format!("screen is {}", win.get_screen()));
                    }
                    if !rows().iter().any(|r| r.kind == "new") {
                        return fail("no NEW line before the first unread message".into());
                    }
                    if unread(&shell) < 2 {
                        return fail("an unfocused window read the chat".into());
                    }
                    go(Phase::Unfocused);
                }
                Phase::Unfocused => {
                    // Well past the 2 s read timer: still unread, nothing is armed.
                    if !waited(2_600) {
                        return;
                    }
                    if unread(&shell) < 2 {
                        return fail("the chat was read while the window had no focus".into());
                    }
                    shell.set_focus(true);
                    go(Phase::WaitRead);
                }
                Phase::WaitRead => {
                    if unread(&shell) == 0 {
                        if !waited(1_800) {
                            return fail("read before the two seconds were up".into());
                        }
                        // Ctrl+V reads the clipboard here, on the window's thread, before the box
                        // pastes: a worker reading it while the box pasted crashed the process.
                        let before = reads.get();
                        win.invoke_paste_requested();
                        if reads.get() == before {
                            return fail(
                                "Ctrl+V did not read the clipboard on the window's thread".into(),
                            );
                        }
                        win.invoke_send("hello e2e".into());
                        go(Phase::WaitPending);
                    } else if timed_out(5) {
                        fail("focusing the window did not read the chat".into());
                    }
                }
                Phase::WaitPending => {
                    // Your newest row: the demo's own message can land after the send.
                    match my_last(&win) {
                        Some(r) if r.state == "pending" => go(Phase::WaitSent),
                        other => fail(format!(
                            "the sent message is not pending: {:?}",
                            other.map(|r| (r.sender, r.state))
                        )),
                    }
                    if !win.get_draft().is_empty() {
                        fail("the message box kept its text after Enter".into());
                    }
                }
                Phase::WaitSent => {
                    let last = my_last(&win);
                    if let Some(r) = last.filter(|r| r.state.is_empty()) {
                        *mine.borrow_mut() = r.id.to_string();
                        // Up in the empty box selects the newest message.
                        key(&win, Key::UpArrow);
                        go(Phase::Selected);
                    } else if timed_out(4) {
                        fail("the send was never confirmed".into());
                    }
                }
                Phase::Selected => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_selected().is_empty() {
                        return fail("Up did not select a message".into());
                    }
                    let id = mine.borrow().clone();
                    if !steer(&win, &id) {
                        since.set(Instant::now());
                        return;
                    }
                    let Some(last) = row_of(&win, &id).filter(|r| r.selected) else {
                        return fail("the selected message is not marked".into());
                    };
                    if !(last.can_reply && last.can_react && last.can_edit && last.can_delete) {
                        return fail("the demo allows every action on your own message".into());
                    }
                    // R replies.
                    type_text(&win, "r");
                    go(Phase::ReplyBar);
                }
                Phase::ReplyBar => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_target() != "reply" || !win.get_selected().is_empty() {
                        return fail(format!(
                            "R did not start a reply: {:?} {:?}",
                            win.get_target(),
                            win.get_selected()
                        ));
                    }
                    win.invoke_send("an answer".into());
                    go(Phase::WaitReply);
                }
                Phase::WaitReply => {
                    let reply = win
                        .get_messages()
                        .iter()
                        .find(|r| r.mine && r.state.is_empty() && r.reply_text == "hello e2e");
                    if let Some(r) = reply {
                        if !win.get_target().is_empty() {
                            return fail("the reply stayed after it was sent".into());
                        }
                        *mine.borrow_mut() = r.id.to_string();
                        go(Phase::PickerOpen);
                    } else if timed_out(4) {
                        fail(format!(
                            "the reply never came back quoting the message: {:?}",
                            my_last(&win).map(|r| (r.state, r.reply_sender, r.reply_text))
                        ));
                    }
                }
                Phase::PickerOpen => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_picker_open() && !steer(&win, mine.borrow().as_str()) {
                        since.set(Instant::now());
                        return;
                    }
                    // E opens the picker; typing searches; Enter reacts with the first hit.
                    if !win.get_picker_open() {
                        type_text(&win, "e");
                        return;
                    }
                    if win.get_picker_recent().row_count() + win.get_picker_rest().row_count() == 0
                    {
                        return fail("the picker shows no emoji".into());
                    }
                    type_text(&win, "tada");
                    key(&win, Key::Return);
                    go(Phase::WaitReact);
                }
                Phase::WaitReact => {
                    let last = row_of(&win, mine.borrow().as_str());
                    if last.as_ref().is_some_and(|r| {
                        r.reactions.row_count() == 1
                            && r.reactions
                                .row_data(0)
                                .is_some_and(|x| x.mine && x.emoji == TADA)
                    }) {
                        if win.get_picker_open() {
                            return fail("the picker stayed open after choosing".into());
                        }
                        // A click on the chip takes it back.
                        win.invoke_message_react(mine.borrow().as_str().into(), TADA.into());
                        go(Phase::WaitUnreact);
                    } else if timed_out(4) {
                        fail(format!(
                            "the reaction never showed: {:?}",
                            last.map(|r| r.reactions.row_count())
                        ));
                    }
                }
                Phase::WaitUnreact => {
                    if row_of(&win, mine.borrow().as_str())
                        .is_some_and(|r| r.reactions.row_count() == 0)
                    {
                        go(Phase::EditBar);
                    } else if timed_out(4) {
                        fail("clicking your reaction did not take it back".into());
                    }
                }
                Phase::EditBar => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_target() != "edit" {
                        // C edits the selected message.
                        if steer(&win, mine.borrow().as_str()) {
                            type_text(&win, "c");
                        }
                        since.set(Instant::now());
                        return;
                    }
                    if win.get_draft() != "an answer" {
                        return fail(format!("the edit box holds {:?}", win.get_draft()));
                    }
                    win.invoke_send("an answer, edited".into());
                    go(Phase::WaitEdit);
                }
                Phase::WaitEdit => {
                    if row_of(&win, mine.borrow().as_str()).is_some_and(|r| r.edited) {
                        if !win.get_target().is_empty() || !win.get_draft().is_empty() {
                            return fail("the edit left text or a bar behind".into());
                        }
                        go(Phase::Asked);
                    } else if timed_out(4) {
                        fail("the edit never showed".into());
                    }
                }
                Phase::Asked => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_prompt_open() {
                        // X asks first.
                        if steer(&win, mine.borrow().as_str()) {
                            type_text(&win, "x");
                        }
                        since.set(Instant::now());
                        return;
                    }
                    if win.get_prompt_title() != "Delete for everyone?" {
                        return fail(format!("the question says {:?}", win.get_prompt_title()));
                    }
                    let deleted = |shell: &Shell| {
                        shell
                            .app()
                            .ns(Network::Teams)
                            .data
                            .messages
                            .get(CHAT)
                            .is_some_and(|l| l.iter().any(|m| m.state == MessageState::Deleted))
                    };
                    if deleted(&shell) {
                        return fail("the message went before the question was answered".into());
                    }
                    key(&win, Key::Return);
                    go(Phase::WaitDelete);
                }
                Phase::WaitDelete => {
                    let gone = shell
                        .app()
                        .ns(Network::Teams)
                        .data
                        .messages
                        .get(CHAT)
                        .is_some_and(|l| l.iter().any(|m| m.state == MessageState::Deleted));
                    if gone {
                        if win.get_prompt_open() {
                            return fail("the question stayed after Enter".into());
                        }
                        // Settings: F2 opens them, the conversation is no longer on screen, Esc
                        // brings it back.
                        key(&win, Key::F2);
                        go(Phase::Settings);
                    } else if timed_out(4) {
                        fail("the delete never happened".into());
                    }
                }
                Phase::Settings => {
                    if !waited(300) {
                        return;
                    }
                    if !win.get_settings_open() || shell.app().visible(Network::Teams) {
                        return fail("F2 did not open the settings".into());
                    }
                    // Motion off (the demo's own copy of the settings) ends every animation.
                    win.invoke_pref_changed("gui.motion".into(), "Off".into());
                    key(&win, Key::Escape);
                    go(Phase::Back);
                }
                Phase::Back => {
                    if !waited(300) {
                        return;
                    }
                    if win.get_settings_open() || !shell.app().visible(Network::Teams) {
                        return fail("Esc did not close the settings".into());
                    }
                    let theme = win.global::<Theme>();
                    if (theme.get_fast(), theme.get_normal()) != (0, 0) {
                        return fail("motion off left an animation running".into());
                    }
                    // On again for the rest of the run: the same durations as the real window.
                    win.invoke_pref_changed("gui.motion".into(), "On".into());
                    if (theme.get_fast(), theme.get_normal()) != (100, 150) {
                        return fail("motion on did not bring the durations back".into());
                    }
                    // Colours: nothing chosen draws what the window always had, a new accent
                    // applies at once without a restart, and the old one comes back.
                    let was = if theme.get_dark() {
                        0x8b93ff
                    } else {
                        0x4c56d4_u32
                    };
                    let was =
                        slint::Color::from_rgb_u8((was >> 16) as u8, (was >> 8) as u8, was as u8);
                    if theme.get_accent() != was || theme.get_back().set || theme.get_own_ink().set
                    {
                        return fail("the default colours are not the old ones".into());
                    }
                    win.invoke_pref_changed("gui.accent".into(), "teal".into());
                    if theme.get_accent() == was || win.get_colour_note().is_empty() {
                        return fail("a new accent did not apply at once".into());
                    }
                    win.invoke_pref_changed("gui.accent".into(), "#12".into());
                    if theme.get_accent() == was || shell.app().settings().gui.accent != "teal" {
                        return fail("a bad colour changed the accent".into());
                    }
                    win.invoke_pref_changed("gui.reset_colours".into(), "press".into());
                    if theme.get_accent() != was {
                        return fail("Reset colours did not bring the old accent back".into());
                    }
                    // Zoom: Ctrl+= and Ctrl+- from the message box change the window at once
                    // and type nothing, Ctrl+0 brings it back.
                    ctrl_text(&win, "=");
                    if (theme.get_zoom() - 1.1).abs() > 1e-4 || !win.get_draft().is_empty() {
                        return fail(format!(
                            "Ctrl+= must zoom in and type nothing: zoom {}, draft {:?}",
                            theme.get_zoom(),
                            win.get_draft()
                        ));
                    }
                    ctrl_text(&win, "-");
                    ctrl_text(&win, "-");
                    if (theme.get_zoom() - 0.9).abs() > 1e-4 {
                        return fail(format!("Ctrl+- did not zoom out: {}", theme.get_zoom()));
                    }
                    ctrl_text(&win, "0");
                    if theme.get_zoom() != 1.0 || shell.app().settings().gui.zoom != 100 {
                        return fail("Ctrl+0 did not put the zoom back".into());
                    }
                    // A plain k types into the message box and opens nothing.
                    type_text(&win, "k");
                    go(Phase::SwitcherOpen);
                }
                Phase::SwitcherOpen => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_switcher_open() && win.get_draft() == "k" {
                        // Ctrl+K opens it.
                        win.window().dispatch_event(WindowEvent::KeyPressed {
                            text: Key::Control.into(),
                        });
                        type_text(&win, "k");
                        win.window().dispatch_event(WindowEvent::KeyReleased {
                            text: Key::Control.into(),
                        });
                        return;
                    }
                    if !win.get_switcher_open() {
                        return fail(format!(
                            "a plain k must type, and Ctrl+K open the switcher: draft {:?}",
                            win.get_draft()
                        ));
                    }
                    // Typing filters chats on both networks.
                    type_text(&win, "sam");
                    go(Phase::SwitcherFound);
                }
                Phase::SwitcherFound => {
                    if !waited(200) {
                        return;
                    }
                    let found: Vec<_> = win
                        .get_switch_rows()
                        .iter()
                        .filter(|r| r.kind == "chat")
                        .collect();
                    if found.len() != 1 || found[0].title != "Sam Sample" {
                        return fail(format!(
                            "typing sam should find Sam Sample alone: {:?}",
                            found
                                .iter()
                                .map(|r| r.title.to_string())
                                .collect::<Vec<_>>()
                        ));
                    }
                    win.window().take_snapshot().expect("the switcher draws");
                    key(&win, Key::Return);
                    go(Phase::SwitcherPicked);
                }
                Phase::SwitcherPicked => {
                    if !waited(200) {
                        return;
                    }
                    let open = shell.app().ns(Network::Teams).open.clone();
                    if win.get_switcher_open() || open.as_deref() == Some(CHAT) || open.is_none() {
                        return fail(format!(
                            "Enter did not open Sam Sample: open {open:?}, switcher {}",
                            win.get_switcher_open()
                        ));
                    }
                    // Ctrl+K again, and Esc closes it.
                    win.window().dispatch_event(WindowEvent::KeyPressed {
                        text: Key::Control.into(),
                    });
                    type_text(&win, "k");
                    win.window().dispatch_event(WindowEvent::KeyReleased {
                        text: Key::Control.into(),
                    });
                    go(Phase::SwitcherEsc);
                }
                Phase::SwitcherEsc => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_switcher_open() {
                        key(&win, Key::Escape);
                        return;
                    }
                    shell.pick_chat(CHAT);
                    go(Phase::PicOpen);
                }
                Phase::PicOpen => {
                    // The demo's first chat holds a picture, a text file, an executable and a
                    // picture whose link has expired.
                    let ready = file_of(&win, "sunset.png")
                        .is_some_and(|(_, f)| f.picture && f.state == "idle");
                    if !ready {
                        if timed_out(6) {
                            fail("the demo picture never showed as a card".into());
                        }
                        return;
                    }
                    let Some((id, f)) = file_of(&win, "sunset.png") else {
                        return;
                    };
                    if f.note != "Click to load" {
                        return fail(format!("an unloaded picture says {:?}", f.note));
                    }
                    win.invoke_file_clicked(id.as_str().into(), 0);
                    go(Phase::PicIdle);
                }
                Phase::PicIdle => {
                    let Some((_, f)) = file_of(&win, "sunset.png") else {
                        return fail("the picture's message went away".into());
                    };
                    if f.state == "thumb" {
                        // 192 x 120 is smaller than the 360 x 280 box: drawn as it is.
                        if (f.thumb_w, f.thumb_h) != (192, 120)
                            || (f.thumb.size().width, f.thumb.size().height) != (192, 120)
                        {
                            return fail(format!(
                                "the thumbnail is {}x{} / {:?}",
                                f.thumb_w,
                                f.thumb_h,
                                f.thumb.size()
                            ));
                        }
                        win.window().take_snapshot().expect("the picture draws");
                        go(Phase::Blocked);
                    } else if timed_out(8) {
                        fail(format!("the picture never loaded: {}", f.state));
                    }
                }
                Phase::Blocked => {
                    let Some((id, f)) = file_of(&win, "setup.exe") else {
                        return fail("no executable card".into());
                    };
                    if f.state != "blocked" {
                        return fail(format!("an executable reads {:?}", f.state));
                    }
                    win.invoke_file_clicked(id.as_str().into(), 0);
                    go(Phase::Expired);
                }
                Phase::Expired => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_notice() != "BLOCKED: executable" || !win.get_notice_error() {
                        return fail(format!(
                            "clicking the executable says {:?}",
                            win.get_notice()
                        ));
                    }
                    let Some((id, f)) = file_of(&win, "old-photo.jpg") else {
                        return fail("no expired picture card".into());
                    };
                    if f.state != "idle" {
                        return fail(format!("an unloaded picture reads {:?}", f.state));
                    }
                    win.invoke_file_clicked(id.as_str().into(), 0);
                    go(Phase::ExpiredWait);
                }
                Phase::ExpiredWait => {
                    let Some((_, f)) = file_of(&win, "old-photo.jpg") else {
                        return fail("no expired picture card".into());
                    };
                    if f.state == "failed" {
                        if f.note != "FAILED - MEDIA EXPIRED" {
                            return fail(format!("the expired picture says {:?}", f.note));
                        }
                        // Something is dragged over the window.
                        shell.dragged(Drag::Over(files.join("hello.txt")));
                        go(Phase::Hovering);
                    } else if timed_out(6) {
                        fail(format!("the expired picture reads {:?}", f.state));
                    }
                }
                Phase::Hovering => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_dropping() || !win.get_drop_block().is_empty() {
                        return fail(format!(
                            "a drag shows the overlay: {} {:?}",
                            win.get_dropping(),
                            win.get_drop_block()
                        ));
                    }
                    win.window().take_snapshot().expect("the overlay draws");
                    shell.dragged(Drag::Dropped(files.join("hello.txt")));
                    go(Phase::DroppedFile);
                }
                Phase::DroppedFile => {
                    if !waited(200) {
                        return;
                    }
                    let cards = win.get_attachments();
                    if win.get_dropping() || cards.row_count() != 1 {
                        return fail(format!("a drop makes one card, not {}", cards.row_count()));
                    }
                    if cards
                        .row_data(0)
                        .is_none_or(|c| c.name != "hello.txt" || !c.error.is_empty())
                    {
                        return fail("the dropped file's card is wrong".into());
                    }
                    shell.dragged(Drag::Dropped(files.join("folder")));
                    go(Phase::DroppedFolder);
                }
                Phase::DroppedFolder => {
                    if !waited(200) {
                        return;
                    }
                    let cards = win.get_attachments();
                    let bad = cards.row_data(1).map(|c| c.error.to_string());
                    if bad.as_deref() != Some("NOT A FILE - folders cannot be sent") {
                        return fail(format!("the folder's card says {bad:?}"));
                    }
                    win.window().take_snapshot().expect("the cards draw");
                    // Enter is blocked while a card is red.
                    win.invoke_send("with file".into());
                    go(Phase::Refused);
                }
                Phase::Refused => {
                    if !waited(200) {
                        return;
                    }
                    let sent = win
                        .get_messages()
                        .iter()
                        .any(|r| r.mine && r.files.iter().any(|f| f.name == "hello.txt"));
                    if sent || win.get_attachments().row_count() != 2 || !win.get_notice_error() {
                        return fail("Enter went ahead with a red card".into());
                    }
                    win.invoke_attach_remove(1);
                    go(Phase::Removed);
                }
                Phase::Removed => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_attachments().row_count() != 1 {
                        return fail("the x did not remove the card".into());
                    }
                    win.invoke_send("with file".into());
                    go(Phase::Question);
                }
                Phase::Question => {
                    // A Teams file goes to your OneDrive: asked first.
                    if !waited(200) {
                        return;
                    }
                    if win.get_prompt_title() != "Upload hello.txt to your OneDrive?" {
                        return fail(format!("the question says {:?}", win.get_prompt_title()));
                    }
                    if win.get_attachments().row_count() != 1 {
                        return fail("the card went before the question was answered".into());
                    }
                    win.invoke_prompt_accepted();
                    go(Phase::Uploading);
                }
                Phase::Uploading => {
                    // The file is a message of its own, going out, with its progress.
                    let row = win
                        .get_messages()
                        .iter()
                        .find(|r| r.mine && r.files.iter().any(|f| f.name == "hello.txt"));
                    match row {
                        Some(r) if r.state == "pending" && r.progress.starts_with("Uploading") => {
                            if win.get_attachments().row_count() != 0 {
                                return fail("the card stayed after Enter".into());
                            }
                            go(Phase::Uploaded);
                        }
                        _ if timed_out(5) => fail("no upload progress showed".into()),
                        _ => {}
                    }
                }
                Phase::Uploaded => {
                    let row = win
                        .get_messages()
                        .iter()
                        .find(|r| r.mine && r.files.iter().any(|f| f.name == "hello.txt"));
                    match row {
                        Some(r) if r.state.is_empty() => {
                            // Its "more" button copies the text.
                            *mine.borrow_mut() = r.id.to_string();
                            win.invoke_message_menu_requested(r.id.clone(), 5.0, 5.0);
                            go(Phase::MenuOpen);
                        }
                        _ if timed_out(6) => fail("the upload never finished".into()),
                        _ => {}
                    }
                }
                Phase::MenuOpen => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_menu_open() || win.get_menu_label() != "Message actions" {
                        return fail("the more button opened no message menu".into());
                    }
                    win.invoke_menu_picked("copy".into());
                    go(Phase::Done);
                }
                Phase::Done => {
                    if !waited(200) {
                        return;
                    }
                    if copied.borrow().as_slice() != ["with file"] {
                        return fail(format!("copied {:?}", copied.borrow()));
                    }
                    if win.get_notice() != "Copied." {
                        return fail(format!("the copy says {:?}", win.get_notice()));
                    }
                    go(Phase::GroupOpen);
                }
                Phase::GroupOpen => {
                    // The group's own chat, with the message box ready for typing.
                    if shell.app().ns(Network::Teams).open.as_deref() != Some(GROUP) {
                        shell.pick_chat(GROUP);
                        // WhatsApp links in the background (a few seconds): the search jump at
                        // the end needs it, and the quick switcher above wanted it signed out.
                        shell.sign_in(Network::WhatsApp);
                        shell.act(|app| {
                            app.switcher_show();
                            app.switcher_close();
                            Vec::new()
                        });
                        since.set(Instant::now());
                        return;
                    }
                    if !waited(600) || !win.get_chat_group() {
                        if timed_out(5) {
                            fail("the group chat shows no members button".into());
                        }
                        return;
                    }
                    win.invoke_panel_toggle();
                    go(Phase::MembersShown);
                }
                Phase::MembersShown => {
                    if !win.get_panel_open() || win.get_panel_state() != "ready" {
                        if timed_out(5) {
                            fail(format!(
                                "the members panel: open {}, state {:?}",
                                win.get_panel_open(),
                                win.get_panel_state()
                            ));
                        }
                        return;
                    }
                    if win.get_members().row_count() != 6 {
                        return fail(format!("{} members listed", win.get_members().row_count()));
                    }
                    if win.get_chat_subtitle() != "6 members" {
                        return fail(format!("the header says {:?}", win.get_chat_subtitle()));
                    }
                    win.window().take_snapshot().expect("the panel draws");
                    // `@sa` in the message box lists Sam and Riley (their surname).
                    type_text(&win, "@sa");
                    go(Phase::MentionList);
                }
                Phase::MentionList => {
                    if !win.get_popup_open() {
                        if timed_out(4) {
                            fail(format!("@sa opened no list: draft {:?}", win.get_draft()));
                        }
                        return;
                    }
                    let rows = win.get_popup_rows();
                    if win.get_popup_title() != "Mention"
                        || rows.row_data(0).is_none_or(|r| r.label != "Sam Sample")
                    {
                        return fail(format!("the mention list is {:?}", win.get_popup_title()));
                    }
                    win.window().take_snapshot().expect("the list draws");
                    // Enter picks (it does not send), Tab would too.
                    key(&win, Key::Return);
                    go(Phase::MentionPicked);
                }
                Phase::MentionPicked => {
                    if win.get_draft() != "@Sam Sample " {
                        if timed_out(4) {
                            fail(format!("the pick left the box with {:?}", win.get_draft()));
                        }
                        return;
                    }
                    if win.get_popup_open() {
                        return fail("the list stayed open after the pick".into());
                    }
                    let pending = shell
                        .app()
                        .ns(Network::Teams)
                        .data
                        .messages
                        .get(GROUP)
                        .is_some_and(|l| l.iter().any(|m| m.state == MessageState::Pending));
                    if pending {
                        return fail("Enter sent the message instead of picking".into());
                    }
                    type_text(&win, "hi");
                    go(Phase::MentionSent);
                }
                Phase::MentionSent => {
                    if win.get_draft() != "@Sam Sample hi" {
                        if timed_out(4) {
                            fail(format!("the box holds {:?}", win.get_draft()));
                        }
                        return;
                    }
                    win.invoke_send(win.get_draft());
                    // The pending copy carries the mention the send was made with.
                    let app = shell.app();
                    let mentioned = app.ns(Network::Teams).data.messages[GROUP]
                        .iter()
                        .rev()
                        .find(|m| m.from_me && m.text == "@Sam Sample hi")
                        .map(|m| {
                            m.mentions
                                .iter()
                                .map(|p| p.name.clone())
                                .collect::<Vec<_>>()
                        });
                    drop(app);
                    if mentioned.as_deref() != Some(&["Sam Sample".to_string()][..]) {
                        return fail(format!("the sent message's mentions: {mentioned:?}"));
                    }
                    type_text(&win, ":sm");
                    go(Phase::EmojiList);
                }
                Phase::EmojiList => {
                    if !win.get_popup_open() {
                        if timed_out(4) {
                            fail(format!(":sm opened no list: draft {:?}", win.get_draft()));
                        }
                        return;
                    }
                    if win.get_popup_title() != "Emoji" {
                        return fail(format!("the list is {:?}", win.get_popup_title()));
                    }
                    win.window().take_snapshot().expect("the list draws");
                    key(&win, Key::Return);
                    go(Phase::EmojiPicked);
                }
                Phase::EmojiPicked => {
                    let draft = win.get_draft();
                    if draft.is_empty() || draft.starts_with(':') {
                        if timed_out(4) {
                            fail(format!("the emoji pick left {draft:?}"));
                        }
                        return;
                    }
                    if draft.is_ascii() || win.get_popup_open() {
                        return fail(format!("the box holds {draft:?} after the pick"));
                    }
                    // The emoji button opens the picker; the chosen emoji goes in at the cursor.
                    win.invoke_emoji_compose();
                    go(Phase::EmojiButton);
                }
                Phase::EmojiButton => {
                    if !win.get_picker_open() {
                        if timed_out(4) {
                            fail("the emoji button opened no picker".into());
                        }
                        return;
                    }
                    type_text(&win, "tada");
                    key(&win, Key::Return);
                    go(Phase::FindOpen);
                }
                Phase::FindOpen => {
                    if win.get_picker_open() || !win.get_draft().ends_with(TADA) {
                        if timed_out(4) {
                            fail(format!(
                                "the picked emoji did not land: {:?}",
                                win.get_draft()
                            ));
                        }
                        return;
                    }
                    if shell.app().ns(Network::WhatsApp).data.chats.is_empty() {
                        if timed_out(10) {
                            fail("the WhatsApp demo never came online".into());
                        }
                        return;
                    }
                    // The chat the jump goes to was never opened: nothing of it is held.
                    if shell
                        .app()
                        .ns(Network::WhatsApp)
                        .data
                        .holds(WA_CHAT, "demo-whatsapp-0-lab1")
                    {
                        return fail("the WhatsApp chat was held before the jump".into());
                    }
                    ctrl(&win, "f");
                    go(Phase::FindResults);
                }
                Phase::FindResults => {
                    if !win.get_find_open() {
                        if timed_out(4) {
                            fail("Ctrl+F opened no search".into());
                        }
                        return;
                    }
                    if mine.borrow().as_str() != "typed" {
                        if win.get_find_state() != "empty" {
                            return fail(format!("a new search says {:?}", win.get_find_state()));
                        }
                        // A chat is open, so the panel starts on it: Tab, the switch key, widens
                        // it to every chat (the hits below are in two chats).
                        if win.get_find_in_chat() {
                            if win.get_find_chat_title().is_empty() {
                                return fail("a chat is open but the switch is hidden".into());
                            }
                            key(&win, Key::Tab);
                            return;
                        }
                        type_text(&win, "handbook");
                        *mine.borrow_mut() = "typed".to_string();
                        since.set(Instant::now());
                        return;
                    }
                    if win.get_find_state() != "results" {
                        if timed_out(6) {
                            fail(format!(
                                "the search never answered: {:?}",
                                win.get_find_state()
                            ));
                        }
                        return;
                    }
                    let rows = win.get_find_rows();
                    if rows.row_count() != 2 || win.get_find_note() != "2 results" {
                        return fail(format!(
                            "{} hits, {:?}",
                            rows.row_count(),
                            win.get_find_note()
                        ));
                    }
                    // Newest first: WhatsApp's chat is more recent than Teams'.
                    let first = rows.row_data(0);
                    if first.is_none_or(|r| r.network != "WhatsApp" || !r.selected) {
                        return fail("the first hit is not the WhatsApp one, chosen".into());
                    }
                    win.window().take_snapshot().expect("the panel draws");
                    key(&win, Key::Return);
                    go(Phase::FindJumped);
                }
                Phase::FindJumped => {
                    let app = shell.app();
                    let ns = app.ns(Network::WhatsApp);
                    // At once, from the store: before the chat's own history needs to arrive.
                    let ok = app.active() == Network::WhatsApp
                        && ns.open.as_deref() == Some(WA_CHAT)
                        && ns.data.holds(WA_CHAT, "demo-whatsapp-0-lab1");
                    drop(app);
                    if !ok {
                        if timed_out(4) {
                            fail("Enter did not open the WhatsApp chat on the hit".into());
                        }
                        return;
                    }
                    if win.get_find_open() || win.get_active() != "whatsapp" {
                        return fail("the panel stayed or the tab did not change".into());
                    }
                    if win.get_selected() != "demo-whatsapp-0-lab1" {
                        return fail(format!("selected {:?}", win.get_selected()));
                    }
                    go(Phase::FindSettled);
                }
                Phase::FindSettled => {
                    // The chat's own history arrives and the selection stays on the hit, shown.
                    if !waited(1_500) {
                        return;
                    }
                    if win.get_selected() != "demo-whatsapp-0-lab1" {
                        return fail(format!("the selection moved to {:?}", win.get_selected()));
                    }
                    if !rows()
                        .iter()
                        .any(|r| r.id == "demo-whatsapp-0-lab1" && r.selected)
                    {
                        return fail("the hit's row is not marked".into());
                    }
                    win.window().take_snapshot().expect("the chat draws");
                    go(Phase::RelayOpen);
                }
                Phase::RelayOpen => {
                    // The Teams page, as a click on its list would open it.
                    shell.act(|app| {
                        app.set_page(Page::Teams);
                        app.set_settings_open(true);
                        Vec::new()
                    });
                    if win.get_relay().status != "NOT SET UP" {
                        return fail(format!(
                            "a new demo is not set up: {}",
                            win.get_relay().status
                        ));
                    }
                    if win.get_relay().can_make {
                        return fail("Make secrets was open with no URL saved".into());
                    }
                    // The URL typed and saved, as the box and Ctrl+S do.
                    win.invoke_teams_edited(2, RELAY_URL.into());
                    win.invoke_teams_save();
                    go(Phase::RelaySaved);
                }
                Phase::RelaySaved => {
                    if !waited(200) {
                        return;
                    }
                    let r = win.get_relay();
                    if r.status != "URL SAVED - secrets missing" || !r.can_make {
                        return fail(format!(
                            "after Save: {:?} can_make {}",
                            r.status, r.can_make
                        ));
                    }
                    win.invoke_relay_make();
                    go(Phase::RelayMade);
                }
                Phase::RelayMade => {
                    if !waited(200) {
                        return;
                    }
                    let r = win.get_relay();
                    if !r.secrets_shown
                        || !r.token.starts_with("demo-token")
                        || r.client_state.is_empty()
                    {
                        return fail("the two values were not shown".into());
                    }
                    if r.status != "READY - restart to go live" {
                        return fail(format!("after Make secrets: {:?}", r.status));
                    }
                    // Nothing was written for real: the demo has no config path and no store.
                    if shell.app().teams_view().draft[2] != RELAY_URL {
                        return fail("the saved URL left the box".into());
                    }
                    copied.borrow_mut().clear();
                    win.invoke_relay_copy("token".into());
                    go(Phase::RelayCopied);
                }
                Phase::RelayCopied => {
                    if !waited(200) {
                        return;
                    }
                    let r = win.get_relay();
                    let last = copied.borrow().last().cloned().unwrap_or_default();
                    if !last.starts_with("demo-token") || r.copied != "token" {
                        return fail(format!("the copy: clipboard {last:?}, mark {:?}", r.copied));
                    }
                    win.invoke_relay_done();
                    go(Phase::RelayDropped);
                }
                Phase::RelayDropped => {
                    if !waited(200) {
                        return;
                    }
                    let r = win.get_relay();
                    if r.secrets_shown || !r.token.is_empty() || !r.client_state.is_empty() {
                        return fail("Done left the values in the window".into());
                    }
                    if !r.has_secrets || !r.can_restart {
                        return fail(
                            "the secrets are stored, so Restart now should be there".into(),
                        );
                    }
                    win.invoke_relay_check();
                    go(Phase::RelayChecked);
                }
                Phase::RelayChecked => {
                    // The demo's check takes a moment and answers on the window's thread.
                    if win.get_relay_lines().row_count() < 3 {
                        if timed_out(6) {
                            fail("the check never answered".into());
                        }
                        return;
                    }
                    let lines: Vec<_> = win.get_relay_lines().iter().collect();
                    if lines
                        .iter()
                        .any(|l| l.tone != "ok" || !l.text.starts_with("OK - "))
                    {
                        return fail(format!(
                            "the demo's check lines: {:?}",
                            lines.iter().map(|l| l.text.to_string()).collect::<Vec<_>>()
                        ));
                    }
                    if win.get_relay().checking {
                        return fail("Checking... stayed after the answer".into());
                    }
                    win.invoke_relay_rotate();
                    go(Phase::RelayAsked);
                }
                Phase::RelayAsked => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_prompt_open()
                        || !win.get_prompt_title().contains("Live Teams stops")
                    {
                        return fail("Make new secrets did not ask first".into());
                    }
                    // Esc says no: nothing is made.
                    key(&win, Key::Escape);
                    go(Phase::RelayRotated);
                }
                Phase::RelayRotated => {
                    if !waited(200) {
                        return;
                    }
                    if win.get_prompt_open() || win.get_relay().secrets_shown {
                        return fail("Esc on the question made secrets".into());
                    }
                    // Yes: new ones, shown again, then dropped; then Restart now.
                    win.invoke_relay_rotate();
                    go(Phase::RelayYes);
                }
                Phase::RelayYes => {
                    if !waited(200) {
                        return;
                    }
                    if !win.get_prompt_open() {
                        return fail("the second Make new secrets did not ask".into());
                    }
                    key(&win, Key::Return);
                    go(Phase::RelayRestarted);
                }
                Phase::RelayRestarted => {
                    if !waited(300) {
                        return;
                    }
                    if !win.get_relay().secrets_shown {
                        return fail("the question's Enter did not make new secrets".into());
                    }
                    win.window()
                        .take_snapshot()
                        .expect("the secrets panel draws");
                    win.invoke_relay_done();
                    win.invoke_relay_restart();
                    // The demo does not restart: it says so and reads as it would after.
                    if shell.app().is_demo()
                        && win.get_relay().note != "Demo: a real run restarts here."
                    {
                        return fail(format!(
                            "the demo's restart note: {:?}",
                            win.get_relay().note
                        ));
                    }
                    if win.get_relay().status != "LIVE" {
                        return fail(format!(
                            "after the pretended restart: {:?}",
                            win.get_relay().status
                        ));
                    }
                    shell.pick_net("whatsapp");
                    go(Phase::VoiceChat);
                }
                Phase::VoiceChat => {
                    if shell.app().ns(Network::WhatsApp).data.chats.is_empty() {
                        return;
                    }
                    shell.pick_chat(WA_CHAT);
                    go(Phase::VoiceReady);
                }
                Phase::VoiceReady => {
                    if !waited(300) {
                        return;
                    }
                    if !win.get_mic_offer() {
                        return fail("an empty WhatsApp box does not offer the microphone".into());
                    }
                    win.invoke_record_start();
                    go(Phase::VoiceRecording);
                }
                Phase::VoiceRecording => {
                    if !waited(1_400) {
                        return;
                    }
                    if !win.get_recording() || win.get_mic_offer() {
                        return fail("the recording strip is not shown".into());
                    }
                    if win.get_rec_clock() == "0:00" {
                        // A slow runner may take a while to tick the clock over.
                        if timed_out(6) {
                            fail("the recording time does not run".into());
                        }
                        return;
                    }
                    // Enter on the strip sends the note.
                    key(&win, Key::Return);
                    go(Phase::VoiceSent);
                }
                Phase::VoiceSent => {
                    let note = win
                        .get_messages()
                        .iter()
                        .filter(|r| r.kind == "msg" && r.mine)
                        .find_map(|r| {
                            r.files
                                .iter()
                                .find(|f| f.voice)
                                .map(|f| (r.id.to_string(), r.state.to_string(), f))
                        });
                    match note {
                        Some((id, state, _)) if state != "pending" => {
                            if win.get_recording() || !win.get_mic_offer() {
                                return fail("the box did not come back after Send".into());
                            }
                            *mine.borrow_mut() = id.clone();
                            win.invoke_audio_act(id.into(), 0, "toggle".into(), 0.0);
                            go(Phase::VoicePlaying);
                        }
                        _ if timed_out(8) => fail("the voice note never appeared as sent".into()),
                        _ => {}
                    }
                }
                Phase::VoicePlaying => {
                    let id = mine.borrow().clone();
                    let play = row_of(&win, &id)
                        .and_then(|r| r.files.iter().find(|f| f.voice).map(|f| f.play));
                    match play.as_deref() {
                        Some("playing") => {
                            win.invoke_audio_act(id.into(), 0, "toggle".into(), 0.0);
                            win.invoke_record_start();
                            go(Phase::VoiceCancel);
                        }
                        Some("failed") => fail("the sent voice note does not play".into()),
                        _ if timed_out(8) => fail("the sent voice note never played".into()),
                        _ => {}
                    }
                }
                Phase::VoiceCancel => {
                    if !waited(300) {
                        return;
                    }
                    if !win.get_recording() {
                        return fail("the second note did not start".into());
                    }
                    key(&win, Key::Escape);
                    go(Phase::VoiceCancelled);
                }
                Phase::VoiceCancelled => {
                    if !waited(300) {
                        return;
                    }
                    let notes = win
                        .get_messages()
                        .iter()
                        .filter(|r| r.kind == "msg" && r.mine && r.files.iter().any(|f| f.voice))
                        .count();
                    if win.get_recording() || !win.get_mic_offer() {
                        return fail("Esc did not end the recording".into());
                    }
                    if notes != 1 {
                        return fail(format!("a cancelled note was sent: {notes} notes"));
                    }
                    go(Phase::StickerBox);
                }
                Phase::StickerBox => {
                    // The demo's chat holds two stickers from the other side: they load by
                    // themselves and draw with no bubble.
                    let got = win
                        .get_messages()
                        .iter()
                        .filter(|r| r.kind == "msg" && r.sticker && !r.mine)
                        .filter(|r| r.files.iter().all(|f| f.sticker && f.state == "thumb"))
                        .count();
                    if got < 2 {
                        if timed_out(8) {
                            fail(format!("the received stickers did not load: {got} of 2"));
                        }
                        return;
                    }
                    if !win.get_draft().is_empty() {
                        return fail("the box is not empty".into());
                    }
                    // The box reports its text and cursor as it does when typed in (the keys
                    // may belong to a selected message at this point of the run).
                    win.set_draft(":L".into());
                    win.invoke_draft_edited(":L".into());
                    win.invoke_draft_cursor_moved(2);
                    go(Phase::StickerList);
                }
                Phase::StickerList => {
                    if !win.get_popup_open() {
                        if timed_out(4) {
                            fail(format!(":L opened no list: draft {:?}", win.get_draft()));
                        }
                        return;
                    }
                    let rows = win.get_popup_rows();
                    let first = rows.row_data(0);
                    if !first.as_ref().is_some_and(|r| r.sticker && r.label == "L") {
                        return fail("the first line of :L is not the L sticker".into());
                    }
                    if win.get_popup_title() != "Stickers and emoji" {
                        return fail(format!("the list is {:?}", win.get_popup_title()));
                    }
                    win.window().take_snapshot().expect("the list draws");
                    win.invoke_popup_accept();
                    go(Phase::StickerSent);
                }
                Phase::StickerSent => {
                    let sticker = win
                        .get_messages()
                        .iter()
                        .find(|r| r.kind == "msg" && r.sticker && r.mine);
                    match sticker {
                        Some(r) if r.state == "failed" => fail("the sticker send failed".into()),
                        Some(r)
                            if r.state != "pending"
                                && r.files.iter().all(|f| f.state == "thumb") =>
                        {
                            if !win.get_draft().is_empty() || win.get_popup_open() {
                                return fail(format!(
                                    "Enter left {:?} in the box",
                                    win.get_draft()
                                ));
                            }
                            win.window().take_snapshot().expect("the row draws");
                            go(Phase::StickerPicker);
                        }
                        _ if timed_out(8) => fail("the sticker never showed as sent".into()),
                        _ => {}
                    }
                }
                Phase::StickerPicker => {
                    if !waited(300) {
                        return;
                    }
                    win.invoke_emoji_compose();
                    go(Phase::StickerTab);
                }
                Phase::StickerTab => {
                    if !win.get_picker_open() {
                        if timed_out(4) {
                            fail("Ctrl+E opened no picker".into());
                        }
                        return;
                    }
                    if !win.get_picker_tabs() {
                        return fail("the picker of the box has no tabs".into());
                    }
                    if win.get_picker_tab() == "emoji" {
                        win.invoke_picker_tab_set("stickers".into());
                        return;
                    }
                    if win.get_picker_stickers().row_count() != 5 {
                        return fail(format!(
                            "the Stickers tab lists {} stickers",
                            win.get_picker_stickers().row_count()
                        ));
                    }
                    win.window().take_snapshot().expect("the picker draws");
                    win.invoke_picker_close();
                    go(Phase::Finished);
                    let _ = slint::quit_event_loop();
                }
                Phase::Finished => {}
            }
        });
    }
    slint::run_event_loop().expect("the loop runs");
    drop(timer);
    rt.block_on(stop.run());
    let _ = std::fs::remove_dir_all(&files);
    assert!(failures.borrow().is_empty(), "{:?}", failures.borrow());
    assert_eq!(phase.get(), Phase::Finished);
}
