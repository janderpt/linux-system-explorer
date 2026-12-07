use super::*;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);

#[derive(PartialEq, Eq)]
struct SnapshotKey {
    path: PathBuf,
    query: String,
    hidden: bool,
    locale: crate::i18n::Locale,
}

pub(super) struct State {
    generation: u64,
    key: Option<SnapshotKey>,
    due: Instant,
    pending: bool,
    ready: Option<std::io::Result<Listing>>,
    last_error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            generation: 0,
            key: None,
            due: Instant::now() + INTERVAL,
            pending: false,
            ready: None,
            last_error: None,
        }
    }
}

impl State {
    #[cfg(test)]
    pub(in crate::app) fn expire(&mut self) {
        self.due = Instant::now();
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.key = None;
        self.pending = false;
        self.ready = None;
        self.due = Instant::now() + INTERVAL;
        self.last_error = None;
    }

    pub(super) fn receive(&mut self, generation: u64, result: std::io::Result<Listing>) {
        // A manual refresh/navigation can finish after an older periodic read.
        if self.pending && self.generation == generation {
            self.ready = Some(result);
        }
    }
}

impl Explorer {
    pub(super) fn refresh_menu(&mut self, ui: &mut egui::Ui) {
        if self
            .menu_item(
                ui,
                Icon::Refresh,
                crate::i18n::tr("Atualizar"),
                "F5",
                !self.loading,
                false,
            )
            .clicked()
        {
            self.refresh();
            ui.close();
        }
    }

    pub(super) fn automatic_refresh_allowed(&self, ctx: &egui::Context) -> bool {
        !self.loading
            && !self.busy()
            && !self.has_dialog()
            && !self.drag_blocks_tabs()
            && !self.editing_address
            && !egui::Popup::is_any_open(ctx)
            && !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
    }

    pub(super) fn automatic_refresh_error(&mut self, message: String) {
        self.auto_refresh.due = Instant::now() + RETRY;
        if self.auto_refresh.last_error.as_ref() != Some(&message) {
            self.auto_refresh.last_error = Some(message.clone());
            self.report_error(message);
        }
    }

    pub(super) fn automatic_refresh_succeeded(&mut self) {
        self.auto_refresh.last_error = None;
    }

    pub(super) fn periodic_refresh(&mut self, ctx: &egui::Context) {
        if self.current.as_os_str().is_empty() || self.is_applications() || self.loading {
            return;
        }
        let key = SnapshotKey {
            path: self.current.clone(),
            query: self.query.clone(),
            hidden: self.hidden_visible(),
            locale: self.language.resolve(),
        };
        if self.auto_refresh.key.as_ref() != Some(&key) {
            self.auto_refresh.invalidate();
            self.auto_refresh.key = Some(key);
        }
        if !self.automatic_refresh_allowed(ctx) || self.recursive_search.running() {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        if let Some(result) = self.auto_refresh.ready.take() {
            self.auto_refresh.pending = false;
            self.auto_refresh.due = Instant::now() + INTERVAL;
            match result {
                Ok(listing) if listing.path == self.current => {
                    self.skipped = listing.skipped;
                    if self.recursive_search.active() {
                        // Keep displayed results until a complete replacement arrives,
                        // even when only a descendant (not the root) has changed.
                        self.recursive_search.refresh_base(
                            listing.entries,
                            (
                                self.current.clone(),
                                self.query.clone(),
                                self.hidden_visible(),
                            ),
                        );
                    } else {
                        self.automatic_refresh_succeeded();
                        if self.entries != listing.entries {
                            self.entries = listing.entries;
                            let paths = self.entries.iter().map(|e| e.path.clone()).collect();
                            self.retain_selection(&paths);
                            ctx.request_repaint();
                        }
                    }
                }
                Ok(_) => (),
                Err(error) => self.automatic_refresh_error(crate::i18n::message(
                    "Não foi possível abrir a pasta: {error}",
                    &[error.to_string()],
                )),
            }
        }
        if !self.auto_refresh.pending && Instant::now() >= self.auto_refresh.due {
            let request = ReadRequest {
                path: self.current.clone(),
                navigation: Navigation::Refresh,
                locale: self.language.resolve(),
                automatic: Some(self.auto_refresh.generation),
            };
            if self.requests.send(request).is_ok() {
                self.auto_refresh.pending = true;
            } else {
                self.automatic_refresh_error(
                    crate::i18n::tr("O serviço de leitura foi encerrado. Reinicie o explorador.")
                        .into(),
                );
            }
        }
        ctx.request_repaint_after(if self.auto_refresh.pending {
            Duration::from_millis(250)
        } else {
            self.auto_refresh
                .due
                .saturating_duration_since(Instant::now())
        });
    }
}

#[cfg(test)]
mod tests;
