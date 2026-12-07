use super::*;
use crate::app::tests::{complete_navigation, folder_frame, text_center};
use egui::{Event as InputEvent, Modifiers, PointerButton};
use std::fs;

fn force(app: &mut Explorer, ctx: &egui::Context) {
    app.periodic_refresh(ctx);
    app.auto_refresh.due = Instant::now();
    app.periodic_refresh(ctx);
}

fn finish(app: &mut Explorer, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while app.auto_refresh.pending {
        app.poll();
        app.periodic_refresh(ctx);
        assert!(Instant::now() < deadline, "periodic read did not finish");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish_search(app: &mut Explorer) {
    app.update_search();
    let deadline = Instant::now() + Duration::from_secs(4);
    while app.recursive_search.running() {
        app.update_search();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
}

fn mouse_click(
    app: &mut Explorer,
    ctx: &egui::Context,
    position: egui::Pos2,
    button: PointerButton,
) -> egui::FullOutput {
    for pressed in [true, false] {
        folder_frame(
            app,
            ctx,
            vec![
                InputEvent::PointerMoved(position),
                InputEvent::PointerButton {
                    pos: position,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    folder_frame(app, ctx, vec![])
}

#[test]
fn periodic_read_detects_external_changes_without_loading_or_changing_browsing_state() {
    let root = tempfile::tempdir().unwrap();
    let kept = root.path().join("kept.txt");
    let removed = root.path().join("removed.txt");
    fs::write(&kept, "old").unwrap();
    fs::write(&removed, "removed").unwrap();
    let ctx = egui::Context::default();
    let mut app = Explorer::with_context(&ctx, root.path().into());
    complete_navigation(&mut app);
    app.selected = BTreeSet::from([kept.clone(), removed.clone()]);
    app.selection_anchor = Some(kept.clone());
    app.selection_cursor = Some(kept.clone());
    app.item_scale = 1.4;
    app.descending = true;
    let layout = app.current_layout();
    let history = app.history.clone();
    let address = app.address.clone();
    fs::write(&kept, "changed outside explorer").unwrap();
    fs::rename(&removed, root.path().join("renamed.txt")).unwrap();
    fs::write(root.path().join("created.txt"), "new").unwrap();
    app.periodic_refresh(&ctx);
    assert!(!app.auto_refresh.pending, "the interval has not elapsed");
    assert!(app.auto_refresh.due > Instant::now());
    force(&mut app, &ctx);
    let generation = app.auto_refresh.generation;
    app.periodic_refresh(&ctx);
    assert_eq!(app.auto_refresh.generation, generation);
    assert!(app.auto_refresh.pending && !app.loading);
    finish(&mut app, &ctx);
    assert_eq!(app.entries.len(), 3);
    assert_eq!(
        app.entries.iter().find(|e| e.path == kept).unwrap().size,
        Some(24)
    );
    assert!(app.entries.iter().any(|e| e.name == "renamed.txt"));
    assert_eq!(app.selected, BTreeSet::from([kept.clone()]));
    assert_eq!(app.selection_cursor, Some(kept.clone()));
    assert_eq!(app.selection_anchor, Some(kept));
    assert_eq!(app.history, history);
    assert_eq!(app.address, address);
    assert!(app.current_layout() == layout);
    assert!(!app.reveal_selection && app.notice_toasts.is_empty());
}

#[test]
fn pending_updates_wait_for_dialogs_and_pointer_release_and_ignore_old_navigation() {
    let root = tempfile::tempdir().unwrap();
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let ctx = egui::Context::default();
    let mut app = Explorer::with_context(&ctx, root.path().into());
    complete_navigation(&mut app);
    force(&mut app, &ctx);
    let generation = app.auto_refresh.generation;
    fs::write(root.path().join("new.txt"), "new").unwrap();
    app.auto_refresh
        .receive(generation, filesystem::read_directory(root.path()));
    app.new_folder = Some("typing".into());
    app.periodic_refresh(&ctx);
    assert!(app.auto_refresh.ready.is_some());
    assert!(!app.entries.iter().any(|e| e.name == "new.txt"));
    app.new_folder = None;
    folder_frame(
        &mut app,
        &ctx,
        vec![InputEvent::PointerButton {
            pos: egui::pos2(700.0, 500.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    app.periodic_refresh(&ctx);
    assert!(app.auto_refresh.ready.is_some());
    folder_frame(
        &mut app,
        &ctx,
        vec![InputEvent::PointerButton {
            pos: egui::pos2(700.0, 500.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    folder_frame(&mut app, &ctx, vec![]);
    app.periodic_refresh(&ctx);
    assert!(app.entries.iter().any(|e| e.name == "new.txt"));
    app.navigate(other.clone(), Navigation::Visit);
    complete_navigation(&mut app);
    app.auto_refresh
        .receive(generation, filesystem::read_directory(root.path()));
    app.periodic_refresh(&ctx);
    assert_eq!(app.current, other);
    assert!(app.entries.is_empty() && app.auto_refresh.ready.is_none());
}

#[test]
fn recursive_search_refresh_keeps_results_until_new_descendant_snapshot_is_complete() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("sub")).unwrap();
    let old = root.path().join("sub/match-old.txt");
    fs::write(&old, "old").unwrap();
    let ctx = egui::Context::default();
    let mut app = Explorer::with_context(&ctx, root.path().into());
    complete_navigation(&mut app);
    app.query = "match".into();
    finish_search(&mut app);
    app.selected.insert(old.clone());
    fs::remove_file(&old).unwrap();
    let new = root.path().join("sub/match-new.txt");
    fs::write(&new, "new").unwrap();
    force(&mut app, &ctx);
    finish(&mut app, &ctx);
    assert_eq!(
        app.entries[0].path, old,
        "no interim empty/root-only listing"
    );
    finish_search(&mut app);
    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].path, new);
    assert_eq!(app.query, "match");
    assert!(app.selected.is_empty());
    app.selected.insert(new.clone());
    app.selection_cursor = Some(new.clone());
    app.refresh();
    complete_navigation(&mut app);
    finish_search(&mut app);
    assert_eq!(app.selected, BTreeSet::from([new.clone()]));
    assert_eq!(app.selection_cursor, Some(new));
    app.query.clear();
    app.update_search();
    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].name, "sub");
}

#[test]
fn periodic_refresh_preserves_the_scrolled_viewport() {
    let root = tempfile::tempdir().unwrap();
    for index in 0..80 {
        fs::write(root.path().join(format!("item-{index:03}.txt")), "kept").unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = Explorer::with_context(&ctx, root.path().into());
    complete_navigation(&mut app);
    folder_frame(&mut app, &ctx, vec![]);
    folder_frame(
        &mut app,
        &ctx,
        vec![
            InputEvent::PointerMoved(egui::pos2(400.0, 400.0)),
            InputEvent::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, -450.0),
                modifiers: Modifiers::NONE,
            },
        ],
    );
    for _ in 0..20 {
        folder_frame(&mut app, &ctx, vec![]);
    }
    let before = folder_frame(&mut app, &ctx, vec![]);
    let (label, position) = (10..60)
        .find_map(|i| {
            let label = format!("item-{i:03}.txt");
            text_center(&before, &label)
                .filter(|p| p.y > 200.0 && p.y < 650.0)
                .map(|p| (label, p))
        })
        .expect("scrolled rows are visible");
    app.selected.insert(root.path().join(&label));
    fs::write(root.path().join("zzz-new.txt"), "new").unwrap();
    force(&mut app, &ctx);
    finish(&mut app, &ctx);
    let after = folder_frame(&mut app, &ctx, vec![]);
    let updated = text_center(&after, &label).expect("same row remains visible");
    assert!(
        (updated.y - position.y).abs() < 1.0,
        "refresh must not reset scroll"
    );
    assert!(app.selected.contains(&root.path().join(label)));
    assert!(text_center(&after, "Carregando pasta…").is_none());
}

#[test]
fn errors_keep_the_last_listing_back_off_and_do_not_repeat_the_same_toast() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("kept.txt"), "kept").unwrap();
    let ctx = egui::Context::default();
    let mut app = Explorer::with_context(&ctx, root.path().into());
    complete_navigation(&mut app);
    fs::remove_dir_all(root.path()).unwrap();
    force(&mut app, &ctx);
    finish(&mut app, &ctx);
    assert_eq!(app.entries[0].name, "kept.txt");
    assert_eq!(app.notice_toasts.len(), 1);
    assert!(app.auto_refresh.due > Instant::now() + Duration::from_secs(20));
    force(&mut app, &ctx);
    finish(&mut app, &ctx);
    assert_eq!(app.notice_toasts.len(), 1);
}

#[test]
fn current_folder_context_menu_and_f5_both_refresh_in_all_views() {
    for view in [View::Details, View::List, View::Icons] {
        let root = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = Explorer::with_context(&ctx, root.path().into());
        complete_navigation(&mut app);
        app.view = view;
        folder_frame(&mut app, &ctx, vec![]);
        let out = mouse_click(
            &mut app,
            &ctx,
            egui::pos2(700.0, 500.0),
            PointerButton::Secondary,
        );
        let refresh = text_center(&out, "Atualizar").expect("regular folders offer Refresh");
        assert!(text_center(&out, "F5").is_some());
        fs::write(root.path().join("menu.txt"), "new").unwrap();
        mouse_click(&mut app, &ctx, refresh, PointerButton::Primary);
        complete_navigation(&mut app);
        assert!(app.entries.iter().any(|e| e.name == "menu.txt"));
        fs::write(root.path().join("shortcut.txt"), "new").unwrap();
        crate::app::tests::frame(
            &mut app,
            &ctx,
            1180.0,
            vec![InputEvent::Key {
                key: Key::F5,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            |app, ui| {
                app.shortcuts(ui.ctx());
                ui.min_rect()
            },
        );
        complete_navigation(&mut app);
        assert!(app.entries.iter().any(|e| e.name == "shortcut.txt"));
    }
}
