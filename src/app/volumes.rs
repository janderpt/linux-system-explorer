use super::*;
use crate::volumes::{
    Action, FormatFilesystem, FormatJob, FormatMode, FormatProgress, Outcome, Volume,
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) type Shared = Arc<Mutex<Sidebar>>;
type Listing = Receiver<Result<Vec<Volume>, String>>;
pub(super) struct Sidebar {
    pub enabled: bool,
    pub volumes: Vec<Volume>,
    pub error: Option<String>,
    pub loaded: bool,
    pub busy: bool,
    formatting: Option<(String, String)>,
    cancelling: std::collections::HashSet<(String, u64)>,
    cancel_error: Option<String>,
    closing: bool,
    close_cancel_failures: std::collections::HashSet<(String, u64)>,
    needs_sync: bool,
    revision: u64,
    pub change_serial: u64,
    departed: std::collections::VecDeque<(u64, Vec<PathBuf>)>,
    pending: Option<(u64, Listing)>,
    next: Instant,
}
impl Default for Sidebar {
    fn default() -> Self {
        Self {
            enabled: false,
            volumes: vec![],
            error: None,
            loaded: false,
            busy: false,
            formatting: None,
            cancelling: Default::default(),
            cancel_error: None,
            closing: false,
            close_cancel_failures: Default::default(),
            needs_sync: false,
            revision: 0,
            change_serial: 0,
            departed: Default::default(),
            pending: None,
            next: Instant::now(),
        }
    }
}
impl Sidebar {
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.next = Instant::now();
    }
    fn removed(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.change_serial = self.change_serial.wrapping_add(1);
        self.departed.push_back((self.change_serial, paths));
        while self.departed.len() > 64 {
            self.departed.pop_front();
        }
    }
    fn refresh(&mut self, ctx: &egui::Context) -> Option<String> {
        let mut notice = self.cancel_error.take();
        if let Some((revision, receiver)) = &self.pending {
            let result = match receiver.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(crate::i18n::tr(
                    "A atualização das unidades foi interrompida.",
                )
                .into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                let fresh = *revision == self.revision;
                self.pending = None;
                if fresh {
                    self.loaded = true;
                    self.needs_sync = false;
                    match result {
                        Ok(volumes) => {
                            let removed = self
                                .volumes
                                .iter()
                                .flat_map(|v| v.mounts.iter())
                                .filter(|p| !volumes.iter().any(|v| v.mounts.contains(p)))
                                .cloned()
                                .collect();
                            self.removed(removed);
                            self.cancelling.retain(|(id, started)| {
                                volumes.iter().any(|v| {
                                    v.format_job
                                        .as_ref()
                                        .is_some_and(|job| job.id == *id && job.started == *started)
                                })
                            });
                            let formatting = self.formatting.is_some()
                                || volumes.iter().any(|v| v.format_job.is_some());
                            self.volumes = volumes;
                            ctx.request_repaint();
                            self.error = None;
                            self.next = Instant::now()
                                + Duration::from_secs(if formatting { 1 } else { 5 });
                        }
                        Err(error) => {
                            if self.error.as_ref() != Some(&error) {
                                notice = Some(crate::i18n::message(
                                    "Não foi possível listar as unidades: {}",
                                    std::slice::from_ref(&error),
                                ));
                            }
                            self.error = Some(error);
                            self.next = Instant::now() + Duration::from_secs(30);
                        }
                    }
                }
            }
        }
        if !self.enabled && !self.closing {
            return notice;
        }
        if (!self.busy || self.formatting.is_some() || self.closing)
            && self.pending.is_none()
            && Instant::now() >= self.next
        {
            let (sender, receiver) = mpsc::channel();
            let ctx = ctx.clone();
            let locale = crate::i18n::current();
            thread::spawn(move || {
                crate::i18n::set_locale(locale);
                let _ = sender.send(crate::volumes::list());
                ctx.request_repaint();
            });
            self.pending = Some((self.revision, receiver));
        }
        ctx.request_repaint_after(if self.pending.is_some() || self.busy {
            Duration::from_millis(250)
        } else {
            self.next.saturating_duration_since(Instant::now())
        });
        notice
    }
}
pub(super) struct FormatPrompt {
    volume: Volume,
    filesystem: Option<FormatFilesystem>,
    label: String,
    mode: FormatMode,
    confirming: bool,
}

pub(super) struct Pending {
    pub volume: Volume,
    pub result: Receiver<Result<Outcome, String>>,
}
impl Explorer {
    pub(super) fn volume_entries(&self) -> Vec<Volume> {
        self.volume_sidebar
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .volumes
            .clone()
    }
    pub(super) fn refresh_volumes(&mut self, ctx: &egui::Context) {
        if crate::sandbox::active() {
            return;
        }
        let error = self
            .volume_sidebar
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .refresh(ctx);
        if let Some(error) = error {
            self.report_error(error);
        }
    }
    pub(super) fn begin_format_close(&self) {
        if crate::sandbox::active() {
            return;
        }
        let mut cache = self
            .volume_sidebar
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.closing = true;
        cache.close_cancel_failures.clear();
        cache.needs_sync = true;
        cache.invalidate();
    }

    pub(super) fn format_close_ready(&mut self, ctx: &egui::Context) -> bool {
        if crate::sandbox::active() {
            return true;
        }
        self.refresh_volumes(ctx);
        let jobs = {
            let cache = self
                .volume_sidebar
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if cache.needs_sync {
                return false;
            }
            let jobs = cache
                .volumes
                .iter()
                .filter_map(|v| v.format_job.clone())
                .collect::<Vec<_>>();
            if cache.formatting.is_none() && jobs.is_empty() {
                return true;
            }
            jobs.into_iter()
                .filter(|job| {
                    job.cancelable
                        && !cache
                            .close_cancel_failures
                            .contains(&(job.id.clone(), job.started))
                })
                .collect::<Vec<_>>()
        };
        for job in jobs {
            self.request_format_cancel(&job, ctx);
        }
        false
    }

    pub(super) fn request_volume(&mut self, volume: &Volume, action: Action, ctx: &egui::Context) {
        self.start_volume(volume, action, ctx, crate::volumes::execute);
    }

    fn request_format_cancel(&mut self, job: &FormatJob, ctx: &egui::Context) {
        let cache = self.volume_sidebar.clone();
        let key = (job.id.clone(), job.started);
        if !cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancelling
            .insert(key.clone())
        {
            return;
        }
        let ctx = ctx.clone();
        let job = job.clone();
        let locale = crate::i18n::current();
        thread::spawn(move || {
            crate::i18n::set_locale(locale);
            let result = crate::volumes::cancel_format(&job);
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(error) = result {
                cache.cancelling.remove(&key);
                if cache.closing {
                    cache.close_cancel_failures.insert(key);
                }
                cache.cancel_error = Some(crate::i18n::message(
                    "Não foi possível cancelar a formatação: {}",
                    &[error],
                ));
            }
            cache.invalidate();
            ctx.request_repaint();
        });
    }

    fn start_volume(
        &mut self,
        volume: &Volume,
        action: Action,
        ctx: &egui::Context,
        task: impl FnOnce(&Volume, Action) -> Result<Outcome, String> + Send + 'static,
    ) {
        if self.loading || self.volume_operation.is_some() {
            return;
        }
        {
            let mut sidebar = self
                .volume_sidebar
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if sidebar.busy || sidebar.closing {
                return;
            }
            sidebar.busy = true;
            if matches!(action, Action::Format { .. }) {
                sidebar.formatting = Some((volume.id.clone(), volume.name.clone()));
            }
            sidebar.needs_sync = true;
            sidebar.invalidate();
        }
        let (sender, result) = mpsc::channel();
        let selected = volume.clone();
        let cache = self.volume_sidebar.clone();
        let ctx = ctx.clone();
        let locale = crate::i18n::current();
        thread::spawn(move || {
            crate::i18n::set_locale(locale);
            let outcome = task(&selected, action);
            {
                let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.busy = false;
                if cache.formatting.take().is_some() && cache.closing {
                    cache.needs_sync = true;
                }
                if let Ok(outcome) = &outcome {
                    cache.removed(outcome.removed().to_vec());
                }
                cache.invalidate();
            }
            let _ = sender.send(outcome);
            ctx.request_repaint();
        });
        self.volume_operation = Some(Pending {
            volume: volume.clone(),
            result,
        });
    }
    pub(super) fn poll_volumes(&mut self) {
        if self.loading {
            return;
        }
        let removed = {
            let cache = self
                .volume_sidebar
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let paths = cache
                .departed
                .iter()
                .filter(|(serial, _)| *serial > self.volume_seen)
                .flat_map(|(_, p)| p.iter().cloned())
                .collect::<Vec<_>>();
            self.volume_seen = cache.change_serial;
            paths
        };
        if removed.iter().any(|path| self.current.starts_with(path))
            && let Some(home) = dirs::home_dir()
        {
            self.navigate(home, Navigation::Visit);
            return;
        }
        let Some(pending) = &self.volume_operation else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(crate::i18n::tr("A operação da unidade foi interrompida.").into())
            }
        };
        let pending = self.volume_operation.take().unwrap();
        match result {
            Ok(Outcome::Opened(path)) => self.navigate(path, Navigation::Visit),
            Ok(Outcome::Cancelled) => {}
            Ok(Outcome::FormatCancelled) => {
                self.post_notice(
                    crate::i18n::tr(
                        "Formatação cancelada. Dados já sobrescritos não são restaurados.",
                    )
                    .to_owned(),
                );
            }
            Ok(outcome) => {
                if pending
                    .volume
                    .mounts
                    .iter()
                    .any(|p| self.current.starts_with(p))
                    && let Some(home) = dirs::home_dir()
                {
                    self.navigate(home, Navigation::Visit);
                }
                self.post_typed_notice(
                    toast::NoticeKind::Success,
                    crate::i18n::message(
                        match outcome {
                            Outcome::Ejected(_) => "Unidade ejetada: {}",
                            Outcome::Mounted => "Volume montado: {}",
                            Outcome::Formatted => "Volume formatado: {}",
                            _ => "Volume desmontado: {}",
                        },
                        &[pending.volume.name],
                    ),
                );
            }
            Err(error) => self.report_error(crate::i18n::message(
                "Não foi possível concluir a operação da unidade: {}",
                &[error],
            )),
        }
    }
    pub(super) fn volume_format_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.volume_format_prompt.take() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal_id = egui::Id::new(("volume_format", prompt.confirming));
        let modal = egui::Modal::new(modal_id).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(280.0, 480.0));
            ui.heading(crate::i18n::tr(if prompt.confirming {
                "Confirma apagar todos os dados deste volume?"
            } else {
                "Formatar volume?"
            }));
            ui.label(format!(
                "{} · {} · {}",
                prompt.volume.name,
                prompt.volume.device.display(),
                crate::filesystem::format_size(prompt.volume.size),
            ));
            if prompt.confirming {
                let mode = crate::i18n::tr(match prompt.mode {
                    FormatMode::Quick => "Formatação rápida",
                    FormatMode::Full => "Formatação completa",
                });
                if let Some(filesystem) = prompt.filesystem {
                    ui.label(format!("{mode} · {}", filesystem.label()));
                }
                if !prompt.label.trim().is_empty() {
                    ui.label(crate::i18n::message(
                        "Novo rótulo: {}",
                        &[prompt.label.trim().to_owned()],
                    ));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    cancel = ui.button(crate::i18n::tr("Cancelar")).clicked();
                    let button = egui::Button::new(
                        RichText::new(crate::i18n::tr("Apagar e formatar")).color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(182, 45, 45));
                    confirm = ui.add_enabled(!self.loading, button).clicked();
                });
                return;
            }

            egui::ComboBox::from_id_salt("volume_format_filesystem")
                .selected_text(prompt.filesystem.map_or_else(
                    || crate::i18n::tr("Escolha o sistema de arquivos"),
                    FormatFilesystem::label,
                ))
                .show_ui(ui, |ui| {
                    for filesystem in FormatFilesystem::ALL {
                        ui.selectable_value(
                            &mut prompt.filesystem,
                            Some(filesystem),
                            filesystem.label(),
                        );
                    }
                });
            let caption = ui.label(crate::i18n::tr("Novo rótulo (opcional)"));
            ui.text_edit_singleline(&mut prompt.label)
                .labelled_by(caption.id);
            let label_error = prompt
                .filesystem
                .and_then(|fs| fs.label_error(&prompt.label));
            if let Some(error) = label_error {
                ui.colored_label(ui.visuals().error_fg_color, crate::i18n::tr(error));
            }
            ui.horizontal(|ui| {
                ui.radio_value(&mut prompt.mode, FormatMode::Quick, crate::i18n::tr("Rápida (recomendada)"));
                ui.radio_value(&mut prompt.mode, FormatMode::Full, crate::i18n::tr("Completa"));
            });
            ui.label(crate::i18n::tr(match prompt.mode {
                FormatMode::Quick => "Cria o novo sistema de arquivos sem sobrescrever todo o volume.",
                FormatMode::Full => "Sobrescreve todo o volume com zeros antes de formatar. Pode levar horas. Mantenha a unidade conectada.",
            }));
            ui.separator();
            ui.horizontal(|ui| {
                cancel = ui.button(crate::i18n::tr("Cancelar")).clicked();
                let button = egui::Button::new(crate::i18n::tr("Formatar"));
                confirm = ui
                    .add_enabled(
                        prompt.filesystem.is_some() && label_error.is_none() && !self.loading,
                        button,
                    )
                    .clicked();
            });
        });
        if confirm
            && prompt.confirming
            && let Some(filesystem) = prompt.filesystem
        {
            self.request_volume(
                &prompt.volume,
                Action::Format {
                    filesystem,
                    label: prompt.label,
                    mode: prompt.mode,
                },
                ctx,
            );
        } else if !cancel && !modal.should_close() {
            prompt.confirming |= confirm;
            self.volume_format_prompt = Some(prompt);
            if confirm {
                ctx.request_repaint();
            }
        }
    }

    fn format_progress_ui(&mut self, ui: &mut egui::Ui, name: &str, job: Option<&FormatJob>) {
        use crate::i18n::{message, tr};
        ui.horizontal_wrapped(|ui| {
            ui.strong(message("Formatando: {}", &[name.to_owned()]));
            if let Some(job) = job {
                let pending = self
                    .volume_sidebar
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .cancelling
                    .contains(&(job.id.clone(), job.started));
                let tooltip = if pending {
                    "Cancelando a formatação…"
                } else if job.cancelable {
                    "Cancelar formatação"
                } else {
                    "A etapa atual da formatação não pode ser cancelada."
                };
                let button = ui
                    .add_enabled(job.cancelable && !pending, egui::Button::new("×").small())
                    .on_hover_text(tr(tooltip))
                    .on_disabled_hover_text(tr(tooltip));
                if button.clicked() {
                    self.request_format_cancel(job, ui.ctx());
                }
                if pending {
                    ui.weak(tr(tooltip));
                }
            }
        });
        let progress = job.map_or(FormatProgress::Waiting, |job| job.progress);
        let (phase, fraction, remaining) = match progress {
            FormatProgress::Waiting => ("Aguardando progresso do sistema…", None, None),
            FormatProgress::Erasing {
                fraction,
                remaining,
            } => ("Sobrescrevendo o volume com zeros…", fraction, remaining),
            FormatProgress::Creating(fraction) => {
                ("Criando o sistema de arquivos…", fraction, None)
            }
        };
        if let Some(fraction) = fraction {
            ui.weak(tr(phase));
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.weak(tr(phase));
            });
        }
        if let Some(remaining) = remaining {
            let minutes = remaining.as_secs() / 60;
            let text = match minutes {
                0 => tr("Menos de 1 min para concluir a sobrescrita.").to_owned(),
                1..=59 => message(
                    "Sobrescrita restante: cerca de {} min",
                    &[minutes.to_string()],
                ),
                _ => message(
                    "Sobrescrita restante: cerca de {} h {} min",
                    &[(minutes / 60).to_string(), (minutes % 60).to_string()],
                ),
            };
            ui.weak(text);
        }
    }

    pub(super) fn volumes_section(
        &mut self,
        ui: &mut egui::Ui,
        entries: &[sidebar::SidebarEntry],
        active: Option<sidebar::Location>,
    ) {
        use sidebar::Location;
        let (busy, formatting) = {
            let cache = self
                .volume_sidebar
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (cache.busy || cache.needs_sync, cache.formatting.clone())
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(crate::i18n::tr("UNIDADES"))
                    .small()
                    .weak()
                    .strong(),
            );
            if busy && formatting.is_none() {
                ui.add(egui::Spinner::new().size(14.0))
                    .on_hover_text(crate::i18n::tr("Aguardando operação da unidade…"));
            }
        });
        ui.add_space(6.0);
        if crate::sandbox::active() {
            ui.weak(crate::i18n::tr(
                "Unidades indisponíveis no Flatpak experimental.",
            ));
            return;
        }
        let volumes = self.volume_entries();
        if let Some((id, name)) = formatting.as_ref()
            && !volumes
                .iter()
                .any(|v| v.id == *id && v.format_job.is_some())
        {
            self.format_progress_ui(ui, name, None);
            ui.add_space(6.0);
        }
        for volume in &volumes {
            if let Some(job) = &volume.format_job {
                ui.push_id(&job.id, |ui| {
                    self.format_progress_ui(ui, &volume.name, Some(job))
                });
                ui.add_space(6.0);
            }
        }
        let (loaded, busy, error) = {
            let cache = self
                .volume_sidebar
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (
                cache.loaded,
                cache.busy || cache.needs_sync,
                cache.error.clone(),
            )
        };
        if volumes.is_empty() {
            ui.label(
                RichText::new(if error.is_some() {
                    crate::i18n::tr("Unidades indisponíveis")
                } else if loaded {
                    crate::i18n::tr("Nenhum volume disponível")
                } else {
                    crate::i18n::tr("Carregando unidades…")
                })
                .small()
                .weak(),
            );
        }
        for entry in entries
            .iter()
            .filter(|e| matches!(e.id, Location::Volume(_)))
        {
            let Location::Volume(index) = entry.id else {
                continue;
            };
            let Some(volume) = volumes.get(index) else {
                continue;
            };
            let busy = busy || volume.format_job.is_some();
            ui.push_id((&volume.id, "volume"), |ui| {
                let selected = active == Some(entry.id);
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::click());
                if selected {
                    self.sidebar_scroll.record(rect);
                }
                if selected || response.hovered() {
                    ui.painter().rect_filled(
                        rect,
                        4.0,
                        if selected {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().widgets.hovered.bg_fill
                        },
                    );
                }
                let color = if selected {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().text_color()
                };
                let icon = if volume.optical {
                    Icon::FileDisk
                } else if volume.removable {
                    Icon::Removable
                } else {
                    Icon::Drive
                };
                icons::paint(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        rect.left_center() + Vec2::new(16.0, 0.0),
                        Vec2::splat(20.0),
                    ),
                    icon,
                    color,
                    &self.appearance,
                );
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                painter.text(
                    rect.left_top() + Vec2::new(33.0, 13.0),
                    egui::Align2::LEFT_CENTER,
                    &volume.name,
                    FontId::proportional(13.0),
                    color,
                );
                painter.text(
                    rect.left_top() + Vec2::new(33.0, 31.0),
                    egui::Align2::LEFT_CENTER,
                    volume.capacity(),
                    FontId::proportional(10.5),
                    ui.visuals().weak_text_color(),
                );
                if let Some(space) = &volume.space
                    && space.total > 0
                {
                    let bar = egui::Rect::from_min_size(
                        rect.left_bottom() + Vec2::new(33.0, -8.0),
                        Vec2::new((rect.width() - 42.0).max(1.0), 3.0),
                    );
                    painter.rect_filled(bar, 2.0, ui.visuals().widgets.inactive.bg_fill);
                    let used = 1.0 - space.available as f32 / space.total as f32;
                    painter.rect_filled(
                        egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * used, 3.0)),
                        2.0,
                        ui.visuals().selection.stroke.color,
                    );
                }
                let response = response.on_hover_text(format!(
                    "{}\n{}\n{}\n{}",
                    volume.name,
                    volume.device.display(),
                    volume.filesystem,
                    volume
                        .mounts
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                ));
                if response.clicked() && !busy && volume.has_filesystem {
                    self.request_volume(volume, Action::Open, ui.ctx());
                }
                if !busy
                    && error.is_none()
                    && let Some(path) = volume.mount()
                {
                    self.register_drop_target(ui, response.rect, path.to_owned());
                }
                response.context_menu(|ui| {
                    if volume.has_filesystem
                        && self
                            .menu_item(
                                ui,
                                if volume.mount().is_some() {
                                    Icon::Open
                                } else {
                                    Icon::MountVolume
                                },
                                if volume.mount().is_some() {
                                    crate::i18n::tr("Abrir")
                                } else {
                                    crate::i18n::tr("Montar e abrir")
                                },
                                "",
                                !busy && !self.loading,
                                false,
                            )
                            .clicked()
                    {
                        self.request_volume(volume, Action::Open, ui.ctx());
                        ui.close();
                    }
                    if volume.has_filesystem
                        && volume.mount().is_none()
                        && self
                            .menu_item(
                                ui,
                                Icon::MountVolume,
                                crate::i18n::tr("Montar"),
                                "",
                                !busy && !self.loading,
                                false,
                            )
                            .clicked()
                    {
                        self.request_volume(volume, Action::Mount, ui.ctx());
                        ui.close();
                    }
                    if volume.mount().is_some()
                        && self
                            .menu_item(
                                ui,
                                Icon::UnmountVolume,
                                crate::i18n::tr("Desmontar"),
                                "",
                                !busy && !self.loading && volume.can_unmount(),
                                false,
                            )
                            .clicked()
                    {
                        self.request_volume(volume, Action::Unmount, ui.ctx());
                        ui.close();
                    }
                    if (volume.ejectable || volume.power_off)
                        && self
                            .menu_item(
                                ui,
                                Icon::EjectVolume,
                                crate::i18n::tr("Ejetar com segurança"),
                                "",
                                !busy && !self.loading && volume.can_eject(),
                                false,
                            )
                            .clicked()
                    {
                        self.request_volume(volume, Action::Eject, ui.ctx());
                        ui.close();
                    }
                    if volume.removable && !volume.optical {
                        ui.separator();
                        let item = self.menu_item(
                            ui,
                            Icon::Drive,
                            crate::i18n::tr("Formatar…"),
                            "",
                            !busy && !self.loading && error.is_none() && volume.can_format(),
                            false,
                        );
                        if volume.mount().is_some() {
                            item.clone().on_disabled_hover_text(crate::i18n::tr(
                                "Desmonte o volume antes de formatar.",
                            ));
                        }
                        if item.clicked() {
                            self.volume_format_prompt = Some(FormatPrompt {
                                volume: volume.clone(),
                                filesystem: None,
                                label: String::new(),
                                mode: FormatMode::Quick,
                                confirming: false,
                            });
                            ui.close();
                        }
                    }
                });
            });
        }
        ui.add_space(12.0);
    }
}

#[cfg(test)]
mod tests;
