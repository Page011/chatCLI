//! The message pane on the testing backend: sending with Enter, and how the list scrolls.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use i_slint_backend_testing::ElementQuery;
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, StyledText, VecModel};

include!(concat!(env!("OUT_DIR"), "/harness.rs"));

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
    range.map(|i| row(&format!("m{i:03}"))).collect()
}

/// Lets timers and change handlers run and draws a frame: the list lays out its rows when it is
/// drawn, as it does in the real window.
fn settle(h: &Harness) {
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        h.window().take_snapshot().expect("a headless frame");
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

#[test]
fn while_a_message_is_selected_the_keys_act_on_it_and_leaving_gives_the_box_its_focus_back() {
    let h = start(Rc::new(VecModel::from(rows(0..3))));
    let actions: Rc<RefCell<Vec<String>>> = Rc::default();
    let moves: Rc<RefCell<Vec<String>>> = Rc::default();
    let (a, m) = (actions.clone(), moves.clone());
    h.on_action(move |id, w| a.borrow_mut().push(format!("{id}:{w}")));
    h.on_select_move(move |d| m.borrow_mut().push(d.to_string()));
    let exits = Rc::new(Cell::new(0));
    let e = exits.clone();
    h.on_select_exit(move || e.set(e.get() + 1));

    h.set_selected("m001".into());
    settle(&h);
    press(&h, Key::UpArrow);
    press(&h, Key::DownArrow);
    for c in ["r", "e", "c", "x"] {
        type_text(&h, c);
    }
    press(&h, Key::Delete);
    press(&h, Key::Escape);
    assert_eq!(moves.borrow().as_slice(), ["-1", "1"]);
    assert_eq!(
        actions.borrow().as_slice(),
        [
            "m001:reply",
            "m001:react",
            "m001:edit",
            "m001:delete",
            "m001:delete"
        ]
    );
    assert_eq!(exits.get(), 1);
    assert_eq!(h.get_draft(), "", "the keys did not type into the box");

    // The app clears the selection: typing goes into the box again.
    h.set_selected("".into());
    settle(&h);
    type_text(&h, "ok");
    assert_eq!(h.get_draft(), "ok");
}

#[test]
fn esc_in_the_box_cancels_a_waiting_reply_and_otherwise_goes_on_up() {
    let h = start(Rc::new(VecModel::from(rows(0..2))));
    let cancels = Rc::new(Cell::new(0));
    let c = cancels.clone();
    h.on_cancel_target(move || c.set(c.get() + 1));
    press(&h, Key::Escape);
    assert_eq!(cancels.get(), 0, "nothing waits: Esc is not the box's");
    h.set_target("reply".into());
    settle(&h);
    press(&h, Key::Escape);
    assert_eq!(cancels.get(), 1);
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
