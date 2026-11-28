//! Media Grabber: a desktop app that downloads videos and music with yt-dlp, no sketchy websites.
#![windows_subsystem = "windows"]

mod engine;
mod formats;
mod job;

use eframe::egui;
use formats::Format;
use job::{Shared, Status};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// serde(default) so settings saved by an older version still load instead of resetting.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Settings {
    folder: PathBuf,
    format: Format,
    /// The exe the Start menu shortcut was last made for, so it's only redone when the app moves.
    shortcut: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Self { folder: home.join("Downloads"), format: Format::Mp4Best, shortcut: None }
    }
}

#[derive(Default)]
struct Engine {
    busy: bool,
    ready: bool,
    message: String,
}

struct App {
    settings: Settings,
    links: String,
    notice: String,
    jobs: Vec<Shared>,
    engine: Arc<Mutex<Engine>>,
    bin: PathBuf,
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Media Grabber")
            .with_inner_size([780.0, 580.0])
            .with_min_inner_size([540.0, 380.0]),
        ..Default::default()
    };
    eframe::run_native("Media Grabber", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

// ---------------------------------------------------------------------------------------------
// RGB theme: a rainbow that flows around the window edge like keyboard underglow, plus accents.
// ---------------------------------------------------------------------------------------------

/// Fully saturated rainbow color for a hue where 0.0 and 1.0 are both red (it wraps).
fn rainbow(hue: f64) -> egui::Color32 {
    let h = hue.rem_euclid(1.0) * 6.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    egui::Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

/// One band of color along an edge. It starts `near` opaque on the line `from`..`to` and fades to
/// `far` at `inward` away from it. The hue runs from `hue0` to `hue0 + span` and moves with time.
#[allow(clippy::too_many_arguments)]
fn glow_strip(
    painter: &egui::Painter,
    from: egui::Pos2,
    to: egui::Pos2,
    inward: egui::Vec2,
    (near, far): (f32, f32),
    hue0: f64,
    span: f64,
    t: f64,
) {
    const N: usize = 64;
    let mut mesh = egui::Mesh::default();
    for i in 0..=N {
        let f = i as f32 / N as f32;
        let p = from + (to - from) * f;
        let color = rainbow(t * 0.25 + hue0 + span * f as f64);
        mesh.colored_vertex(p, color.gamma_multiply(near));
        mesh.colored_vertex(p + inward, color.gamma_multiply(far));
    }
    for i in 0..N as u32 {
        let k = i * 2;
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A glowing rainbow frame around `r`. The hue is continuous all the way around, so it reads as
/// one loop of light, and the brightness "breathes" slowly.
fn rgb_frame(painter: &egui::Painter, r: egui::Rect, t: f64) {
    let (w, h) = (r.width() as f64, r.height() as f64);
    let perimeter = 2.0 * (w + h);
    let breathe = 0.75 + 0.25 * (t * 1.8).sin() as f32;
    let edges = [
        (r.left_top(), r.right_top(), egui::vec2(0.0, 1.0), 0.0, w / perimeter),
        (r.right_top(), r.right_bottom(), egui::vec2(-1.0, 0.0), w / perimeter, h / perimeter),
        (r.right_bottom(), r.left_bottom(), egui::vec2(0.0, -1.0), (w + h) / perimeter, w / perimeter),
        (r.left_bottom(), r.left_top(), egui::vec2(1.0, 0.0), (2.0 * w + h) / perimeter, h / perimeter),
    ];
    for (from, to, dir, hue0, span) in edges {
        // The soft glow first, then the bright thin line on top of it.
        glow_strip(painter, from, to, dir * 26.0, (0.45 * breathe, 0.0), hue0, span, t);
        glow_strip(painter, from, to, dir * 3.0, (breathe, breathe), hue0, span, t);
    }
}

/// Makes borders, hover outlines and progress bars follow the cycling rainbow.
fn rgb_visuals(ui: &mut egui::Ui, t: f64) {
    let accent = rainbow(t * 0.2);
    let v = ui.visuals_mut();
    v.selection.bg_fill = accent.gamma_multiply(0.6);
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, rainbow(t * 0.2 + 0.5).gamma_multiply(0.55));
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, accent.gamma_multiply(0.5));
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, accent);
    v.widgets.active.bg_stroke = egui::Stroke::new(2.0, accent);
}

/// The title with each letter on its own part of the rainbow, flowing left to right.
fn rainbow_title(ui: &egui::Ui, text: &str, t: f64) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Heading.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, ch) in text.chars().enumerate() {
        let format = egui::text::TextFormat {
            font_id: font.clone(),
            color: rainbow(t * 0.25 + i as f64 * 0.06),
            ..Default::default()
        };
        job.append(&ch.to_string(), 0.0, format);
    }
    job
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        // The RGB look is made for a dark background.
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        let mut app = Self {
            settings: cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default(),
            links: String::new(),
            notice: String::new(),
            jobs: Vec::new(),
            engine: Default::default(),
            bin: engine::bin_dir(),
        };
        if engine::ready(&app.bin) {
            app.engine.lock().unwrap().ready = true;
        } else {
            app.run_engine(cc.egui_ctx.clone(), false);
        }
        // There's no installer, so without this Windows search can't find the app.
        if let (Ok(exe), Some(lnk)) = (std::env::current_exe(), shortcut_path()) {
            if app.settings.shortcut.as_ref() != Some(&exe) || !lnk.is_file() {
                app.settings.shortcut = Some(exe.clone());
                std::thread::spawn(move || make_shortcut(&lnk, &exe));
            }
        }
        app
    }

    /// Installs the engine, or updates yt-dlp, on a background thread.
    fn run_engine(&self, ctx: egui::Context, update: bool) {
        let (state, bin) = (self.engine.clone(), self.bin.clone());
        state.lock().unwrap().busy = true;
        std::thread::spawn(move || {
            let report = |msg: String| {
                state.lock().unwrap().message = msg;
                ctx.request_repaint();
            };
            let result = if update {
                engine::update(&bin, &report)
            } else {
                engine::install(&bin, &report).map(|_| "Engine ready.".into())
            };
            let mut s = state.lock().unwrap();
            s.busy = false;
            s.ready = engine::ready(&bin);
            s.message = result.unwrap_or_else(|e| format!("Engine problem: {e}"));
            ctx.request_repaint();
        });
    }

    /// Adds whatever text is on the clipboard to the links box, on a new line if the box already
    /// has something in it.
    fn paste_from_clipboard(&mut self) {
        let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            self.notice = "The clipboard has no text to paste.".into();
            return;
        }
        if !self.links.is_empty() && !self.links.ends_with('\n') {
            self.links.push('\n');
        }
        self.links.push_str(text);
        self.notice.clear();
    }

    fn start_downloads(&mut self, ctx: &egui::Context) {
        let mut not_links = Vec::new();
        for link in self.links.split_whitespace() {
            if !(link.starts_with("https://") || link.starts_with("http://")) {
                not_links.push(link);
                continue;
            }
            let ctx = ctx.clone();
            let job = job::start(link, self.settings.format, &self.settings.folder, &self.bin, move || ctx.request_repaint());
            self.jobs.push(job);
        }
        self.notice = if not_links.is_empty() { String::new() } else { "Left in the box: these aren't links (they must start with https://).".into() };
        self.links = not_links.join("\n");
    }

    fn top(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, t: f64) {
        let (busy, ready, message) = {
            let e = self.engine.lock().unwrap();
            (e.busy, e.ready, e.message.clone())
        };
        ui.horizontal(|ui| {
            ui.label(rainbow_title(ui, "Media Grabber", t));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if ready { "Update engine" } else { "Install engine" };
                if ui.add_enabled(!busy, egui::Button::new(label)).on_hover_text("Gets the newest yt-dlp, which keeps the sites working").clicked() {
                    self.run_engine(ctx.clone(), ready);
                }
                if busy {
                    ui.spinner();
                }
                ui.weak(message);
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Paste from clipboard").on_hover_text("Adds the link you copied to the box below").clicked() {
                self.paste_from_clipboard();
            }
        });
        ui.add(
            egui::TextEdit::multiline(&mut self.links)
                .hint_text("Paste links here: YouTube, TikTok, Instagram, X, SoundCloud. One per line for several.")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("format").width(190.0).selected_text(self.settings.format.label()).show_ui(ui, |ui| {
                for f in Format::ALL {
                    ui.selectable_value(&mut self.settings.format, f, f.label());
                }
            });
            if ui.button("Folder...").clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_directory(&self.settings.folder).pick_folder() {
                    self.settings.folder = dir;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = egui::RichText::new("  Download  ").strong().color(egui::Color32::BLACK);
                let go = egui::Button::new(label).fill(rainbow(t * 0.2));
                if ui.add_enabled(ready && !self.links.trim().is_empty(), go).clicked() {
                    self.start_downloads(ctx);
                }
                ui.add(egui::Label::new(egui::RichText::new(self.settings.folder.display().to_string()).weak()).truncate());
            });
        });
        if !self.notice.is_empty() {
            ui.colored_label(egui::Color32::from_rgb(230, 170, 60), &self.notice);
        }
    }

    fn queue(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(format!("Downloads ({})", self.jobs.len()));
            if ui.small_button("Clear finished").clicked() {
                self.jobs.retain(|j| j.lock().unwrap().status.active());
            }
        });
        let (mut cancel, mut remove) = (None, None);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, shared) in self.jobs.iter().enumerate().rev() {
                let job = shared.lock().unwrap();
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let name = if job.title.is_empty() { &job.url } else { &job.title };
                        ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if job.status.active() {
                                if ui.small_button("Cancel").clicked() {
                                    cancel = Some(i);
                                }
                            } else if ui.small_button("Remove").clicked() {
                                remove = Some(i);
                            }
                            ui.weak(job.format.label());
                        });
                    });
                    match &job.status {
                        Status::Starting => {
                            ui.add(egui::ProgressBar::new(0.0).animate(true).text("Starting..."));
                        }
                        Status::Downloading { percent, speed, eta } => {
                            let text = format!("{percent:.0}%   {speed}   {eta} left");
                            ui.add(egui::ProgressBar::new(percent / 100.0).text(text));
                        }
                        Status::Converting => {
                            ui.add(egui::ProgressBar::new(1.0).animate(true).text("Converting..."));
                        }
                        Status::Done(path) => {
                            ui.horizontal(|ui| {
                                ui.colored_label(egui::Color32::from_rgb(90, 190, 110), "Saved");
                                ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate());
                                if ui.small_button("Show in folder").clicked() {
                                    show_in_folder(path);
                                }
                            });
                        }
                        Status::Failed(e) => {
                            ui.colored_label(egui::Color32::from_rgb(230, 90, 80), e);
                        }
                        Status::Cancelled => {
                            ui.weak("Cancelled");
                        }
                    }
                });
            }
        });
        if let Some(i) = cancel {
            job::cancel(&self.jobs[i]);
        }
        if let Some(i) = remove {
            self.jobs.remove(i);
        }
    }
}

fn shortcut_path() -> Option<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    Some(appdata.join(r"Microsoft\Windows\Start Menu\Programs\Media Grabber.lnk"))
}

/// Writes (or repoints) the Start menu shortcut through Windows' own WScript.Shell.
/// A failure just means no shortcut; the next launch tries again since the .lnk is missing.
fn make_shortcut(lnk: &std::path::Path, exe: &std::path::Path) {
    let dir = exe.parent().unwrap_or(exe);
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath = {}; $s.WorkingDirectory = {}; $s.Description = 'Download videos and music'; $s.Save()",
        ps_quote(lnk),
        ps_quote(exe),
        ps_quote(dir)
    );
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    engine::hide_window(&mut cmd);
    let _ = cmd.status();
}

/// A PowerShell single-quoted string: nothing inside is expanded, and ' is doubled.
fn ps_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

fn show_in_folder(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let arg = if path.is_file() { format!("/select,\"{}\"", path.display()) } else { format!("\"{}\"", path.display()) };
    let _ = std::process::Command::new("explorer").raw_arg(arg).spawn();
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let t = ui.input(|i| i.time);
        // The lighting never stops moving, so keep drawing frames.
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let window = ui.max_rect();
        egui::CentralPanel::default().show(ui, |ui| {
            rgb_visuals(ui, t);
            self.top(ui, &ctx, t);
            ui.separator();
            self.queue(ui);
        });
        // Drawn last so the glow sits on top of the panel.
        rgb_frame(ui.painter(), window, t);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }
}

// Closing the window must not leave hidden downloads running.
impl Drop for App {
    fn drop(&mut self) {
        self.jobs.iter().for_each(job::cancel);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_paths_for_powershell() {
        let q = super::ps_quote(std::path::Path::new(r"C:\Users\O'Neil\$x\Media Grabber.exe"));
        assert_eq!(q, r"'C:\Users\O''Neil\$x\Media Grabber.exe'");
    }

    #[test]
    fn rainbow_starts_red_and_wraps() {
        let red = eframe::egui::Color32::from_rgb(255, 0, 0);
        assert_eq!(super::rainbow(0.0), red);
        assert_eq!(super::rainbow(1.0), red);
    }
}
