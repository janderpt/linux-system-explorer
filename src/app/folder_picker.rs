use super::*;
use std::{fs, io};

type FolderResult = (PathBuf, io::Result<Entries>);

#[derive(Default)]
struct Entries {
    folders: Vec<PathBuf>,
    images: Vec<PathBuf>,
}

pub(super) struct FolderPicker {
    current: PathBuf,
    entries: Entries,
    pub(super) choose_image: bool,
    selected_image: Option<PathBuf>,
    query: String,
    focus_query: bool,
    loading: bool,
    readable: bool,
    error: Option<String>,
    requests: Sender<PathBuf>,
    results: Receiver<FolderResult>,
}

impl FolderPicker {
    fn new(initial: PathBuf, show_hidden: bool, choose_image: bool, ctx: &egui::Context) -> Self {
        let (requests, incoming) = mpsc::channel::<PathBuf>();
        let (sender, results) = mpsc::channel();
        let context = ctx.clone();
        let locale = crate::i18n::current();
        thread::spawn(move || {
            crate::i18n::set_locale(locale);
            while let Ok(path) = incoming.recv() {
                let result = list_entries(&path, show_hidden, choose_image);
                if sender.send((path, result)).is_err() {
                    break;
                }
                context.request_repaint();
            }
        });
        let mut picker = Self {
            current: initial.clone(),
            entries: Entries::default(),
            choose_image,
            selected_image: None,
            query: String::new(),
            focus_query: choose_image,
            loading: false,
            readable: false,
            error: None,
            requests,
            results,
        };
        picker.navigate(initial);
        picker
    }

    fn navigate(&mut self, path: PathBuf) {
        if self.loading {
            return;
        }
        if self.requests.send(path).is_ok() {
            self.loading = true;
            self.error = None;
        } else {
            self.error = Some(crate::i18n::tr("O serviço de leitura foi encerrado.").into());
        }
    }

    fn poll(&mut self) {
        while let Ok((path, result)) = self.results.try_recv() {
            self.loading = false;
            match result {
                Ok(entries) => {
                    if self.current != path {
                        self.query.clear();
                        self.focus_query = self.choose_image;
                    }
                    self.current = path;
                    self.entries = entries;
                    self.selected_image = None;
                    self.readable = true;
                }
                Err(error) => {
                    self.error = Some(crate::i18n::message(
                        "Não foi possível abrir {}: {error}",
                        &[(path.display()).to_string(), (error).to_string()],
                    ))
                }
            }
        }
    }
}

fn list_entries(path: &Path, show_hidden: bool, choose_image: bool) -> io::Result<Entries> {
    let mut entries = Entries::default();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !show_hidden && entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        // Follow directory links for navigation; preserve the original path in the selection.
        let path = entry.path();
        if path.is_dir() {
            entries.folders.push(path);
        } else if choose_image
            && path.to_str().is_some()
            && crate::image_ops::supported(&path)
            && path.is_file()
        {
            entries.images.push(path);
        }
    }
    for paths in [&mut entries.folders, &mut entries.images] {
        paths.sort_by_cached_key(|path| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
        });
    }
    Ok(entries)
}

impl Explorer {
    pub(super) fn cancel_address_edit(&mut self, ctx: &egui::Context) {
        self.editing_address = false;
        self.focus_address = false;
        self.address = self.display_address(self.location());
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
    }

    pub(super) fn open_folder_picker(&mut self, ctx: &egui::Context) {
        // Retain exact bytes for an unchanged non-UTF-8 address.
        let initial = if self.address == self.display_address(self.location()) {
            self.location().to_owned()
        } else {
            self.expand_address()
        };
        let initial = if crate::trashbin::is_location(&initial)
            || crate::applications::menu::is_location(&initial)
        {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        } else {
            initial
        };
        self.folder_picker = Some(FolderPicker::new(initial, self.show_hidden, false, ctx));
    }

    pub(super) fn open_background_picker(&mut self, candidate: Option<&str>, ctx: &egui::Context) {
        let initial = candidate
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .and_then(Path::parent)
            .filter(|path| {
                !crate::trashbin::is_location(path) && !crate::applications::menu::is_location(path)
            })
            .map(Path::to_owned)
            .or_else(dirs::picture_dir)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        self.folder_picker = Some(FolderPicker::new(initial, self.show_hidden, true, ctx));
    }

    pub(super) fn folder_picker_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut picker) = self.folder_picker.take() else {
            return;
        };
        picker.poll();
        let mut destination = None;
        let mut accept = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("folder_picker")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(350.0, 680.0));
            ui.spacing_mut().interact_size.y = 32.0;
            ui.heading(crate::i18n::tr(if picker.choose_image {
                "Selecionar imagem de fundo"
            } else {
                "Selecionar pasta"
            }));
            if !picker.choose_image {
                ui.label(crate::i18n::tr(
                    "Clique nas pastas para navegar e confirme a pasta que deseja abrir.",
                ));
            }
            ui.add_enabled_ui(!picker.loading, |ui| {
                ui.horizontal(|ui| {
                    if self
                        .navigation_button(
                            ui,
                            picker.current.parent().is_some(),
                            Icon::Up,
                            crate::i18n::tr("Pasta acima"),
                        )
                        .clicked()
                    {
                        destination = picker.current.parent().map(Path::to_owned);
                    }
                    if self
                        .icon_button(ui, Icon::Home, crate::i18n::tr("Pasta pessoal"))
                        .clicked()
                    {
                        destination = dirs::home_dir();
                    }
                    if self
                        .icon_button(ui, Icon::Drive, crate::i18n::tr("Sistema de arquivos"))
                        .clicked()
                    {
                        destination = Some(PathBuf::from("/"));
                    }
                    if self
                        .icon_button(ui, Icon::Refresh, crate::i18n::tr("Atualizar pastas"))
                        .clicked()
                    {
                        destination = Some(picker.current.clone());
                    }
                });
                if let Some(path) = breadcrumbs::show(ui, &picker.current) {
                    destination = Some(path);
                }
            });
            let mut query_changed = false;
            if picker.choose_image {
                let label = crate::i18n::tr("Buscar pelo nome nesta pasta");
                let search = ui.add(
                    egui::TextEdit::singleline(&mut picker.query)
                        .hint_text(label)
                        .desired_width(f32::INFINITY),
                );
                if !picker.loading && std::mem::take(&mut picker.focus_query) {
                    search.request_focus();
                }
                query_changed = search.changed();
            }
            let query = picker.query.trim().to_lowercase();
            let matches_query = |path: &Path| {
                query.is_empty()
                    || path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query)
            };
            if picker
                .selected_image
                .as_deref()
                .is_some_and(|path| !matches_query(path))
            {
                picker.selected_image = None;
            }
            ui.separator();
            if let Some(error) = &picker.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let height = (ctx.content_rect().height() - 360.0).clamp(120.0, 340.0);
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("folder_picker_list", &picker.current))
                .max_height(height)
                .min_scrolled_height(height);
            if query_changed {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if picker.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::tr("Carregando pastas…"));
                    });
                } else if picker.readable
                    && !picker
                        .entries
                        .folders
                        .iter()
                        .chain(&picker.entries.images)
                        .any(|path| matches_query(path))
                {
                    ui.weak(crate::i18n::tr(if !query.is_empty() {
                        "Nenhum item encontrado"
                    } else if picker.choose_image {
                        "Esta pasta não contém imagens ou subpastas visíveis."
                    } else {
                        "Esta pasta não contém subpastas visíveis."
                    }));
                }
                ui.add_enabled_ui(!picker.loading, |ui| {
                    for path in picker
                        .entries
                        .folders
                        .iter()
                        .filter(|path| matches_query(path))
                    {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if self
                            .menu_item(ui, Icon::Folder, &name, "", true, false)
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            destination = Some(path.clone());
                        }
                    }
                    for path in picker
                        .entries
                        .images
                        .iter()
                        .filter(|path| matches_query(path))
                    {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if self
                            .menu_item(
                                ui,
                                Icon::FileImage,
                                &name,
                                "",
                                true,
                                picker.selected_image.as_ref() == Some(path),
                            )
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            picker.selected_image = Some(path.clone());
                        }
                    }
                });
            });
            ui.separator();
            ui.label(RichText::new(picker.current.display().to_string()).small())
                .on_hover_text(picker.current.display().to_string());
            ui.horizontal(|ui| {
                cancel = ui.button(crate::i18n::tr("Cancelar")).clicked();
                accept = ui
                    .add_enabled(
                        !picker.loading
                            && picker.readable
                            && destination.is_none()
                            && if picker.choose_image {
                                picker.selected_image.is_some()
                            } else {
                                !self.loading
                            },
                        egui::Button::new(crate::i18n::tr(if picker.choose_image {
                            "Usar esta imagem"
                        } else {
                            "Usar esta pasta"
                        })),
                    )
                    .clicked();
            });
        });
        if cancel || modal.should_close() {
            if !picker.choose_image {
                self.focus_address = true;
            }
            return;
        }
        if accept {
            if picker.choose_image {
                if let Some(editor) = &mut self.settings_editor
                    && let Some(path) = picker.selected_image.as_deref().and_then(Path::to_str)
                {
                    editor.preview_background(path);
                }
            } else {
                self.focus_address = false;
                self.navigate(picker.current, Navigation::Visit);
            }
        } else {
            if let Some(path) = destination {
                picker.navigate(path);
            }
            self.folder_picker = Some(picker);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_list_only_shows_directories_and_respects_hidden_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("child")).unwrap();
        fs::create_dir(root.path().join(".hidden")).unwrap();
        fs::write(root.path().join("file"), "file").unwrap();
        std::os::unix::fs::symlink(root.path().join("child"), root.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(root.path().join("missing"), root.path().join("broken"))
            .unwrap();
        assert_eq!(
            list_entries(root.path(), false, false).unwrap().folders,
            vec![root.path().join("child"), root.path().join("linked")]
        );
        assert_eq!(
            list_entries(root.path(), true, false)
                .unwrap()
                .folders
                .len(),
            3
        );
    }

    fn complete_picker(app: &mut Explorer) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let picker = app.folder_picker.as_mut().unwrap();
            picker.poll();
            if !picker.loading {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Seletor não terminou a leitura"
            );
            thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn address_buttons_are_centered_and_cancel_restores_breadcrumb_without_navigation() {
        use crate::app::tests::{click, complete_navigation, frame, text_center};
        let root = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = Explorer::with_context(&ctx, root.path().to_owned());
        complete_navigation(&mut app);
        for width in [540.0, 940.0, 1260.0] {
            app.editing_address = true;
            app.appearance.size = 28.0;
            let draw = |app: &mut Explorer, ui: &mut egui::Ui| app.folder_path(ui).rect;
            frame(&mut app, &ctx, width, vec![], draw);
            let (output, row) = frame(&mut app, &ctx, width, vec![], draw);
            let cancel = text_center(
                &output,
                &icons::glyph("xmark").unwrap().character().to_string(),
            )
            .unwrap();
            let browse = text_center(
                &output,
                &icons::glyph("folder-tree").unwrap().character().to_string(),
            )
            .unwrap();
            assert!((cancel.y - browse.y).abs() < 1.0);
            assert!(cancel.x < browse.x && browse.x < row.right() && row.right() <= width - 7.0);
        }
        app.address = root.path().join("draft").display().to_string();
        let draw = |app: &mut Explorer, ui: &mut egui::Ui| app.folder_path(ui).rect;
        let (output, _) = frame(&mut app, &ctx, 1180.0, vec![], draw);
        let cancel = text_center(
            &output,
            &icons::glyph("xmark").unwrap().character().to_string(),
        )
        .unwrap();
        click(&mut app, &ctx, cancel, draw);
        assert!(!app.editing_address && !app.loading);
        assert_eq!(app.current, root.path());
        assert_eq!(app.address, root.path().display().to_string());
    }

    #[test]
    fn picker_button_browses_subfolders_and_only_changes_active_folder_on_confirmation() {
        use crate::app::tests::{click, click_label, complete_navigation, frame, text_center};
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        fs::create_dir(&child).unwrap();
        let ctx = egui::Context::default();
        let mut app = Explorer::with_context(&ctx, root.path().to_owned());
        complete_navigation(&mut app);
        app.editing_address = true;
        let path_row = |app: &mut Explorer, ui: &mut egui::Ui| app.folder_path(ui).rect;
        frame(&mut app, &ctx, 1180.0, vec![], path_row);
        let (output, _) = frame(&mut app, &ctx, 1180.0, vec![], path_row);
        let browse = text_center(
            &output,
            &icons::glyph("folder-tree").unwrap().character().to_string(),
        )
        .unwrap();
        click(&mut app, &ctx, browse, path_row);
        assert!(app.folder_picker.is_some());
        complete_picker(&mut app);
        let draw = |app: &mut Explorer, ui: &mut egui::Ui| {
            app.folder_picker_dialog(ui.ctx());
            ui.min_rect()
        };
        frame(&mut app, &ctx, 1180.0, vec![], draw);
        click_label(
            &mut app,
            &ctx,
            "child",
            egui::Modifiers::NONE,
            egui::PointerButton::Primary,
            draw,
        );
        complete_picker(&mut app);
        assert_eq!(app.folder_picker.as_ref().unwrap().current, child);
        assert_eq!(
            app.current,
            root.path(),
            "navegar no seletor não altera a pasta ativa"
        );
        click_label(
            &mut app,
            &ctx,
            "Cancelar",
            egui::Modifiers::NONE,
            egui::PointerButton::Primary,
            draw,
        );
        assert!(app.folder_picker.is_none() && app.editing_address && app.focus_address);
        assert_eq!(app.current, root.path());
        app.open_folder_picker(&ctx);
        complete_picker(&mut app);
        frame(&mut app, &ctx, 1180.0, vec![], draw);
        click_label(
            &mut app,
            &ctx,
            "child",
            egui::Modifiers::NONE,
            egui::PointerButton::Primary,
            draw,
        );
        complete_picker(&mut app);
        click_label(
            &mut app,
            &ctx,
            "Usar esta pasta",
            egui::Modifiers::NONE,
            egui::PointerButton::Primary,
            draw,
        );
        assert!(app.folder_picker.is_none());
        complete_navigation(&mut app);
        assert_eq!(app.current, child);
        assert!(!app.editing_address);
    }

    #[test]
    fn background_picker_filters_files_and_returns_the_selected_image_to_the_draft() {
        use crate::app::tests::{click_label, complete_navigation, frame};
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("wallpapers");
        fs::create_dir(&child).unwrap();
        fs::create_dir(root.path().join("documents")).unwrap();
        let image = child.join("lake.png");
        image::RgbImage::new(2, 2).save(&image).unwrap();
        image::RgbImage::new(2, 2)
            .save(child.join("forest.png"))
            .unwrap();
        fs::write(child.join("notes.txt"), "not an image").unwrap();
        let ctx = egui::Context::default();
        let mut app = Explorer::with_context(&ctx, root.path().to_owned());
        complete_navigation(&mut app);
        let mut editor = settings::Editor::new(app.preferences());
        editor.preview_background(root.path().join("previous.png").to_str().unwrap());
        app.settings_editor = Some(editor);
        let draw = |app: &mut Explorer, ui: &mut egui::Ui| {
            app.settings_dialog(ui.ctx());
            app.folder_picker_dialog(ui.ctx());
            ui.min_rect()
        };
        frame(&mut app, &ctx, 1180.0, vec![], draw);
        let click = |app: &mut Explorer, label| {
            click_label(
                app,
                &ctx,
                label,
                egui::Modifiers::NONE,
                egui::PointerButton::Primary,
                draw,
            )
        };
        click(&mut app, "Procurar imagem…");
        complete_picker(&mut app);
        frame(&mut app, &ctx, 1180.0, vec![], draw);
        let (out, _) = frame(
            &mut app,
            &ctx,
            1180.0,
            vec![egui::Event::Text("WALL".into())],
            draw,
        );
        assert!(crate::app::tests::text_center(&out, "wallpapers").is_some());
        assert!(crate::app::tests::text_center(&out, "documents").is_none());
        click(&mut app, "wallpapers");
        complete_picker(&mut app);
        assert_eq!(app.folder_picker.as_ref().unwrap().entries.images.len(), 2);
        frame(&mut app, &ctx, 1180.0, vec![], draw);
        let (out, _) = frame(
            &mut app,
            &ctx,
            1180.0,
            vec![egui::Event::Text("LAKE".into())],
            draw,
        );
        assert!(crate::app::tests::text_center(&out, "lake.png").is_some());
        assert!(crate::app::tests::text_center(&out, "forest.png").is_none());
        click(&mut app, "lake.png");
        click(&mut app, "Usar esta imagem");
        assert!(app.folder_picker.is_none());
        assert_eq!(app.current, root.path());
        assert_eq!(
            app.settings_editor
                .as_ref()
                .unwrap()
                .draft
                .background_image
                .as_deref(),
            image.to_str()
        );
        assert!(app.preferences().background_image.is_none());
    }

    #[test]
    fn picker_preserves_non_utf8_paths_and_can_recover_from_a_failed_read() {
        use crate::app::tests::complete_navigation;
        use std::os::unix::ffi::OsStringExt;
        let root = tempfile::tempdir().unwrap();
        let child = root
            .path()
            .join(std::ffi::OsString::from_vec(vec![b'f', 0xff]));
        fs::create_dir(&child).unwrap();
        let ctx = egui::Context::default();
        let mut app = Explorer::with_context(&ctx, child.clone());
        complete_navigation(&mut app);
        app.open_folder_picker(&ctx);
        complete_picker(&mut app);
        assert_eq!(app.folder_picker.as_ref().unwrap().current, child);
        app.folder_picker
            .as_mut()
            .unwrap()
            .navigate(root.path().join("missing"));
        complete_picker(&mut app);
        let picker = app.folder_picker.as_ref().unwrap();
        assert!(picker.error.is_some() && picker.readable);
        assert_eq!(picker.current, child);
        app.folder_picker
            .as_mut()
            .unwrap()
            .navigate(root.path().to_owned());
        complete_picker(&mut app);
        let picker = app.folder_picker.as_ref().unwrap();
        assert!(picker.error.is_none());
        assert_eq!(picker.entries.folders, vec![child]);
    }
}
