use super::*;
use crate::app::{tests::complete_navigation, workspace::tests::workspace};
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect};

#[test]
fn periodic_refresh_updates_both_visible_panes_and_f5_targets_only_the_active_one() {
    let root = tempfile::tempdir().unwrap();
    let left = root.path().join("left");
    let right = root.path().join("right");
    std::fs::create_dir(&left).unwrap();
    std::fs::create_dir(&right).unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, left.clone());
    app.toggle_split(&ctx);
    for tab in &mut app.tabs {
        complete_navigation(tab);
    }
    app.tabs[1].navigate(right.clone(), Navigation::Visit);
    complete_navigation(&mut app.tabs[1]);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    std::fs::write(left.join("left-new.txt"), "left").unwrap();
    std::fs::write(right.join("right-new.txt"), "right").unwrap();
    for tab in &mut app.tabs {
        tab.auto_refresh.expire();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while app.tabs.iter().any(|tab| tab.entries.is_empty()) {
        render(&mut app, &ctx, vec![], Modifiers::NONE);
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(app.tabs[0].entries[0].name, "left-new.txt");
    assert_eq!(app.tabs[1].entries[0].name, "right-new.txt");
    std::fs::write(left.join("f5.txt"), "left").unwrap();
    std::fs::write(right.join("f5.txt"), "right").unwrap();
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::F5,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    complete_navigation(&mut app.tabs[app.active]);
    assert_eq!(app.tabs[app.active].entries.len(), 2);
    assert_eq!(app.tabs[1 - app.active].entries.len(), 1);
}

fn render(
    app: &mut Workspace,
    ctx: &egui::Context,
    events: Vec<Event>,
    modifiers: Modifiers,
) -> FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 760.0))),
            time: Some(ctx.input(|i| i.time) + 0.05),
            events,
            modifiers,
            ..Default::default()
        },
        |ctx| app.show(ctx),
    )
}
fn click(app: &mut Workspace, ctx: &egui::Context, position: Pos2) {
    for pressed in [true, false] {
        render(
            app,
            ctx,
            vec![
                Event::PointerMoved(position),
                Event::PointerButton {
                    pos: position,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            Modifiers::NONE,
        );
    }
}
fn points(output: &FullOutput, text: &str) -> Vec<Pos2> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .collect()
}
fn settle(app: &mut Workspace) {
    for tab in &mut app.tabs {
        complete_navigation(tab);
    }
}

#[test]
fn each_pane_reveals_its_own_sidebar_ancestor_without_scrolling_the_other_pane() {
    let root = tempfile::tempdir().unwrap();
    let mount = root.path().join("mounted");
    let child = mount.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.tabs[0].places = vec![(locations::Item::Home, root.path().into())];
    app.tabs[0].sidebar_options.show_volumes = false;
    app.tabs[0].sidebar_options.show_local_shares = false;
    app.tabs[0].sidebar_options.pinned = (0..24)
        .map(|i| locations::Shortcut::new(root.path().join(format!("pin-{i:02}"))))
        .collect();
    app.tabs[0].sidebar_options.network = vec![locations::Shortcut {
        path: mount,
        label: "Test network ancestor".into(),
    }];
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    // Give the right pane the same deterministic Home location.
    app.tabs[right].places = app.tabs[left].places.clone();
    app.tabs[left].navigate(child.clone(), Navigation::Visit);
    settle(&mut app);
    let mut output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    for _ in 0..12 {
        output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    }
    let panes = app.split.as_ref().unwrap().rects.unwrap();
    let visible_label = |output: &FullOutput, label: &str, pane: egui::Rect| {
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let center = text.pos + text.galley.size() * 0.5;
                pane.contains(center) && shape.clip_rect.contains(center)
            }
            _ => false,
        })
    };
    assert!(visible_label(&output, "Test network ancestor", panes[0]));
    assert!(!visible_label(&output, "Test network ancestor", panes[1]));
    let home = locations::Item::Home.label();
    assert!(visible_label(&output, home, panes[1]));
    assert!(!visible_label(&output, home, panes[0]));
    app.tabs[right].navigate(child.clone(), Navigation::Visit);
    app.tabs[left].navigate(root.path().into(), Navigation::Visit);
    settle(&mut app);
    for _ in 0..12 {
        output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    }
    assert!(visible_label(&output, "Test network ancestor", panes[1]));
    assert!(visible_label(&output, home, panes[0]));
    assert_eq!(app.tabs[left].current, root.path());
    assert_eq!(app.tabs[right].current, child);
}

#[test]
fn filter_arrows_enter_only_the_active_panes_results_and_keep_navigating() {
    let root = tempfile::tempdir().unwrap();
    for name in ["match-a.txt", "match-b.txt", "unrelated.txt"] {
        std::fs::write(root.path().join(name), name).unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    app.activate(right, &ctx);
    app.tabs[right].focus_search = true;
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    render(
        &mut app,
        &ctx,
        vec![Event::Text("match".into())],
        Modifiers::NONE,
    );
    let arrow = |key, pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for name in ["match-b.txt", "match-a.txt"] {
        let key = Key::ArrowUp;
        render(&mut app, &ctx, vec![arrow(key, true)], Modifiers::NONE);
        render(&mut app, &ctx, vec![arrow(key, false)], Modifiers::NONE);
        assert_eq!(
            app.tabs[right].selection_cursor,
            Some(root.path().join(name))
        );
        assert!(!ctx.wants_keyboard_input());
    }
    assert_eq!(
        app.tabs[right].selection_cursor,
        Some(root.path().join("match-a.txt"))
    );
    assert_eq!(app.tabs[right].query, "match");
    assert!(app.tabs[left].selected.is_empty());
    assert!(app.tabs[left].query.is_empty());
    assert_eq!(app.active, right);
    assert_eq!(app.tabs[left].current, root.path());
    assert_eq!(app.tabs[right].current, root.path());
}

#[test]
fn session_restores_pane_folders_active_side_and_resized_ratio_after_reordering() {
    let root = tempfile::tempdir().unwrap();
    let folders = ["Left", "Right", "Hidden"].map(|name| root.path().join(name));
    for path in &folders {
        std::fs::create_dir(path).unwrap();
    }
    let file = root.path().join("session.json");
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, folders[0].clone());
    app.session = crate::session::Store::at(Some(file.clone()));
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    app.tabs[right].navigate(folders[1].clone(), Navigation::Visit);
    app.append_tab(folders[2].clone(), &ctx);
    settle(&mut app);
    let right_id = app.tabs[right].tab_id;
    app.reorder_tab(right_id, 0);
    app.activate(0, &ctx);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let panes = app.split.as_ref().unwrap().rects.unwrap();
    let start = egui::pos2(panes[0].right() + 4.0, panes[0].center().y);
    render(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    let end = start + Vec2::new(90.0, 0.0);
    render(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    render(
        &mut app,
        &ctx,
        vec![Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    let original_ratio = app.split.as_ref().unwrap().ratio;
    assert!(original_ratio > 0.55);
    eframe::App::on_exit(&mut app, None);
    drop(app);

    let startup = crate::session::Startup::at(Some(file.clone()), true);
    let saved = startup.saved.unwrap();
    assert_eq!(
        saved.paths().unwrap(),
        vec![
            folders[1].clone(),
            folders[left].clone(),
            folders[2].clone()
        ]
    );
    assert_eq!(saved.split.unwrap().left, 1);
    assert_eq!(saved.split.unwrap().right, 0);
    let ctx = egui::Context::default();
    let mut restored = workspace(&ctx, saved.paths().unwrap()[0].clone());
    restored.session = startup.store;
    restored.restore_tabs(&saved, &ctx);
    assert_eq!(
        restored.tabs.len(),
        3,
        "restoring must not create an extra pane tab"
    );
    settle(&mut restored);
    render(&mut restored, &ctx, vec![], Modifiers::NONE);
    let [left, right] = restored.split_indices().unwrap();
    assert_eq!(restored.tabs[left].current, folders[0]);
    assert_eq!(restored.tabs[right].current, folders[1]);
    assert_eq!(restored.active, right);
    let split = restored.split.as_ref().unwrap();
    assert!((split.ratio - original_ratio).abs() < 0.0001);
    let panes = split.rects.unwrap();
    assert!(
        (panes[0].width() / (panes[0].width() + panes[1].width()) - original_ratio).abs() < 0.001
    );
    assert_eq!(restored.session_state(), saved);
}

#[test]
fn duplicate_pane_folders_restore_and_disabling_or_closing_a_pane_clears_saved_split() {
    for close in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("session.json");
        let ctx = egui::Context::default();
        let mut app = workspace(&ctx, root.path().into());
        app.session = crate::session::Store::at(Some(file.clone()));
        app.toggle_split(&ctx);
        settle(&mut app);
        render(&mut app, &ctx, vec![], Modifiers::NONE);
        let saved = crate::session::State::load(&file).unwrap().unwrap();
        let ctx = egui::Context::default();
        let mut restored = workspace(&ctx, root.path().into());
        restored.session = crate::session::Store::at(Some(file.clone()));
        restored.restore_tabs(&saved, &ctx);
        settle(&mut restored);
        assert_eq!(restored.tabs.len(), 2);
        assert!(restored.split.is_some());
        assert_ne!(restored.tabs[0].tab_id, restored.tabs[1].tab_id);
        if close {
            restored.close_tab(1, &ctx);
        } else {
            restored.toggle_split(&ctx);
        }
        render(&mut restored, &ctx, vec![], Modifiers::NONE);
        let saved = crate::session::State::load(&file).unwrap().unwrap();
        assert!(saved.split.is_none());
        assert_eq!(saved.tabs.len(), if close { 1 } else { 2 });
        let ctx = egui::Context::default();
        let mut reopened = workspace(&ctx, root.path().into());
        reopened.restore_tabs(&saved, &ctx);
        assert!(reopened.split.is_none());
    }
}

#[test]
fn toolbar_opens_two_equal_independent_panes_and_toggles_back_without_losing_folders() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("Child");
    std::fs::create_dir(&child).unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    let _ = render(&mut app, &ctx, vec![], Modifiers::NONE);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    let glyph = icons::glyph(Icon::SplitView.default_name())
        .unwrap()
        .character()
        .to_string();
    click(&mut app, &ctx, points(&output, &glyph)[0]);
    settle(&mut app);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    assert!(app.split.is_some());
    let [left, right] = app.split_indices().unwrap();
    assert_eq!(app.tabs[left].current, app.tabs[right].current);
    let rects = app.split.as_ref().unwrap().rects.unwrap();
    assert!((rects[0].width() - rects[1].width()).abs() < 1.0);
    let names = points(&output, "Child");
    assert_eq!(names.len(), 2, "both panes render their folder listing");
    let right_name = *names.iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    click(
        &mut app,
        &ctx,
        egui::pos2(rects[1].right() - 90.0, rects[1].top() + 20.0),
    );
    render(
        &mut app,
        &ctx,
        vec![Event::Text("missing".into())],
        Modifiers::NONE,
    );
    assert_eq!(app.tabs[right].query, "missing");
    assert!(app.tabs[left].query.is_empty());
    app.tabs[right].query.clear();
    click(&mut app, &ctx, right_name);
    assert_eq!(app.active, right);
    assert!(app.tabs[right].selected.contains(&child));
    assert!(app.tabs[left].selected.is_empty());
    app.tabs[right].navigate(child.clone(), Navigation::Visit);
    settle(&mut app);
    assert_eq!(app.tabs[left].current, root.path());
    assert_eq!(app.tabs[right].current, child);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    click(&mut app, &ctx, points(&output, &glyph)[0]);
    assert!(app.split.is_none());
    assert_eq!(app.tabs[app.active].current, child);
    assert_eq!(app.tabs[left].current, root.path());
}

#[test]
fn both_panes_render_all_views_without_crossing_the_divider_in_both_themes() {
    for dark in [false, true] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("one.txt"), "data").unwrap();
        let ctx = egui::Context::default();
        let mut app = workspace(&ctx, root.path().into());
        app.tabs[0].dark = dark;
        app.toggle_split(&ctx);
        settle(&mut app);
        for view in [View::Details, View::List, View::Icons] {
            for tab in &mut app.tabs {
                tab.view = view;
            }
            render(&mut app, &ctx, vec![], Modifiers::NONE);
            let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
            let rects = app.split.as_ref().unwrap().rects.unwrap();
            let background = ctx.style().visuals.panel_fill;
            assert_eq!(background.a(), 255);
            for rect in rects {
                assert!(
                    output.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Rect(paint)
                        if paint.fill == background
                            && paint.rect.contains_rect(rect)
                            && shape.clip_rect.contains(rect.center()))
                    }),
                    "each pane needs an opaque background from the selected theme"
                );
            }
            let names = points(&output, "one.txt");
            assert_eq!(names.len(), 2);
            assert!(rects[0].contains(names[0]));
            assert!(rects[1].contains(names[1]));
        }
    }
}

#[test]
fn splitter_resizes_and_tab_reordering_and_closing_preserve_valid_pane_ids() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let split = app.split.as_ref().unwrap();
    let old_ids = [split.left, split.right];
    let rects = split.rects.unwrap();
    let start = egui::pos2(rects[0].right() + 4.0, rects[0].center().y);
    render(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    let end = start + Vec2::new(100.0, 0.0);
    render(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    render(
        &mut app,
        &ctx,
        vec![Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(app.split.as_ref().unwrap().ratio > 0.55);
    app.reorder_tab(old_ids[0], app.tabs.len());
    assert_eq!(app.split.as_ref().unwrap().left, old_ids[0]);
    let index = app
        .tabs
        .iter()
        .position(|tab| tab.tab_id == old_ids[1])
        .unwrap();
    app.close_tab(index, &ctx);
    assert!(app.split.is_none());
    assert_eq!(app.tabs.len(), 1);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
}

#[test]
fn each_pane_has_its_own_sidebar_that_navigates_only_that_pane() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("Other");
    std::fs::create_dir(&target).unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    let sidebar = &mut app.tabs[0].sidebar_options;
    sidebar.visible.clear();
    sidebar.show_trash = false;
    sidebar.show_local_shares = false;
    sidebar.show_network = false;
    sidebar.pinned = vec![locations::Shortcut {
        path: target.clone(),
        label: "Destination shortcut".into(),
    }];
    app.toggle_split(&ctx);
    settle(&mut app);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    let [left, right] = app.split_indices().unwrap();
    let rects = app.split.as_ref().unwrap().rects.unwrap();
    let shortcuts = points(&output, "Destination shortcut");
    assert_eq!(shortcuts.len(), 2);
    assert!(rects[0].contains(shortcuts[0]));
    assert!(rects[1].contains(shortcuts[1]));
    click(&mut app, &ctx, shortcuts[1]);
    settle(&mut app);
    assert_eq!(app.active, right);
    assert_eq!(app.tabs[right].current, target);
    assert_eq!(app.tabs[left].current, root.path());
}

#[test]
fn keyboard_copy_paste_and_file_drag_work_between_the_two_visible_panes() {
    for drag in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Source");
        let target = root.path().join("Target");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&target).unwrap();
        let file = source.join("report.txt");
        std::fs::write(&file, "content").unwrap();
        let ctx = egui::Context::default();
        let mut app = workspace(&ctx, source.clone());
        app.toggle_split(&ctx);
        let [left, right] = app.split_indices().unwrap();
        settle(&mut app);
        app.tabs[right].navigate(target.clone(), Navigation::Visit);
        settle(&mut app);
        render(&mut app, &ctx, vec![], Modifiers::NONE);
        let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
        let from = points(&output, "report.txt")[0];
        let rects = app.split.as_ref().unwrap().rects.unwrap();
        let to = rects[1].center_bottom() - Vec2::new(0.0, 80.0);
        if drag {
            click(&mut app, &ctx, from);
            render(
                &mut app,
                &ctx,
                vec![
                    Event::PointerMoved(from),
                    Event::PointerButton {
                        pos: from,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                Modifiers::NONE,
            );
            render(
                &mut app,
                &ctx,
                vec![Event::PointerMoved(from + Vec2::new(14.0, 0.0))],
                Modifiers::NONE,
            );
            render(
                &mut app,
                &ctx,
                vec![Event::PointerMoved(to)],
                Modifiers::NONE,
            );
            render(
                &mut app,
                &ctx,
                vec![Event::PointerButton {
                    pos: to,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                Modifiers::NONE,
            );
            assert!(app.tabs[app.active].has_drop_choice());
            let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
            click(&mut app, &ctx, points(&output, "Mover")[0]);
        } else {
            click(&mut app, &ctx, from);
            let command = Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            };
            let key = |key| Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: command,
            };
            render(&mut app, &ctx, vec![key(Key::C)], command);
            click(&mut app, &ctx, to);
            assert_eq!(app.active, right);
            render(&mut app, &ctx, vec![key(Key::V)], command);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while app.tabs.iter().any(Explorer::busy) {
            for tab in &mut app.tabs {
                tab.poll();
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            std::fs::read_to_string(target.join("report.txt")).unwrap(),
            "content"
        );
        assert_eq!(file.exists(), !drag, "drag moves; Ctrl+C/Ctrl+V copies");
        assert_eq!(app.tabs[left].current, source);
        assert_eq!(app.tabs[right].current, target);
    }
}

#[test]
fn copying_then_right_clicking_blank_space_in_the_other_pane_offers_paste_in_every_view() {
    for view in [View::Details, View::List, View::Icons] {
        for source_side in [0, 1] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("Source");
            let target = root.path().join("Target");
            std::fs::create_dir(&source).unwrap();
            std::fs::create_dir(&target).unwrap();
            let file = source.join("clipboard.txt");
            std::fs::write(&file, "copied content").unwrap();
            std::fs::write(target.join("existing.txt"), "existing content").unwrap();
            let ctx = egui::Context::default();
            let mut app = workspace(&ctx, source.clone());
            app.toggle_split(&ctx);
            settle(&mut app);
            let indices = app.split_indices().unwrap();
            let destination = indices[1 - source_side];
            app.tabs[destination].navigate(target.clone(), Navigation::Visit);
            settle(&mut app);
            for tab in &mut app.tabs {
                tab.view = view;
            }
            render(&mut app, &ctx, vec![], Modifiers::NONE);
            let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
            click(&mut app, &ctx, points(&output, "clipboard.txt")[0]);
            let command = Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            };
            render(
                &mut app,
                &ctx,
                vec![Event::Key {
                    key: Key::C,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: command,
                }],
                command,
            );
            let rect = app.split.as_ref().unwrap().rects.unwrap()[1 - source_side];
            let empty = egui::pos2(rect.right() - 80.0, rect.top() + 260.0);
            for pressed in [true, false] {
                render(
                    &mut app,
                    &ctx,
                    vec![
                        Event::PointerMoved(empty),
                        Event::PointerButton {
                            pos: empty,
                            button: PointerButton::Secondary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    Modifiers::NONE,
                );
            }
            assert_eq!(app.active, destination);
            let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
            let paste = points(&output, "Colar");
            assert_eq!(paste.len(), 1, "blank-space menu must offer Paste");
            click(&mut app, &ctx, paste[0]);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while app.tabs.iter().any(Explorer::busy) {
                for tab in &mut app.tabs {
                    tab.poll();
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(
                std::fs::read_to_string(target.join("clipboard.txt")).unwrap(),
                "copied content"
            );
            assert_eq!(std::fs::read_to_string(file).unwrap(), "copied content");
        }
    }
}

#[test]
fn escape_in_the_other_pane_cancels_cut_and_restores_both_folder_views() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("cut.txt");
    std::fs::write(&file, "preserved").unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    click(&mut app, &ctx, points(&output, "cut.txt")[0]);
    let command = Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::X,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: command,
        }],
        command,
    );
    let faded = render(&mut app, &ctx, vec![], Modifiers::NONE);
    let alphas = |output: &FullOutput| {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "cut.txt" => {
                    Some(text.fallback_color.a())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(alphas(&faded).iter().all(|a| *a < 200));
    let rect = app.split.as_ref().unwrap().rects.unwrap()[1];
    click(
        &mut app,
        &ctx,
        egui::pos2(rect.right() - 80.0, rect.top() + 260.0),
    );
    assert_eq!(app.active, app.split_indices().unwrap()[1]);
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(
        app.tabs
            .iter()
            .all(|tab| tab.file_clipboard.is_none() && !tab.can_paste())
    );
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    assert_eq!(alphas(&output), vec![255, 255]);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "preserved");
}

#[test]
fn escape_does_not_clear_the_clipboard_of_an_already_started_move_in_another_pane() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("Source");
    let target = root.path().join("Target");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&target).unwrap();
    let file = source.join("conflict.txt");
    std::fs::write(&file, "source").unwrap();
    std::fs::write(target.join("conflict.txt"), "target").unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, source);
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    app.tabs[left].selected.insert(file.clone());
    app.tabs[left].capture_files(file_ops::Mode::Cut, &ctx);
    app.share();
    let clipboard = app.tabs[left].file_clipboard.clone().unwrap();
    app.tabs[right].start_file_transfer(clipboard.clone(), target.clone(), &ctx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while app.tabs[right].transfer_conflict.is_none() {
        app.tabs[right].poll();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(app.tabs[left].file_clipboard.as_ref() == Some(&clipboard));
    assert!(app.tabs[right].active_transfer.is_some());
    app.tabs[right].cancel_transfer();
    while app.tabs[right].active_transfer.is_some() {
        app.tabs[right].poll();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(std::fs::read_to_string(file).unwrap(), "source");
    assert_eq!(
        std::fs::read_to_string(target.join("conflict.txt")).unwrap(),
        "target"
    );
}

#[test]
fn space_previews_the_selected_file_from_the_active_pane() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("Left");
    let b = root.path().join("Right");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    std::fs::write(a.join("left.txt"), "LEFT CONTENT").unwrap();
    std::fs::write(b.join("right.txt"), "RIGHT CONTENT").unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, a);
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    app.tabs[right].navigate(b, Navigation::Visit);
    settle(&mut app);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    click(&mut app, &ctx, points(&output, "left.txt")[0]);
    click(&mut app, &ctx, points(&output, "right.txt")[0]);
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(app.tabs[right].preview.is_some());
    assert!(app.tabs[left].preview.is_none());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
        if !points(&output, "RIGHT CONTENT").is_empty() {
            assert!(points(&output, "LEFT CONTENT").is_empty());
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(app.tabs[right].preview.is_none());
}

#[test]
fn typing_selects_names_only_in_the_active_pane_and_resets_when_switching_panes() {
    let root = tempfile::tempdir().unwrap();
    for name in ["Alpha", "Beta"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    app.activate(right, &ctx);
    render(
        &mut app,
        &ctx,
        vec![Event::Text("b".into())],
        Modifiers::NONE,
    );
    assert_eq!(
        app.tabs[right].selection_cursor,
        Some(root.path().join("Beta"))
    );
    assert!(app.tabs[left].selected.is_empty());
    app.activate(left, &ctx);
    render(
        &mut app,
        &ctx,
        vec![Event::Text("a".into())],
        Modifiers::NONE,
    );
    assert_eq!(
        app.tabs[left].selection_cursor,
        Some(root.path().join("Alpha"))
    );
    assert_eq!(
        app.tabs[right].selection_cursor,
        Some(root.path().join("Beta"))
    );
    app.activate(right, &ctx);
    render(
        &mut app,
        &ctx,
        vec![Event::Text("a".into())],
        Modifiers::NONE,
    );
    assert_eq!(
        app.tabs[right].selection_cursor,
        Some(root.path().join("Alpha"))
    );
    assert!(
        app.tabs
            .iter()
            .all(|tab| tab.current == root.path() && tab.query.is_empty())
    );
}

#[test]
fn enter_opens_the_selected_folder_only_in_the_active_pane() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Jander");
    std::fs::create_dir(&folder).unwrap();
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    app.activate(left, &ctx);
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    render(
        &mut app,
        &ctx,
        vec![Event::Text("jand".into())],
        Modifiers::NONE,
    );
    assert_eq!(app.tabs[left].selection_cursor, Some(folder.clone()));
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    settle(&mut app);
    assert_eq!(app.tabs[left].current, folder);
    assert_eq!(app.tabs[right].current, root.path());
}

#[test]
fn ctrl_a_and_mouse_paint_selection_stay_in_the_active_pane() {
    let root = tempfile::tempdir().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.path().join(name), "unchanged").unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = workspace(&ctx, root.path().into());
    app.toggle_split(&ctx);
    settle(&mut app);
    let [left, right] = app.split_indices().unwrap();
    render(&mut app, &ctx, vec![], Modifiers::NONE);
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    click(&mut app, &ctx, points(&output, "c.txt")[1]);
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl,
        }],
        ctrl,
    );
    assert_eq!(app.active, right);
    assert_eq!(app.tabs[right].selected.len(), 3);
    assert!(app.tabs[left].selected.is_empty());
    let output = render(&mut app, &ctx, vec![], Modifiers::NONE);
    let start = points(&output, "a.txt")[0];
    let end = points(&output, "b.txt")[0];
    render(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        Modifiers::NONE,
    );
    render(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(end)],
        Modifiers::NONE,
    );
    let foreign = points(&output, "a.txt")[1];
    render(
        &mut app,
        &ctx,
        vec![Event::PointerMoved(foreign)],
        Modifiers::NONE,
    );
    assert_eq!(app.active, left);
    assert_eq!(app.tabs[right].selected.len(), 3);
    assert_eq!(
        app.tabs[left].selected,
        BTreeSet::from([root.path().join("a.txt"), root.path().join("b.txt")])
    );
    render(
        &mut app,
        &ctx,
        vec![Event::PointerButton {
            pos: foreign,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
    );
    assert!(app.tabs[left].pointer_selection.is_none() && !app.tabs[left].has_drop_choice());
}
