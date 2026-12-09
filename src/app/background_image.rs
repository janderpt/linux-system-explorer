use super::*;

#[derive(Clone)]
pub(super) enum ImageState {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

#[derive(Clone)]
struct CachedImage {
    path: String,
    dark: bool,
    generation: std::time::Instant,
    state: ImageState,
}

pub(super) fn image(ctx: &egui::Context, path: &str, dark: bool) -> ImageState {
    let key = egui::Id::new("explorer_background_image");
    if let Some(state) = ctx.data(|data| {
        data.get_temp::<CachedImage>(key)
            .filter(|cached| cached.path == path && cached.dark == dark)
            .map(|cached| cached.state)
    }) {
        return state;
    }

    let path = path.to_owned();
    let generation = std::time::Instant::now();
    ctx.data_mut(|data| {
        data.insert_temp(
            key,
            CachedImage {
                path: path.clone(),
                dark,
                generation,
                state: ImageState::Loading,
            },
        );
    });
    let ctx = ctx.clone();
    thread::spawn(move || {
        let path = Path::new(&path);
        let result = if path.is_absolute() {
            crate::preview::load_image(path, &std::sync::atomic::AtomicBool::new(false))
        } else {
            Err(std::io::Error::from(std::io::ErrorKind::InvalidInput))
        };
        let result = result.map(|mut pixels| {
            let theme = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            let base = theme.panel_fill.to_srgba_unmultiplied();
            for pixel in pixels.rgba.as_chunks_mut::<4>().0 {
                let weight = u32::from(pixel[3]);
                for channel in 0..3 {
                    pixel[channel] = ((u32::from(pixel[channel]) * weight
                        + u32::from(base[channel]) * (255 - weight)
                        + 127)
                        / 255) as u8;
                }
                pixel[3] = 255;
            }
            ctx.load_texture(
                "explorer-background",
                egui::ColorImage::from_rgba_unmultiplied(
                    [pixels.width as usize, pixels.height as usize],
                    &pixels.rgba,
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        ctx.data_mut(|data| {
            if let Some(mut cached) = data.get_temp::<CachedImage>(key)
                && cached.generation == generation
            {
                cached.state = match result {
                    Ok(texture) => ImageState::Ready(texture),
                    Err(_) => ImageState::Failed,
                };
                data.insert_temp(key, cached);
            }
        });
        ctx.request_repaint();
    });
    ImageState::Loading
}

impl Explorer {
    pub(super) fn image_opacity(&self) -> u8 {
        self.settings_editor
            .as_ref()
            .map_or(self.background_image_opacity, |editor| {
                editor.draft.background_image_opacity
            })
    }

    pub(super) fn background_texture(&self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let path = self
            .settings_editor
            .as_ref()
            .map_or(self.background_image.as_deref(), |editor| {
                editor.draft.background_image.as_deref()
            })?;
        match image(ctx, path, self.dark) {
            ImageState::Ready(texture) => Some(texture),
            _ => None,
        }
    }
}

fn layer_alpha(window: u8, strength: u8) -> (u8, u8) {
    let window = u16::from(window);
    let image = (window * u16::from(strength) + 50) / 100;
    if image == 255 {
        return (0, 255);
    }
    // Source-over blending: window = image + base * (1 - image).
    // Adjust the lower layer so the total opacity stays at the window setting.
    let remaining = 255 - image;
    let base = ((window - image) * 255 + remaining / 2) / remaining;
    (base as u8, image as u8)
}

pub(super) fn paint(ui: &egui::Ui, rect: egui::Rect, texture: &egui::TextureHandle, strength: u8) {
    if !rect.is_positive() {
        return;
    }
    let fill = ui.visuals().panel_fill;
    let (base_alpha, image_alpha) = layer_alpha(fill.a(), strength);
    if base_alpha > 0 {
        let [r, g, b, _] = fill.to_srgba_unmultiplied();
        ui.painter().rect_filled(
            rect,
            0.0,
            Color32::from_rgba_unmultiplied(r, g, b, base_alpha),
        );
    }
    if image_alpha == 0 {
        return;
    }
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let uv_size = (rect.size() / scale) / size;
    let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), uv_size);
    ui.painter().image(
        texture.id(),
        rect,
        uv,
        Color32::from_white_alpha(image_alpha),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_strength_preserves_total_background_alpha() {
        for window in 0..=255 {
            for strength in 0..=100 {
                let (base, image) = layer_alpha(window, strength);
                let combined =
                    f64::from(image) + f64::from(base) * (1.0 - f64::from(image) / 255.0);
                assert_eq!(combined.round() as u8, window);
            }
            assert_eq!(layer_alpha(window, 0), (window, 0));
            assert_eq!(layer_alpha(window, 100), (0, window));
        }
    }

    #[test]
    fn saved_background_loads_in_a_new_context_with_the_selected_opacity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("background.png");
        image::RgbImage::from_pixel(20, 10, image::Rgb([180, 30, 80]))
            .save(&path)
            .unwrap();
        let settings_path = directory.path().join("preferences.json");
        Preferences {
            background_image: Some(path.to_str().unwrap().into()),
            background_opacity: 75,
            background_image_opacity: 50,
            ..Default::default()
        }
        .save(&settings_path)
        .unwrap();

        let ctx = egui::Context::default();
        let mut explorer = Explorer::with_context(&ctx, directory.path().into());
        explorer.apply_preferences(Preferences::load(&settings_path).unwrap(), &ctx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let texture = loop {
            if let Some(texture) = explorer.background_texture(&ctx) {
                break texture;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(texture.size(), [20, 10]);
        let out = ctx.run(egui::RawInput::default(), |ctx| explorer.contents(ctx, &[]));
        assert!(out.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Mesh(mesh)
                if mesh.texture_id == texture.id()
                    && mesh.vertices.iter().all(|v| v.color.a() == 96))
        }));
    }
}
