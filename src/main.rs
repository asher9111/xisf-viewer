// Simple XISF / FITS viewer.
// Decoding, debayering and auto-stretch are done by the `rustafits` crate
// (exported as the `astroimage` library); this file is only the window,
// zoom/pan, header panel and file navigation.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use astroimage::{ImageConverter, ProcessedImage};
use eframe::egui::{self, Color32, ColorImage, Key, Pos2, Rect, Sense, TextureHandle, Vec2};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const EXTENSIONS: &[&str] = &["xisf", "fits", "fit", "fts", "fz", "gz"];

fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// Everything shown about the current file except the pixels.
struct Info {
    path: PathBuf,
    /// Size of the image as stored in the file.
    width: usize,
    height: usize,
    sample_type: String,
    bayer: Option<String>,
    is_color: bool,
    file_size: u64,
    elapsed: Duration,
    /// FITS keywords as text, one per line.
    header: String,
}

enum LoadResult {
    Ok { image: ProcessedImage, info: Info },
    Err { path: PathBuf, error: String },
}

/// Decode + stretch on a worker thread. If the result is larger than the GPU
/// allows for a single texture, decode again with rustafits' built-in downscale.
fn load(path: &Path, max_side: usize) -> Result<(ProcessedImage, Info), String> {
    let start = Instant::now();
    let mut image = ImageConverter::new().process(path).map_err(err)?;
    let largest = image.width.max(image.height);
    if largest > max_side {
        image = ImageConverter::new()
            .with_downscale(largest.div_ceil(max_side))
            .process(path)
            .map_err(err)?;
    }
    let elapsed = start.elapsed();

    let (width, height, sample_type, bayer) = match ImageConverter::read_header(path) {
        Ok(h) => {
            let bayer = format!("{:?}", h.bayer_pattern);
            let bayer = (!bayer.eq_ignore_ascii_case("none")).then_some(bayer.to_uppercase());
            (h.width, h.height, h.sample_type.to_string(), bayer)
        }
        Err(_) => (image.width, image.height, String::from("?"), None),
    };
    let header = astroimage::header::header_text(path)
        .map(|(_, text)| text)
        .unwrap_or_else(|e| format!("(could not read header: {e:#})"));

    let info = Info {
        path: path.to_path_buf(),
        width,
        height,
        sample_type,
        bayer,
        is_color: image.is_color,
        file_size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        elapsed,
        header,
    };
    Ok((image, info))
}

/// `{:#}` prints an anyhow error together with its causes.
fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

struct ViewerApp {
    tx: Sender<LoadResult>,
    rx: Receiver<LoadResult>,
    texture: Option<TextureHandle>,
    info: Option<Info>,
    loading: Option<PathBuf>,
    error: Option<String>,
    /// `None` = fit to window, `Some(s)` = screen pixels per texture pixel.
    scale: Option<f32>,
    offset: Vec2,
    siblings: Vec<PathBuf>,
    show_header: bool,
}

impl ViewerApp {
    fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            tx,
            rx,
            texture: None,
            info: None,
            loading: None,
            error: None,
            scale: None,
            offset: Vec2::ZERO,
            siblings: Vec::new(),
            show_header: false,
        };
        if let Some(path) = initial {
            app.open(&cc.egui_ctx, path);
        }
        app
    }

    fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.loading = Some(path.clone());
        self.error = None;
        self.refresh_siblings(&path);
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let max_side = ctx.input(|i| i.max_texture_side).max(2048);
        std::thread::spawn(move || {
            let msg = match load(&path, max_side) {
                Ok((image, info)) => LoadResult::Ok { image, info },
                Err(error) => LoadResult::Err { path, error },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Astro images", EXTENSIONS)
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.current_path().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(ctx, path);
        }
    }

    fn current_path(&self) -> Option<&Path> {
        self.loading
            .as_deref()
            .or(self.info.as_ref().map(|i| i.path.as_path()))
    }

    fn refresh_siblings(&mut self, path: &Path) {
        let Some(dir) = path.parent() else { return };
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_file() && is_supported(p))
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        self.siblings = files;
    }

    fn step(&mut self, ctx: &egui::Context, delta: isize) {
        let Some(current) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let n = self.siblings.len() as isize;
        if n == 0 {
            return;
        }
        let idx = self.siblings.iter().position(|p| *p == current).unwrap_or(0) as isize;
        let path = self.siblings[(idx + delta).rem_euclid(n) as usize].clone();
        self.open(ctx, path);
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            // Ignore results for files the user already navigated away from.
            let path = match &msg {
                LoadResult::Ok { info, .. } => &info.path,
                LoadResult::Err { path, .. } => path,
            };
            if self.loading.as_ref() != Some(path) {
                continue;
            }
            self.loading = None;
            match msg {
                LoadResult::Ok { image, info } => {
                    let size = [image.width, image.height];
                    let pixels = if image.channels == 4 {
                        ColorImage::from_rgba_unmultiplied(size, &image.data)
                    } else {
                        ColorImage::from_rgb(size, &image.data)
                    };
                    let options = egui::TextureOptions {
                        magnification: egui::TextureFilter::Nearest,
                        minification: egui::TextureFilter::Linear,
                        wrap_mode: egui::TextureWrapMode::ClampToEdge,
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                    };
                    // Keep zoom and position when the next frame has the same size
                    // (e.g. stepping through a session); otherwise start at fit.
                    let same_size = self.texture.as_ref().map(|t| t.size()) == Some(size);
                    self.texture = Some(ctx.load_texture("image", pixels, options));
                    self.info = Some(info);
                    if !same_size {
                        self.reset_view();
                    }
                }
                LoadResult::Err { path, error } => {
                    self.error = Some(format!("{}: {error}", path.display()));
                }
            }
        }
    }

    fn title(&self) -> String {
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        match (&self.loading, &self.info) {
            (Some(p), _) => format!("Loading {} - XISF Viewer", name(p)),
            (None, Some(i)) => format!("{} - XISF Viewer", name(&i.path)),
            _ => "XISF Viewer".to_owned(),
        }
    }

    fn reset_view(&mut self) {
        self.scale = None;
        self.offset = Vec2::ZERO;
    }
}

impl eframe::App for ViewerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.title()));

        // Drag & drop
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.open(ctx, path);
        }

        // Keyboard shortcuts
        let (open, prev, next, fit, one, header) = ctx.input(|i| {
            (
                i.key_pressed(Key::O),
                i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp),
                i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown),
                i.key_pressed(Key::F) || i.key_pressed(Key::Num0),
                i.key_pressed(Key::Num1),
                i.key_pressed(Key::H),
            )
        });
        let mut one_to_one = one;
        if open {
            self.open_dialog(ctx);
        }
        if prev {
            self.step(ctx, -1);
        }
        if next {
            self.step(ctx, 1);
        }
        if fit {
            self.reset_view();
        }
        if header {
            self.show_header = !self.show_header;
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Open… (O)").clicked() {
                    self.open_dialog(ctx);
                }
                ui.add_enabled_ui(self.siblings.len() > 1, |ui| {
                    if ui.button("◀ Prev").clicked() {
                        self.step(ctx, -1);
                    }
                    if ui.button("Next ▶").clicked() {
                        self.step(ctx, 1);
                    }
                });
                ui.separator();
                if ui.button("Fit (F)").clicked() {
                    self.reset_view();
                }
                if ui.button("100% (1)").clicked() {
                    one_to_one = true;
                }
                ui.separator();
                ui.toggle_value(&mut self.show_header, "Header (H)");
                if self.loading.is_some() {
                    ui.separator();
                    ui.spinner();
                    ui.label("Loading…");
                }
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(err) = &self.error {
                    ui.colored_label(Color32::LIGHT_RED, err);
                } else if let Some(i) = &self.info {
                    let pos = self
                        .siblings
                        .iter()
                        .position(|p| *p == i.path)
                        .map(|n| format!("[{}/{}]  ", n + 1, self.siblings.len()))
                        .unwrap_or_default();
                    let kind = match (&i.bayer, i.is_color) {
                        (Some(b), _) => format!("OSC {b}"),
                        (None, true) => "color".to_owned(),
                        (None, false) => "mono".to_owned(),
                    };
                    let name = i.path.file_name().unwrap_or_default().to_string_lossy();
                    ui.label(format!(
                        "{pos}{name}  |  {} × {}  |  {}  |  {}  |  {:.1} MB  |  decoded in {} ms",
                        i.width,
                        i.height,
                        i.sample_type,
                        kind,
                        i.file_size as f64 / 1_048_576.0,
                        i.elapsed.as_millis(),
                    ))
                    .on_hover_text(i.path.display().to_string());
                } else {
                    ui.label("Open or drop an .xisf / .fits file.  Scroll = zoom, drag = pan, double-click = fit, ←/→ = prev/next file.");
                }
            });
        });

        if self.show_header {
            egui::SidePanel::right("header")
                .resizable(true)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.heading("FITS keywords");
                    ui.separator();
                    egui::ScrollArea::both().show(ui, |ui| match &self.info {
                        Some(i) => {
                            ui.add(egui::Label::new(egui::RichText::new(&i.header).monospace()).extend());
                        }
                        None => {
                            ui.label("No image loaded.");
                        }
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::from_gray(16)))
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                let Some(texture) = self.texture.clone() else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drop an XISF / FITS file here\nor press O to open",
                        egui::FontId::proportional(20.0),
                        Color32::GRAY,
                    );
                    return;
                };
                let tex_size = texture.size_vec2();
                // Original-file pixels per texture pixel (debayer / downscale shrink the texture).
                let src_per_tex = self
                    .info
                    .as_ref()
                    .map(|i| i.width as f32 / tex_size.x)
                    .unwrap_or(1.0);
                let fit_scale = (rect.width() / tex_size.x).min(rect.height() / tex_size.y);
                let mut scale = self.scale.unwrap_or(fit_scale);

                if one_to_one {
                    // 100% = one screen pixel per original image pixel.
                    scale = 1.0 / src_per_tex;
                    self.scale = Some(scale);
                    self.offset = Vec2::ZERO;
                }

                // Zoom around the cursor with the mouse wheel / pinch.
                if let Some(cursor) = response.hover_pos() {
                    let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                    let factor = (scroll / 300.0).exp() * pinch;
                    if (factor - 1.0).abs() > 1e-4 {
                        let new_scale = (scale * factor).clamp(fit_scale.min(1.0) * 0.25, 64.0);
                        let image_pt = (cursor - (rect.center() + self.offset)) / scale;
                        self.offset = cursor - rect.center() - image_pt * new_scale;
                        scale = new_scale;
                        self.scale = Some(scale);
                    }
                }
                if response.dragged() {
                    self.offset += response.drag_delta();
                    self.scale = Some(scale);
                }
                if response.double_clicked() {
                    self.reset_view();
                    scale = fit_scale;
                }

                let image_rect = Rect::from_center_size(rect.center() + self.offset, tex_size * scale);
                ui.painter().with_clip_rect(rect).image(
                    texture.id(),
                    image_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );

                // Zoom readout + original pixel coordinates under the cursor.
                let mut overlay = format!("{:.0}%", scale * src_per_tex * 100.0);
                if let Some(cursor) = response.hover_pos() {
                    let p = (cursor - image_rect.min) / scale;
                    if p.x >= 0.0 && p.y >= 0.0 && p.x < tex_size.x && p.y < tex_size.y {
                        overlay.push_str(&format!(
                            "   x {:.0}  y {:.0}",
                            (p.x * src_per_tex).floor(),
                            (p.y * src_per_tex).floor()
                        ));
                    }
                }
                ui.painter().text(
                    rect.right_top() + egui::vec2(-8.0, 8.0),
                    egui::Align2::RIGHT_TOP,
                    overlay,
                    egui::FontId::monospace(13.0),
                    Color32::from_gray(200),
                );
            });
    }
}

fn main() -> eframe::Result<()> {
    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("XISF Viewer")
            .with_inner_size([1100.0, 720.0])
            .with_maximized(true)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "XISF Viewer",
        options,
        Box::new(|cc| Ok(Box::new(ViewerApp::new(cc, initial)))),
    )
}
