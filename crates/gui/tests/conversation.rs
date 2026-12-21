//! The message pane on the testing backend: sending with Enter, and how the list scrolls.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use i_slint_backend_testing::ElementQuery;
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, StyledText, VecModel};

include!(concat!(env!("OUT_DIR"), "/harness.rs"));

thread_local! {
    /// The message layout the pane under test uses: the list, or the bubbles after `bubbles()`.
    static BUBBLES: Cell<bool> = const { Cell::new(false) };
}

/// Makes the rest of this test (its thread) run the pane in the bubble layout.
fn bubbles() {
    BUBBLES.set(true);
}

fn row(name: &str) -> MsgRow {
    MsgRow {
        kind: "msg".into(),
        id: name.into(),
        can_reply: true,
        can_react: true,
        head: true,
        sender: name.into(),
        initials: "X".into(),
        time: "10:00".into(),
        has_text: true,
        body: StyledText::from_plain_text(&format!("text of {name}")),
        ..Default::default()
    }
}

fn rows(range: std::ops::Range<usize>) -> Vec<MsgRow> {
    range
        .map(|i| MsgRow {
            // Every third message is yours: in the bubbles those sit on the right.
            mine: i % 3 == 1,
            ..row(&format!("m{i:03}"))
        })
        .collect()
}

/// Lets timers and change handlers run and draws a frame: the list lays out its rows when it is
/// drawn, as it does in the real window.
fn settle(h: &Harness) {
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        h.window().take_snapshot().expect("a headless frame");
    }
}

/// Lets what fades or grows in finish: the mock clock moves past every animation, then a frame.
fn motion(h: &Harness) {
    for _ in 0..3 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
        settle(h);
    }
}

fn start(messages: Rc<VecModel<MsgRow>>) -> Harness {
    let backend = i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    );
    slint::platform::set_platform(Box::new(backend)).expect("one platform per test thread");
    let h = Harness::new().unwrap();
    h.global::<Theme>().set_bubbles(BUBBLES.get());
    h.set_messages(ModelRc::from(messages));
    h.show().unwrap();
    h.window().set_size(PhysicalSize::new(600, 500));
    h.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    settle(&h);
    h
}

fn type_text(h: &Harness, text: &str) {
    for c in text.chars() {
        let t: slint::SharedString = c.into();
        h.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        h.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

fn press(h: &Harness, key: Key) {
    h.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    h.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}

fn scroll(h: &Harness, dy: f32) {
    h.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(300.0, 200.0),
        delta_x: 0.0,
        delta_y: dy,
    });
    settle(h);
}

/// The y of the message row of `name` on screen; None when it is not drawn.
fn y_of(h: &Harness, name: &str) -> Option<f32> {
    let label = format!("{name}, 10:00");
    ElementQuery::from_root(h)
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .find(|e| {
            e.accessible_label()
                .is_some_and(|l| l == label || l.starts_with(&format!("{label},")))
        })
        .map(|e| e.absolute_position().y)
}

/// Scrolls up from the bottom by `steps` wheel turns, then presses Jump to present. Returns
/// whether the view is at the bottom right after the press, and again once the clock has run on.
fn jump_to_present(steps: usize, motion_on: bool) -> (bool, bool) {
    use i_slint_backend_testing::AccessibleRole::Button;
    let model = Rc::new(VecModel::from(rows(0..60)));
    let h = start(model);
    h.global::<Theme>().set_motion_on(motion_on);
    h.set_pin_token(1);
    settle(&h);
    assert!(h.get_at_bottom());
    for _ in 0..steps {
        scroll(&h, 200.0);
    }
    assert!(!h.get_at_bottom(), "scrolled away from the newest message");
    let button = find(&h, Button, "Jump to present");
    // The button fades in, so it is there once the clock has run a little.
    let button = button.or_else(|| {
        motion(&h);
        find(&h, Button, "Jump to present")
    });
    click(&h, &button.expect("a Jump to present button"));
    let at_once = h.get_at_bottom();
    motion(&h);
    (at_once, h.get_at_bottom())
}

#[test]
fn jump_to_present_scrolls_when_the_newest_message_is_near() {
    let (at_once, later) = jump_to_present(1, true);
    assert!(!at_once, "a short jump takes a moment");
    assert!(later, "and gets there");
}

#[test]
fn jump_to_present_cuts_when_the_newest_message_is_far() {
    let (at_once, later) = jump_to_present(40, true);
    assert!(at_once, "a jump of many screens is instant");
    assert!(later);
}

#[test]
fn jump_to_present_is_instant_when_motion_is_off() {
    let (at_once, later) = jump_to_present(1, false);
    assert!(at_once, "motion off: no scrolling to watch");
    assert!(later);
}

#[test]
fn the_durations_are_the_one_set_of_tokens_and_all_zero_when_motion_is_off() {
    let h = start(Rc::new(VecModel::default()));
    let t = h.global::<Theme>();
    assert_eq!(
        (t.get_fast(), t.get_normal()),
        (100, 150),
        "quick, not slow"
    );
    t.set_motion_on(false);
    assert_eq!((t.get_fast(), t.get_normal()), (0, 0));
    t.set_motion_on(true);
    assert_eq!((t.get_fast(), t.get_normal()), (100, 150));
}

/// The colours the window had before the user colours existed, as the numbers in the old
/// `theme.slint`: a settings file without the new keys must draw exactly these.
#[test]
fn the_theme_colours_are_what_they_were_before_the_user_colours() {
    use slint::Color;
    let h = start(Rc::new(VecModel::default()));
    let t = h.global::<Theme>();
    let rgb = |v: u32| Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let argb =
        |v: u32| Color::from_argb_u8((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8);
    // (accent, solid, soft, link, focus, main, raised)
    for (mode, a, solid, soft, link, focus, main, raised) in [
        (
            "dark", 0x8b93ff, 0x5862e0, 0x1f8b93ff, 0x9aa2ff, 0x8b93ff, 0x111215, 0x17181c,
        ),
        (
            "light", 0x4c56d4, 0x4a53d0, 0x144c56d4, 0x3f49c9, 0x4c56d4, 0xffffff, 0xffffff,
        ),
    ] {
        t.set_mode(mode.into());
        assert_eq!(t.get_accent(), rgb(a), "{mode} accent");
        assert_eq!(t.get_accent_solid(), rgb(solid), "{mode} solid");
        assert_eq!(t.get_accent_soft(), argb(soft), "{mode} soft");
        assert_eq!(t.get_link(), rgb(link), "{mode} link");
        assert_eq!(t.get_focus(), rgb(focus), "{mode} focus");
        assert_eq!(
            t.get_bubble_own(),
            rgb(a).mix(&rgb(main), 0.12),
            "{mode} own bubble"
        );
        assert_eq!(t.get_bubble_other(), rgb(raised), "{mode} other bubble");
        // Nothing chosen: the text colours of a message and of the pane are the plain ones.
        for layout in [false, true] {
            t.set_bubbles(layout);
            for ink in [t.get_own_ink(), t.get_other_ink(), t.get_back()] {
                assert!(!ink.set, "{mode}");
                assert_eq!(
                    (ink.fill, ink.text, ink.dim, ink.faint, ink.link, ink.mark),
                    (
                        rgb(main),
                        t.get_text(),
                        t.get_text_dim(),
                        t.get_text_faint(),
                        rgb(link),
                        rgb(a)
                    ),
                    "{mode} bubbles {layout}"
                );
                assert_eq!(
                    (ink.hover, ink.selected, ink.edge),
                    (t.get_hover(), t.get_selected(), t.get_border_strong())
                );
            }
        }
    }
}

/// No `animate` in the app names its own number: every one reads the theme's tokens, so the
/// switch can end them all, and none runs long.
#[test]
fn every_animation_in_the_app_reads_the_theme_tokens() {
    for (name, text) in [
        ("app", include_str!("../ui/app.slint")),
        ("conversation", include_str!("../ui/conversation.slint")),
        ("panels", include_str!("../ui/panels.slint")),
        ("parts", include_str!("../ui/parts.slint")),
        ("relay", include_str!("../ui/relay.slint")),
        ("sidebar", include_str!("../ui/sidebar.slint")),
    ] {
        let mut seen = 0;
        for line in text
            .lines()
            .filter(|l| l.trim_start().starts_with("animate "))
        {
            seen += 1;
            assert!(
                line.contains("duration: Theme.fast") || line.contains("duration: Theme.normal"),
                "{name}: {line}"
            );
            assert!(line.contains("easing: ease-out"), "{name}: {line}");
        }
        assert!(seen > 0 || name == "app", "{name} has no motion at all");
    }
}

#[test]
fn enter_sends_shift_enter_adds_a_line() {
    let h = start(Rc::new(VecModel::default()));
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let edits: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = sent.clone();
    h.on_send(move |t| s.borrow_mut().push(t.to_string()));
    let e = edits.clone();
    h.on_draft_edited(move |t| e.borrow_mut().push(t.to_string()));

    type_text(&h, "hi");
    assert_eq!(h.get_draft(), "hi");
    assert_eq!(edits.borrow().last().map(String::as_str), Some("hi"));

    h.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    press(&h, Key::Return);
    h.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert!(sent.borrow().is_empty(), "Shift+Enter never sends");
    assert_eq!(h.get_draft(), "hi\n");

    type_text(&h, "there");
    press(&h, Key::Return);
    assert_eq!(sent.borrow().as_slice(), ["hi\nthere"]);
}

#[test]
fn enter_on_an_empty_box_asks_to_send_nothing_to_the_app() {
    // The box itself only reports Enter; the app decides an empty text is not a message.
    let h = start(Rc::new(VecModel::default()));
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = sent.clone();
    h.on_send(move |t| s.borrow_mut().push(t.to_string()));
    press(&h, Key::Return);
    assert_eq!(sent.borrow().as_slice(), [""]);
}

#[test]
fn the_list_starts_at_the_newest_and_follows_new_messages_until_you_scroll_up() {
    let model = Rc::new(VecModel::from(rows(0..40)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    assert!(h.get_at_bottom(), "a chat opens at its newest message");
    assert!(y_of(&h, "m039").is_some());
    assert!(y_of(&h, "m000").is_none());

    model.push(row("m040"));
    settle(&h);
    assert!(
        h.get_at_bottom(),
        "a new message keeps the view at the bottom"
    );
    assert!(y_of(&h, "m040").is_some());

    scroll(&h, 200.0);
    assert!(!h.get_at_bottom(), "scrolling up leaves the bottom");
    let before = y_of(&h, "m030");
    model.push(row("m041"));
    settle(&h);
    assert!(!h.get_at_bottom());
    assert_eq!(
        y_of(&h, "m030"),
        before,
        "a new message does not move a reader who scrolled up"
    );
}

#[test]
fn reaching_the_top_asks_for_older_messages_and_a_page_arriving_does_not_ask_again() {
    let model = Rc::new(VecModel::from(rows(0..40)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    let asked = Rc::new(Cell::new(0));
    let a = asked.clone();
    h.on_older(move || a.set(a.get() + 1));
    for _ in 0..60 {
        scroll(&h, 400.0);
    }
    assert!(asked.get() >= 1, "the top was reached");
    assert!(y_of(&h, "m000").is_some_and(|y| y > 0.0));
    // A page arrives above, as the app adds it: the view moves with it, so it is no longer at
    // the top and nothing more is asked for.
    let asked_before = asked.get();
    h.set_anchoring(true);
    for (i, m) in rows(900..930).into_iter().enumerate() {
        model.insert(i, m);
    }
    settle(&h);
    settle(&h);
    assert_eq!(
        asked.get(),
        asked_before,
        "the new page did not trigger another request"
    );
}

#[test]
fn rows_added_above_the_view_keep_the_messages_being_read_in_place() {
    let model = Rc::new(VecModel::from(rows(100..140)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    for _ in 0..60 {
        scroll(&h, 400.0);
    }
    let before = y_of(&h, "m100").expect("the oldest message is in view at the top");
    h.set_anchoring(true);
    for (i, m) in rows(70..100).into_iter().enumerate() {
        model.insert(i, m);
    }
    settle(&h);
    assert_eq!(model.row_count(), 70);
    let after = y_of(&h, "m100").expect("m100 is still in view");
    assert!((after - before).abs() < 2.0, "{before} -> {after}");
}

#[test]
fn up_in_an_empty_box_asks_to_select_but_with_text_it_only_moves_the_cursor() {
    let h = start(Rc::new(VecModel::from(rows(0..3))));
    let ups = Rc::new(Cell::new(0));
    let u = ups.clone();
    h.on_select_up(move || u.set(u.get() + 1));
    press(&h, Key::UpArrow);
    assert_eq!(ups.get(), 1, "Up in the empty box selects");
    type_text(&h, "hi");
    press(&h, Key::UpArrow);
    assert_eq!(ups.get(), 1, "Up in a box with text is the cursor's");
}

/// Records every key the pane hands to the app as `context:text`, and takes the ones `took` says.
fn record_keys(h: &Harness, took: fn(&str, &str) -> bool) -> Rc<RefCell<Vec<String>>> {
    let keys: Rc<RefCell<Vec<String>>> = Rc::default();
    let k = keys.clone();
    h.on_key(move |ctx, text, _, _, _| {
        k.borrow_mut().push(format!("{ctx}:{text}"));
        took(&ctx, &text)
    });
    keys
}

fn key_text(k: Key) -> String {
    slint::SharedString::from(k).to_string()
}

#[test]
fn while_a_message_is_selected_its_keys_go_to_the_app_and_leaving_gives_the_box_its_focus_back() {
    let h = start(Rc::new(VecModel::from(rows(0..3))));
    let keys = record_keys(&h, |ctx, _| ctx == "select");

    h.set_selected("m001".into());
    settle(&h);
    press(&h, Key::UpArrow);
    for c in ["j", "r", "e", "c", "x"] {
        type_text(&h, c);
    }
    press(&h, Key::Delete);
    press(&h, Key::Escape);
    let s = |k: Key| format!("select:{}", key_text(k));
    assert_eq!(
        keys.borrow().as_slice(),
        [
            s(Key::UpArrow),
            "select:j".to_string(),
            "select:r".to_string(),
            "select:e".to_string(),
            "select:c".to_string(),
            "select:x".to_string(),
            s(Key::Delete),
            s(Key::Escape),
        ]
    );
    assert_eq!(h.get_draft(), "", "the keys did not type into the box");

    // The app clears the selection: typing goes into the box again.
    h.set_selected("".into());
    settle(&h);
    type_text(&h, "ok");
    assert_eq!(h.get_draft(), "ok");
}

#[test]
fn the_box_asks_the_app_about_keys_and_types_the_ones_it_does_not_take() {
    let h = start(Rc::new(VecModel::from(rows(0..2))));
    let keys = record_keys(&h, |_, text| text == "\u{1b}");
    type_text(&h, "jk");
    press(&h, Key::Escape);
    assert_eq!(
        h.get_draft(),
        "jk",
        "keys the app did not take type as usual"
    );
    assert_eq!(
        keys.borrow().as_slice(),
        [
            "composer:j".to_string(),
            "composer:k".to_string(),
            format!("composer:{}", key_text(Key::Escape)),
        ]
    );
}

#[test]
fn the_pointer_on_a_message_is_reported_even_over_its_text() {
    let h = start(Rc::new(VecModel::from(rows(0..3))));
    let y = y_of(&h, "m001").expect("m001 is drawn");
    // Over the sender row, then well inside the text of the message.
    for dy in [8.0, 24.0] {
        h.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(120.0, y + dy),
        });
        settle(&h);
        assert_eq!(h.get_hovered_id(), "m001", "dy {dy}");
    }
    h.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(120.0, 480.0),
    });
    settle(&h);
    assert_eq!(h.get_hovered_id(), "", "off the messages");
}

#[test]
fn a_selected_message_above_the_view_is_scrolled_into_it() {
    let model = Rc::new(VecModel::from(rows(0..40)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    scroll(&h, 200.0);
    let top_visible = (0..40)
        .find(|i| y_of(&h, &format!("m{i:03}")).is_some())
        .unwrap();
    assert!(top_visible > 2);
    // The app marks the message just above the view as selected (the keyboard moved up to it).
    let want = top_visible - 1;
    assert!(
        y_of(&h, &format!("m{want:03}")).is_none(),
        "it starts out of view"
    );
    let mut r = model.row_data(want).unwrap();
    r.selected = true;
    model.set_row_data(want, r);
    h.set_select_dir(-1);
    h.set_selected(format!("m{want:03}").into());
    // The list draws only the rows near the view, so the app's direction moves it until the
    // row is there, and the row then shows itself exactly.
    for _ in 0..20 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        settle(&h);
    }
    let y = y_of(&h, &format!("m{want:03}")).expect("the selected row is drawn");
    assert!(y >= 40.0, "below the header, in view: {y}");
}

type Handle = i_slint_backend_testing::ElementHandle;

/// The element with this accessible label and role.
fn find(h: &Harness, role: i_slint_backend_testing::AccessibleRole, label: &str) -> Option<Handle> {
    ElementQuery::from_root(h)
        .match_accessible_role(role)
        .find_all()
        .into_iter()
        .find(|e| e.accessible_label().is_some_and(|l| l == label))
}

/// A left click in the middle of the element.
fn click(h: &Harness, e: &Handle) {
    let (p, s) = (e.absolute_position(), e.size());
    let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
    h.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    h.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    h.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: slint::platform::PointerEventButton::Left,
    });
    settle(h);
}

fn card(name: &str, size: &str, error: &str) -> Attachment {
    Attachment {
        name: name.into(),
        size: size.into(),
        error: error.into(),
    }
}

#[test]
fn a_card_that_cannot_go_says_why_and_its_x_removes_it() {
    use i_slint_backend_testing::AccessibleRole::{Button, ListItem};
    let h = start(Rc::new(VecModel::default()));
    h.set_attachments(ModelRc::new(VecModel::from(vec![
        card("a.pdf", "10 KB", ""),
        card("folder", "", "NOT A FILE - folders cannot be sent"),
    ])));
    motion(&h);
    assert!(find(&h, ListItem, "a.pdf, 10 KB").is_some());
    assert!(
        find(&h, ListItem, "folder, NOT A FILE - folders cannot be sent").is_some(),
        "the reason is part of the card's own label"
    );
    let removed: Rc<RefCell<Vec<i32>>> = Rc::default();
    let r = removed.clone();
    h.on_attach_remove(move |i| r.borrow_mut().push(i));
    let x = find(&h, Button, "Remove folder").expect("an x on every card");
    click(&h, &x);
    assert_eq!(removed.borrow().as_slice(), [1]);
}

#[test]
fn the_plus_button_is_always_there() {
    use i_slint_backend_testing::AccessibleRole::Button;
    let h = start(Rc::new(VecModel::default()));
    let picks = Rc::new(Cell::new(0));
    let p = picks.clone();
    h.on_attach_pick(move || p.set(p.get() + 1));
    let plus = find(&h, Button, "Attach files (Ctrl+O)").expect("the + button");
    click(&h, &plus);
    assert_eq!(picks.get(), 1);
}

#[test]
fn the_path_box_takes_a_path_on_enter_and_closes_on_esc() {
    use i_slint_backend_testing::AccessibleRole::Groupbox;
    let h = start(Rc::new(VecModel::default()));
    assert!(
        find(&h, Groupbox, "Path to file").is_none(),
        "closed until asked for"
    );
    let paths: Rc<RefCell<Vec<String>>> = Rc::default();
    let p = paths.clone();
    h.on_attach_path(move |t| p.borrow_mut().push(t.to_string()));

    h.set_path_open(true);
    motion(&h);
    assert!(find(&h, Groupbox, "Path to file").is_some());
    type_text(&h, "/home/me/a.pdf");
    press(&h, Key::Return);
    assert_eq!(paths.borrow().as_slice(), ["/home/me/a.pdf"]);
    assert!(!h.get_path_open(), "Enter closes it");
    settle(&h);
    assert!(find(&h, Groupbox, "Path to file").is_none());

    h.set_path_open(true);
    motion(&h);
    type_text(&h, "/nope");
    press(&h, Key::Escape);
    assert!(!h.get_path_open(), "Esc closes it");
    assert_eq!(paths.borrow().len(), 1, "and adds nothing");
}

#[test]
fn backspace_goes_to_the_app_first_and_the_box_deletes_only_when_the_app_does_not() {
    let h = start(Rc::new(VecModel::default()));
    let asked = Rc::new(Cell::new(0));
    let took = Rc::new(Cell::new(true));
    let (a, t) = (asked.clone(), took.clone());
    h.on_mention_backspace(move || {
        a.set(a.get() + 1);
        t.get()
    });
    type_text(&h, "hi @Al");
    press(&h, Key::Backspace);
    assert_eq!(asked.get(), 1);
    assert_eq!(
        h.get_draft(),
        "hi @Al",
        "the app took it: the box deleted nothing"
    );
    took.set(false);
    press(&h, Key::Backspace);
    assert_eq!(asked.get(), 2);
    assert_eq!(h.get_draft(), "hi @A", "an ordinary Backspace");
}

#[test]
fn shift_insert_asks_for_a_clipboard_picture_like_ctrl_v() {
    let h = start(Rc::new(VecModel::default()));
    let pastes = Rc::new(Cell::new(0));
    let p = pastes.clone();
    h.on_paste(move || p.set(p.get() + 1));
    h.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    press(&h, Key::Insert);
    h.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert_eq!(pastes.get(), 1);
    // A plain Insert is not a paste.
    press(&h, Key::Insert);
    assert_eq!(pastes.get(), 1);
}

#[test]
fn the_drop_overlay_says_where_the_file_goes_or_why_it_cannot() {
    use i_slint_backend_testing::AccessibleRole::Groupbox;
    let h = start(Rc::new(VecModel::default()));
    assert!(
        find(&h, Groupbox, "Drop to attach to Chat").is_none(),
        "hidden until a drag"
    );
    h.set_dropping(true);
    settle(&h);
    assert!(find(&h, Groupbox, "Drop to attach to Chat").is_some());
    h.set_drop_block("NO CHAT OPEN - open a chat first".into());
    settle(&h);
    assert!(find(&h, Groupbox, "NO CHAT OPEN - open a chat first").is_some());
    assert!(find(&h, Groupbox, "Drop to attach to Chat").is_none());
    h.set_dropping(false);
    settle(&h);
    assert!(find(&h, Groupbox, "NO CHAT OPEN - open a chat first").is_none());
}

fn file_row(state: &str, note: &str, browser: bool) -> MsgRow {
    let mut r = row("m050");
    r.files = ModelRc::new(VecModel::from(vec![FileCard {
        name: "sunset.png".into(),
        meta: "PNG  2 KB".into(),
        picture: true,
        state: state.into(),
        note: note.into(),
        browser,
        ..Default::default()
    }]));
    r
}

#[test]
fn a_file_under_a_message_reports_a_click_and_a_failed_one_offers_the_browser() {
    use i_slint_backend_testing::AccessibleRole::Button;
    let model = Rc::new(VecModel::from(vec![file_row(
        "idle",
        "Click to load",
        false,
    )]));
    let h = start(model.clone());
    let clicks: Rc<RefCell<Vec<String>>> = Rc::default();
    let c = clicks.clone();
    h.on_file_clicked(move |id, i| c.borrow_mut().push(format!("{id}:{i}")));
    let b = clicks.clone();
    h.on_file_browser(move |id, i| b.borrow_mut().push(format!("browser {id}:{i}")));
    let card = find(&h, Button, "sunset.png, PNG  2 KB  -  Click to load").expect("the card");
    click(&h, &card);
    assert_eq!(clicks.borrow().as_slice(), ["m050:0"]);

    // A web address instead of a download adds a button.
    model.set_row_data(0, file_row("browser", "FILE: open in browser", true));
    settle(&h);
    assert!(find(&h, Button, "sunset.png, FILE: open in browser").is_some());
    let open = find(&h, Button, "Open sunset.png in the browser").expect("Open in browser");
    click(&h, &open);
    assert_eq!(
        clicks.borrow().last().map(String::as_str),
        Some("browser m050:0")
    );
    // A failure reads in words, in its label too, with no browser button.
    model.set_row_data(0, file_row("failed", "FAILED - MEDIA EXPIRED", false));
    settle(&h);
    assert!(find(&h, Button, "sunset.png, FAILED - MEDIA EXPIRED").is_some());
    assert!(find(&h, Button, "Open sunset.png in the browser").is_none());
}

fn audio_row(play: &str, progress: f32) -> MsgRow {
    let mut r = row("m060");
    let failed = play == "failed";
    r.files = ModelRc::new(VecModel::from(vec![FileCard {
        name: "Voice message".into(),
        meta: "OGG  20 KB".into(),
        state: if failed { "failed" } else { "idle" }.into(),
        note: if failed { "FAILED - cannot play" } else { "" }.into(),
        audio: true,
        voice: true,
        play: play.into(),
        progress,
        clock: "0:12 / 0:31".into(),
        speed: "1.5x".into(),
        ..Default::default()
    }]));
    r
}

#[test]
fn an_audio_card_reports_play_speed_and_where_the_bar_was_let_go() {
    audio_card_checks();
}

#[test]
fn an_audio_card_in_a_bubble_does_the_same() {
    bubbles();
    audio_card_checks();
}

/// What a press on an audio card reported: the message, the file, the word and the bar position.
type AudioAct = (String, i32, String, f32);

fn audio_card_checks() {
    use i_slint_backend_testing::AccessibleRole::{Button, Slider};
    {
        let model = Rc::new(VecModel::from(vec![audio_row("playing", 0.25)]));
        let h = start(model.clone());
        let seen: Rc<RefCell<Vec<AudioAct>>> = Rc::default();
        let c = seen.clone();
        h.on_audio_act(move |id, i, what, v| {
            c.borrow_mut()
                .push((id.to_string(), i, what.to_string(), v))
        });
        let opened: Rc<RefCell<Vec<String>>> = Rc::default();
        let o = opened.clone();
        h.on_file_clicked(move |id, i| o.borrow_mut().push(format!("{id}:{i}")));

        click(
            &h,
            &find(&h, Button, "Pause Voice message").expect("the play button"),
        );
        click(
            &h,
            &find(&h, Button, "Speed 1.5x. Press to change").expect("the speed button"),
        );
        {
            let seen = seen.borrow();
            assert_eq!(seen[0], ("m060".to_string(), 0, "toggle".to_string(), 0.0));
            assert_eq!(seen[1].2, "speed");
        }
        // The bar says where it was let go: the middle of it, as a share of its width.
        let bar = find(&h, Slider, "Position of Voice message").expect("the bar");
        click(&h, &bar);
        let last = seen.borrow().last().cloned().unwrap();
        assert_eq!(last.2, "seek");
        assert!((0.4..0.6).contains(&last.3), "seek at {}", last.3);

        // A card that does not play has a bar that does nothing.
        model.set_row_data(0, audio_row("idle", 0.0));
        settle(&h);
        let n = seen.borrow().len();
        click(
            &h,
            &find(&h, Slider, "Position of Voice message").expect("the bar"),
        );
        assert_eq!(seen.borrow().len(), n);

        // A file that cannot be played says so and offers the default app, which is the
        // card's ordinary click.
        model.set_row_data(0, audio_row("failed", 0.0));
        settle(&h);
        assert!(find(&h, Slider, "Position of Voice message").is_none());
        click(
            &h,
            &find(&h, Button, "Open Voice message in the default app").expect("the open button"),
        );
        assert_eq!(opened.borrow().as_slice(), ["m060:0"]);
    }
}

#[test]
fn the_strip_over_another_chat_has_play_stop_and_a_way_back_to_the_message() {
    use i_slint_backend_testing::AccessibleRole::Button;
    let h = start(Rc::new(VecModel::from(rows(0..2))));
    assert!(
        find(&h, Button, "Stop").is_none(),
        "no strip while nothing plays elsewhere"
    );
    h.set_now_on(true);
    h.set_now_who("Alex in Project".into());
    h.set_now_clock("0:07 / 0:30".into());
    h.set_now_playing(true);
    settle(&h);
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let (a, b, c) = (log.clone(), log.clone(), log.clone());
    h.on_now_toggle(move || a.borrow_mut().push("toggle"));
    h.on_now_stop(move || b.borrow_mut().push("stop"));
    h.on_now_show(move || c.borrow_mut().push("show"));
    click(&h, &find(&h, Button, "Pause").expect("pause"));
    click(&h, &find(&h, Button, "Stop").expect("stop"));
    click(
        &h,
        &find(&h, Button, "Playing Alex in Project. Show the message").expect("the words"),
    );
    assert_eq!(log.borrow().as_slice(), ["toggle", "stop", "show"]);
    h.set_now_playing(false);
    settle(&h);
    assert!(find(&h, Button, "Play").is_some(), "paused offers play");
}

#[test]
fn ctrl_v_in_the_box_tells_the_window_to_look_for_a_picture() {
    let h = start(Rc::new(VecModel::default()));
    let pastes = Rc::new(Cell::new(0));
    let p = pastes.clone();
    h.on_paste(move || p.set(p.get() + 1));
    h.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    type_text(&h, "v");
    h.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    assert_eq!(pastes.get(), 1);
    type_text(&h, "v");
    assert_eq!(pastes.get(), 1, "a plain v is just a letter");
    assert_eq!(h.get_draft(), "v");
}

#[test]
fn the_more_button_reports_which_message_it_opens_a_menu_for() {
    use i_slint_backend_testing::AccessibleRole::Button;
    // The toolbar shows on the message the keyboard is on: the app marks the row and the window.
    let model = Rc::new(VecModel::from(rows(0..2)));
    let h = start(model.clone());
    let mut r = model.row_data(1).unwrap();
    r.selected = true;
    model.set_row_data(1, r);
    h.set_selected("m001".into());
    motion(&h);
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = seen.clone();
    h.on_more(move |id, _, _| s.borrow_mut().push(id.to_string()));
    let more = find(&h, Button, "More (copy)").expect("a more button on the selected message");
    click(&h, &more);
    assert_eq!(seen.borrow().as_slice(), ["m001"]);
}

#[test]
fn a_picture_that_loads_in_the_newest_message_keeps_the_view_at_the_bottom() {
    let mut list = rows(0..40);
    list.push(file_row("idle", "Click to load", false));
    let model = Rc::new(VecModel::from(list));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    assert!(h.get_at_bottom());
    let mut loaded = file_row("thumb", "", false);
    if let Some(f) = loaded.files.row_data(0) {
        loaded.files = ModelRc::new(VecModel::from(vec![FileCard {
            thumb_w: 360,
            thumb_h: 280,
            ..f
        }]));
    }
    model.set_row_data(40, loaded);
    settle(&h);
    settle(&h);
    assert!(
        h.get_at_bottom(),
        "the picture grew the last row: the newest message must stay in view"
    );
}

#[test]
fn an_open_list_takes_up_down_tab_enter_and_esc_and_a_closed_one_leaves_them_alone() {
    let h = start(Rc::new(VecModel::default()));
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let moves: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = sent.clone();
    h.on_send(move |t| s.borrow_mut().push(t.to_string()));
    let m = moves.clone();
    h.on_popup_move(move |d| m.borrow_mut().push(format!("move {d}")));
    let m = moves.clone();
    h.on_popup_accept(move || m.borrow_mut().push("accept".into()));
    let m = moves.clone();
    h.on_popup_close(move || m.borrow_mut().push("close".into()));

    type_text(&h, "ab");
    // Closed: Up only moves the cursor, Enter sends.
    press(&h, Key::UpArrow);
    assert!(moves.borrow().is_empty());

    h.set_popup_open(true);
    settle(&h);
    press(&h, Key::UpArrow);
    press(&h, Key::DownArrow);
    press(&h, Key::Tab);
    press(&h, Key::Return);
    press(&h, Key::Escape);
    assert_eq!(
        moves.borrow().as_slice(),
        ["move -1", "move 1", "accept", "accept", "close"]
    );
    assert!(
        sent.borrow().is_empty(),
        "Enter picks while the list is open, it does not send"
    );
    assert_eq!(h.get_draft(), "ab", "Tab adds no character");

    h.set_popup_open(false);
    settle(&h);
    press(&h, Key::Return);
    assert_eq!(sent.borrow().as_slice(), ["ab"]);
}

#[test]
fn the_box_reports_its_cursor_and_puts_it_where_the_app_says() {
    let h = start(Rc::new(VecModel::default()));
    let at: Rc<RefCell<Vec<i32>>> = Rc::default();
    let a = at.clone();
    h.on_cursor(move |p| a.borrow_mut().push(p));
    type_text(&h, "ab");
    settle(&h);
    assert_eq!(
        at.borrow().last(),
        Some(&2),
        "the cursor is after the text typed"
    );
    // The app takes the text and asks for the cursor in the middle: the next letter goes there.
    h.set_draft("hello".into());
    h.set_draft_cursor(2);
    h.set_cursor_token(1);
    settle(&h);
    type_text(&h, "X");
    assert_eq!(h.get_draft(), "heXllo");
}

#[test]
fn the_header_has_search_emoji_and_side_panel_buttons_in_every_chat() {
    use i_slint_backend_testing::AccessibleRole::Button;
    let h = start(Rc::new(VecModel::default()));
    let seen: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let (a, b, c) = (seen.clone(), seen.clone(), seen.clone());
    h.on_find(move || a.borrow_mut().push("find"));
    h.on_panel(move || b.borrow_mut().push("panel"));
    h.on_emoji(move || c.borrow_mut().push("emoji"));
    let search = find(&h, Button, "Search all messages (Ctrl+F)").expect("a search button");
    click(&h, &search);
    let smile = find(&h, Button, "Emoji (Ctrl+E)").expect("an emoji button by the box");
    click(&h, &smile);
    let panel = find(&h, Button, "Show the side panel").expect("a side panel button");
    click(&h, &panel);
    assert_eq!(seen.borrow().as_slice(), ["find", "emoji", "panel"]);
    h.set_group(true);
    settle(&h);
    assert!(
        find(&h, Button, "Show the side panel").is_some(),
        "a group has the same button"
    );
}

/// A jump (direction 3) to row `want` of 300: the view goes to where an average row would be,
/// the rows there are drawn, and the selected one shows itself, wherever it is in the list.
fn jump_shows(want: usize) {
    let model = Rc::new(VecModel::from(rows(0..300)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    let mut r = model.row_data(want).unwrap();
    r.selected = true;
    model.set_row_data(want, r);
    h.set_select_rows(300);
    h.set_select_row(i32::try_from(want).unwrap());
    h.set_select_dir(3);
    h.set_selected(format!("m{want:03}").into());
    for _ in 0..40 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        settle(&h);
    }
    let y = y_of(&h, &format!("m{want:03}")).unwrap_or(-1.0);
    assert!(
        (40.0..500.0).contains(&y),
        "row {want} is not in view: y {y}"
    );
}

/// A second click on a quote whose row is still on screen, with motion off, then the wheel: the
/// reader's scroll wins at once, and the jump does not pull the view back for the next seconds.
#[test]
fn the_wheel_ends_a_repeated_jump_to_a_row_on_screen() {
    let model = Rc::new(VecModel::from(rows(0..300)));
    let h = start(model.clone());
    h.global::<Theme>().set_motion_on(false);
    h.set_pin_token(1);
    settle(&h);
    let want = 295;
    let mut r = model.row_data(want).unwrap();
    r.selected = true;
    model.set_row_data(want, r);
    h.set_select_rows(300);
    h.set_select_row(i32::try_from(want).unwrap());
    h.set_select_dir(3);
    h.set_selected(format!("m{want:03}").into());
    let tick = |h: &Harness| {
        for _ in 0..10 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
            settle(h);
        }
    };
    tick(&h);
    assert!(y_of(&h, "m295").is_some(), "the first jump shows the row");
    // The same quote again: the selection does not change, the token does.
    h.set_jump_token(1);
    settle(&h);
    scroll(&h, 300.0);
    let after_wheel = y_of(&h, "m290");
    tick(&h);
    tick(&h);
    assert_eq!(
        y_of(&h, "m290"),
        after_wheel,
        "the jump pulled the view back"
    );
}

#[test]
fn a_jump_to_a_message_near_the_top_shows_it() {
    jump_shows(5);
}

#[test]
fn a_jump_to_a_message_in_the_middle_shows_it() {
    jump_shows(120);
}

#[test]
fn a_jump_to_the_newest_message_shows_it() {
    jump_shows(299);
}

// ---- the zoom ----

/// The top and bottom of the message list on screen (the biggest scrolling area: the message
/// box has a small one of its own).
fn list_span(h: &Harness) -> (f32, f32) {
    let area = ElementQuery::from_root(h)
        .find_all()
        .into_iter()
        .filter(|e| e.type_name().is_some_and(|t| t == "Flickable"))
        .max_by(|a, b| {
            let (a, b) = (a.size(), b.size());
            (a.width * a.height).total_cmp(&(b.width * b.height))
        })
        .expect("the message list");
    let (p, z) = (area.absolute_position(), area.size());
    (p.y, p.y + z.height)
}

/// The top and bottom of the row of `name` on screen; None when it is not drawn.
fn row_span(h: &Harness, name: &str) -> Option<(f32, f32)> {
    let label = format!("{name}, 10:00");
    ElementQuery::from_root(h)
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .find(|e| {
            e.accessible_label()
                .is_some_and(|l| l == label || l.starts_with(&format!("{label},")))
        })
        .map(|e| {
            (
                e.absolute_position().y,
                e.absolute_position().y + e.size().height,
            )
        })
}

/// A message in the middle of the view is selected, then the zoom goes through `zooms` one after
/// the other: after each the row is wholly inside the list.
fn zoom_keeps_the_selected_row_in_view(zooms: &[f32]) {
    let model = Rc::new(VecModel::from(rows(0..120)));
    let h = start(model.clone());
    h.set_pin_token(1);
    settle(&h);
    for _ in 0..8 {
        scroll(&h, 200.0);
    }
    let (top, bottom) = list_span(&h);
    let middle = (top + bottom) / 2.0;
    let want = (0..120)
        .filter_map(|i| row_span(&h, &format!("m{i:03}")).map(|s| (i, s)))
        .min_by(|a, b| {
            let (da, db) = (
                (a.1 .0 + a.1 .1) / 2.0 - middle,
                (b.1 .0 + b.1 .1) / 2.0 - middle,
            );
            da.abs().total_cmp(&db.abs())
        })
        .map(|(i, _)| i)
        .expect("a row in view");
    let mut r = model.row_data(want).unwrap();
    r.selected = true;
    model.set_row_data(want, r);
    h.set_select_rows(120);
    h.set_select_row(i32::try_from(want).unwrap());
    h.set_select_dir(1);
    h.set_selected(format!("m{want:03}").into());
    settle(&h);
    let name = format!("m{want:03}");
    for z in zooms {
        h.global::<Theme>().set_zoom(*z);
        for _ in 0..20 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
            settle(&h);
        }
        let (top, bottom) = list_span(&h);
        let (y0, y1) = row_span(&h, &name).unwrap_or((-1.0, -1.0));
        assert!(
            y0 >= top - 0.5 && y1 <= bottom + 0.5,
            "zoom {z}: {name} is at {y0}..{y1}, the list shows {top}..{bottom}"
        );
    }
}

#[test]
fn a_zoom_change_keeps_the_selected_message_in_view() {
    zoom_keeps_the_selected_row_in_view(&[2.0, 0.8, 1.5, 1.0]);
}

#[test]
fn a_zoom_change_keeps_the_selected_bubble_in_view() {
    bubbles();
    zoom_keeps_the_selected_row_in_view(&[2.0, 0.8, 1.5, 1.0]);
}

/// A message near the bottom of the view is selected, then `change` alters the row heights (the
/// density, or the message layout): the selected message ends up wholly inside the list again.
fn layout_change_keeps_the_selected_row_in_view(change: fn(&Harness)) {
    let model = Rc::new(VecModel::from(rows(0..120)));
    let h = start(model.clone());
    h.global::<Theme>().set_compact(true);
    h.set_pin_token(1);
    settle(&h);
    for _ in 0..20 {
        scroll(&h, 200.0);
    }
    let (top, bottom) = list_span(&h);
    let want = (0..120)
        .filter_map(|i| row_span(&h, &format!("m{i:03}")).map(|s| (i, s)))
        .filter(|(_, s)| s.0 >= top && s.1 <= bottom)
        .max_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
        .map(|(i, _)| i)
        .expect("a row in view");
    let mut r = model.row_data(want).unwrap();
    r.selected = true;
    model.set_row_data(want, r);
    h.set_select_rows(120);
    h.set_select_row(i32::try_from(want).unwrap());
    h.set_select_dir(-1);
    let name = format!("m{want:03}");
    h.set_selected(name.clone().into());
    settle(&h);
    change(&h);
    for _ in 0..20 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        settle(&h);
    }
    let (top, bottom) = list_span(&h);
    let (y0, y1) = row_span(&h, &name).unwrap_or((-1.0, -1.0));
    assert!(
        y0 >= top - 0.5 && y1 <= bottom + 0.5,
        "{name} is at {y0}..{y1}, the list shows {top}..{bottom}"
    );
}

#[test]
fn a_density_change_keeps_the_selected_message_in_view() {
    layout_change_keeps_the_selected_row_in_view(|h| h.global::<Theme>().set_compact(false));
}

#[test]
fn a_density_change_keeps_the_selected_bubble_in_view() {
    bubbles();
    layout_change_keeps_the_selected_row_in_view(|h| h.global::<Theme>().set_compact(false));
}

#[test]
fn switching_from_bubbles_to_the_list_keeps_the_selected_message_in_view() {
    bubbles();
    layout_change_keeps_the_selected_row_in_view(|h| h.global::<Theme>().set_bubbles(false));
}

#[test]
fn a_zoom_change_keeps_following_the_newest_message() {
    let model = Rc::new(VecModel::from(rows(0..60)));
    let h = start(model);
    h.set_pin_token(1);
    settle(&h);
    assert!(h.get_at_bottom());
    for z in [2.0, 0.8, 1.0] {
        h.global::<Theme>().set_zoom(z);
        motion(&h);
        assert!(
            h.get_at_bottom(),
            "zoom {z}: the newest message is not at the bottom"
        );
    }
}

// ---- the same pane in the bubble layout ----

/// The same checks as above, with the pane in the bubble layout.
macro_rules! in_bubbles {
    ($($name:ident => $test:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                bubbles();
                $test();
            }
        )*
    };
}

in_bubbles! {
    bubbles_start_at_the_newest_and_follow_new_messages_until_you_scroll_up
        => the_list_starts_at_the_newest_and_follows_new_messages_until_you_scroll_up,
    bubbles_ask_for_older_messages_at_the_top_and_a_page_arriving_does_not_ask_again
        => reaching_the_top_asks_for_older_messages_and_a_page_arriving_does_not_ask_again,
    bubbles_keep_the_messages_being_read_in_place_when_rows_arrive_above
        => rows_added_above_the_view_keep_the_messages_being_read_in_place,
    bubbles_scroll_a_selected_message_above_the_view_into_it
        => a_selected_message_above_the_view_is_scrolled_into_it,
    bubbles_give_the_selected_message_its_keys
        => while_a_message_is_selected_its_keys_go_to_the_app_and_leaving_gives_the_box_its_focus_back,
    bubbles_report_the_pointer_on_a_message
        => the_pointer_on_a_message_is_reported_even_over_its_text,
    bubbles_report_which_message_the_more_button_opens
        => the_more_button_reports_which_message_it_opens_a_menu_for,
    bubbles_keep_the_view_at_the_bottom_when_a_picture_loads
        => a_picture_that_loads_in_the_newest_message_keeps_the_view_at_the_bottom,
    bubbles_report_a_click_on_a_file
        => a_file_under_a_message_reports_a_click_and_a_failed_one_offers_the_browser,
    bubbles_jump_to_a_message_near_the_top => a_jump_to_a_message_near_the_top_shows_it,
    bubbles_jump_to_a_message_in_the_middle => a_jump_to_a_message_in_the_middle_shows_it,
    bubbles_jump_to_the_newest_message => a_jump_to_the_newest_message_shows_it,
    bubbles_jump_to_present_when_the_newest_message_is_near
        => jump_to_present_scrolls_when_the_newest_message_is_near,
    bubbles_jump_to_present_when_the_newest_message_is_far
        => jump_to_present_cuts_when_the_newest_message_is_far,
}

/// A message of `who` (the row's sender), yours or not.
fn from(id: &str, who: &str, mine: bool, text: &str) -> MsgRow {
    MsgRow {
        mine,
        sender: who.into(),
        body: StyledText::from_plain_text(text),
        ..row(id)
    }
}

/// Every text element that says `text`, top first.
fn texts(h: &Harness, text: &str) -> Vec<Handle> {
    let mut found: Vec<Handle> = ElementQuery::from_root(h)
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::Text)
        .find_all()
        .into_iter()
        .filter(|e| e.accessible_label().is_some_and(|l| l == text))
        .collect();
    found.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    found
}

#[test]
fn bubbles_put_your_messages_on_the_right_and_the_others_on_the_left() {
    bubbles();
    let h = start(Rc::new(VecModel::from(vec![
        from("m001", "Alex", false, "theirs"),
        from("m002", "You", true, "mine"),
        from("m003", "Alex", false, "theirs again"),
    ])));
    h.set_group(true);
    settle(&h);
    let times = texts(&h, "10:00");
    assert_eq!(times.len(), 3, "the time is on every message");
    let right = |e: &Handle| e.absolute_position().x + e.size().width;
    assert!(
        right(&times[0]) < 300.0 && right(&times[2]) < 300.0,
        "theirs hug the left"
    );
    assert!(
        right(&times[1]) > 560.0 && right(&times[1]) <= 600.0,
        "yours hug the right edge: {}",
        right(&times[1])
    );
}

#[test]
fn only_a_group_names_the_others_above_their_bubbles() {
    bubbles();
    let h = start(Rc::new(VecModel::from(vec![
        from("m001", "Alex", false, "theirs"),
        from("m002", "You", true, "mine"),
    ])));
    assert!(texts(&h, "Alex").is_empty(), "one person: no name needed");
    h.set_group(true);
    settle(&h);
    assert_eq!(texts(&h, "Alex").len(), 1, "a group names the sender");
    assert!(texts(&h, "You").is_empty(), "never your own name");
}

#[test]
fn a_very_long_word_wraps_inside_the_bubble_on_both_sides() {
    use i_slint_backend_testing::AccessibleRole::ListItem;
    bubbles();
    let word = "Supercalifragilisticexpialidocious".repeat(6);
    let h = start(Rc::new(VecModel::from(vec![
        from("m001", "Alex", false, &word),
        from("m002", "You", true, &word),
    ])));
    for t in texts(&h, "10:00") {
        let (p, s) = (t.absolute_position(), t.size());
        assert!(
            p.x >= 0.0 && p.x + s.width <= 600.0,
            "the time stays in the pane: {p:?} {s:?}"
        );
    }
    for r in ElementQuery::from_root(&h)
        .match_accessible_role(ListItem)
        .find_all()
    {
        assert!(r.size().width <= 600.0, "{:?}", r.size());
    }
}

#[test]
fn a_click_on_the_quote_of_a_reply_asks_to_jump_to_the_original() {
    use i_slint_backend_testing::AccessibleRole::Button;
    bubbles();
    let mut quoting = from("m002", "You", true, "answer");
    quoting.reply_id = "m001".into();
    quoting.reply_sender = "Alex".into();
    quoting.reply_text = "the question".into();
    let h = start(Rc::new(VecModel::from(vec![
        from("m001", "Alex", false, "the question"),
        quoting,
    ])));
    let jumps: Rc<RefCell<Vec<String>>> = Rc::default();
    let j = jumps.clone();
    h.on_jump(move |id| j.borrow_mut().push(id.to_string()));
    let quote = find(&h, Button, "Reply to Alex: the question. Go to the message")
        .expect("the quote is a button");
    click(&h, &quote);
    assert_eq!(jumps.borrow().as_slice(), ["m001"]);
}

#[test]
fn a_bubbles_row_still_names_the_sender_the_time_and_the_send_state() {
    use i_slint_backend_testing::AccessibleRole::ListItem;
    bubbles();
    let mut sent = from("m001", "You", true, "mine");
    sent.state = "delivered".into();
    let mut failed = from("m002", "You", true, "lost");
    failed.state = "failed".into();
    failed.fail_reason = "refused".into();
    let h = start(Rc::new(VecModel::from(vec![sent, failed])));
    assert!(find(&h, ListItem, "You, 10:00, Delivered").is_some());
    assert!(find(&h, ListItem, "You, 10:00, not sent: refused").is_some());
}

#[test]
fn the_toolbar_hangs_off_the_bubble_away_from_the_edge_and_stays_in_the_pane() {
    use i_slint_backend_testing::AccessibleRole::Groupbox;
    bubbles();
    let model = Rc::new(VecModel::from(vec![
        from("m001", "Alex", false, "theirs"),
        from("m002", "You", true, "mine"),
    ]));
    let h = start(model.clone());
    for (at, mine) in [(0, false), (1, true)] {
        let mut r = model.row_data(at).unwrap();
        r.selected = true;
        model.set_row_data(at, r.clone());
        h.set_selected(r.id.clone());
        motion(&h);
        let bar = find(&h, Groupbox, "Message actions").expect("the toolbar of the selected row");
        let (p, s) = (bar.absolute_position(), bar.size());
        assert!(
            p.x >= 0.0 && p.x + s.width <= 600.0,
            "inside the pane: {p:?}"
        );
        let text = texts(&h, "10:00")[at].absolute_position().x;
        // Yours: left of the bubble's text. Theirs: right of it.
        assert_eq!(p.x < text, mine, "side of the bubble: {p:?} text at {text}");
        r.selected = false;
        model.set_row_data(at, r);
        h.set_selected("".into());
        motion(&h);
    }
}

/// The WCAG contrast ratio of two opaque colours.
fn contrast(a: slint::Color, b: slint::Color) -> f64 {
    fn lum(c: slint::Color) -> f64 {
        let f = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.red()) + 0.7152 * f(c.green()) + 0.0722 * f(c.blue())
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Everything written on a bubble keeps 4.5:1 on its fill, in light and in dark, and the read
/// check keeps 3:1.
#[test]
fn the_text_on_both_bubble_fills_keeps_its_contrast_in_light_and_dark() {
    let h = start(Rc::new(VecModel::default()));
    let t = h.global::<Theme>();
    for (mode, dark) in [("light", false), ("dark", true)] {
        t.set_mode(mode.into());
        assert_eq!(t.get_dark(), dark);
        let fills = [
            ("yours", t.get_bubble_own()),
            ("theirs", t.get_bubble_other()),
        ];
        let words = [
            ("text", t.get_text()),
            ("text-dim", t.get_text_dim()),
            ("text-faint", t.get_text_faint()),
            ("link", t.get_link()),
            ("danger-text", t.get_danger_text()),
        ];
        for (fill_name, fill) in fills {
            assert_eq!(fill.alpha(), 255, "{fill_name} is opaque");
            for (name, color) in words {
                let c = contrast(color, fill);
                eprintln!("{mode:5} {fill_name:6} {name:12} {c:5.2}");
                assert!(c >= 4.5, "{mode}: {name} on {fill_name} is {c:.2}:1");
            }
            let tick = contrast(t.get_accent(), fill);
            eprintln!("{mode:5} {fill_name:6} {:12} {tick:5.2}", "accent mark");
            assert!(
                tick >= 3.0,
                "{mode}: the read check on {fill_name} is {tick:.2}:1"
            );
        }
        // The quoted message's card sits on the bubble: its two lines of text.
        for (name, color) in [
            ("text-dim", t.get_text_dim()),
            ("text-faint", t.get_text_faint()),
        ] {
            let c = contrast(color, t.get_hover());
            eprintln!("{mode:5} quote  {name:12} {c:5.2}");
            assert!(c >= 4.5, "{mode}: {name} on the quote card is {c:.2}:1");
        }
    }
}
