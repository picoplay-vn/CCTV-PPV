use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
struct Camera {
    name: String,
    host: String,
    url: String,
    #[serde(default)]
    xaddr: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}
#[derive(Serialize, Deserialize)]
struct Config {
    cameras: Vec<Camera>,
    dark: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            cameras: vec![],
            dark: false,
        }
    }
}
fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cctv-ppv")
        .join("config.json")
}
fn recordings_dir() -> PathBuf {
    dirs::video_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("CCTV-PPV")
}
fn ffmpeg_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("ffmpeg.exe")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("ffmpeg"))
}
fn load() -> Config {
    std::fs::read(config_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn save(c: &Config) {
    let p = config_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(b) = serde_json::to_vec_pretty(c) {
        let _ = std::fs::write(p, b);
    }
}

fn discover() -> Result<Vec<Camera>, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let devices = runtime.block_on(rtflow_onvif::discover(Duration::from_secs(3)))?;
    Ok(devices
        .into_iter()
        .filter_map(|d| {
            let host = url::Url::parse(&d.xaddr).ok()?.host_str()?.to_owned();
            Some(Camera {
                name: d.name.unwrap_or_else(|| format!("Camera {host}")),
                host,
                url: String::new(),
                xaddr: d.xaddr,
                username: String::new(),
                password: String::new(),
            })
        })
        .collect())
}
fn resolve(camera: &Camera) -> Result<String, String> {
    if camera.xaddr.is_empty() {
        return Err("Thiết bị không có địa chỉ ONVIF; hãy nhập URL RTSP".into());
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let details = runtime.block_on(rtflow_onvif::inspect(
        &camera.xaddr,
        Some(camera.username.clone()),
        Some(camera.password.clone()),
    ))?;
    let uri = details
        .profiles
        .into_iter()
        .find_map(|p| p.uri)
        .ok_or("Camera không trả về URL RTSP; hãy nhập thủ công")?;
    let mut parsed = url::Url::parse(&uri).map_err(|e| e.to_string())?;
    if !camera.username.is_empty() {
        parsed
            .set_username(&camera.username)
            .map_err(|_| "Tên đăng nhập không hợp lệ")?;
        parsed
            .set_password(Some(&camera.password))
            .map_err(|_| "Mật khẩu không hợp lệ")?;
    }
    Ok(parsed.to_string())
}

struct Stream {
    child: Child,
    rx: Receiver<Result<Vec<u8>, String>>,
    texture: Option<TextureHandle>,
    last_frame: Option<Vec<u8>>,
    error: Option<String>,
}
impl Stream {
    fn start(url: &str) -> Result<Self, String> {
        if url.is_empty() {
            return Err("Nhập URL RTSP/HTTP trong Thiết bị".into());
        }
        let mut child = Command::new(ffmpeg_path())
            .args([
                "-loglevel",
                "error",
                "-rtsp_transport",
                "tcp",
                "-i",
                url,
                "-an",
                "-vf",
                "fps=8,scale=640:360",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("Không mở được FFmpeg: {e}"))?;
        let mut out = child.stdout.take().ok_or("Không đọc được video")?;
        let mut err = child.stderr.take().ok_or("Không đọc được lỗi FFmpeg")?;
        let (tx, rx) = mpsc::sync_channel(2);
        let secret_url = url.to_owned();
        thread::spawn(move || loop {
            let mut frame = vec![0; 640 * 360 * 3];
            if out.read_exact(&mut frame).is_err() {
                let mut message = String::new();
                let _ = err.read_to_string(&mut message);
                let message = message.replace(&secret_url, "[địa chỉ luồng]");
                let _ = tx.try_send(Err(if message.trim().is_empty() {
                    "Luồng đã dừng hoặc không đọc được video".into()
                } else {
                    message
                }));
                break;
            }
            if tx.send(Ok(frame)).is_err() {
                break;
            }
        });
        Ok(Self {
            child,
            rx,
            texture: None,
            last_frame: None,
            error: None,
        })
    }
    fn update(&mut self, ctx: &egui::Context) {
        while let Ok(result) = self.rx.try_recv() {
            match result {
                Ok(data) => {
                    let img = ColorImage::from_rgb([640, 360], &data);
                    self.texture =
                        Some(ctx.load_texture("stream", img, egui::TextureOptions::LINEAR));
                    self.last_frame = Some(data);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(PartialEq)]
enum Page {
    Live,
    Playback,
    Devices,
    Settings,
}
struct App {
    config: Config,
    page: Page,
    selected: usize,
    layout: usize,
    stream: Option<Stream>,
    scan_rx: Option<Receiver<Result<Vec<Camera>, String>>>,
    resolve_rx: Option<Receiver<Result<String, String>>>,
    edit: Option<usize>,
    form: Camera,
    status: String,
    recording: Option<Child>,
    playback_files: Vec<PathBuf>,
    playback: Option<PathBuf>,
    search: String,
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = load();
        set_theme(&cc.egui_ctx, config.dark);
        set_font(&cc.egui_ctx);
        Self {
            config,
            page: Page::Live,
            selected: 0,
            layout: 1,
            stream: None,
            scan_rx: None,
            resolve_rx: None,
            edit: None,
            form: Camera {
                name: String::new(),
                host: String::new(),
                url: String::new(),
                xaddr: String::new(),
                username: String::new(),
                password: String::new(),
            },
            status: String::new(),
            recording: None,
            playback_files: vec![],
            playback: None,
            search: String::new(),
        }
    }
    fn select(&mut self, i: usize) {
        self.selected = i;
        self.stream = None;
        if let Some(c) = self.config.cameras.get(i) {
            match Stream::start(&c.url) {
                Ok(s) => {
                    self.stream = Some(s);
                    self.status = String::new()
                }
                Err(e) => self.status = e,
            }
        }
    }
    fn scan(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        self.status = "Đang quét ONVIF...".into();
        thread::spawn(move || {
            let _ = tx.send(discover());
        });
    }
    fn resolve_form(&mut self) {
        let camera = self.form.clone();
        let (tx, rx) = mpsc::channel();
        self.resolve_rx = Some(rx);
        self.status = "Đang lấy luồng ONVIF...".into();
        thread::spawn(move || {
            let _ = tx.send(resolve(&camera));
        });
    }
    fn record(&mut self) {
        if let Some(mut child) = self.recording.take() {
            let _ = child.kill();
            let _ = child.wait();
            self.status = "Đã dừng ghi".into();
            return;
        }
        let Some(c) = self.config.cameras.get(self.selected) else {
            return;
        };
        if c.url.is_empty() {
            self.status = "Camera chưa có URL".into();
            return;
        }
        let dir = recordings_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("camera-{}-{}.mkv", self.selected, chrono_stamp()));
        match Command::new(ffmpeg_path())
            .args([
                "-y",
                "-loglevel",
                "error",
                "-rtsp_transport",
                "tcp",
                "-i",
                &c.url,
                "-c",
                "copy",
            ])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(p) => {
                self.recording = Some(p);
                self.status = format!("Đang ghi: {}", path.display())
            }
            Err(e) => self.status = format!("Không ghi được: {e}"),
        }
    }
    fn refresh_files(&mut self) {
        self.playback_files = std::fs::read_dir(recordings_dir())
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|x| x.ok().map(|v| v.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "mkv"))
            .collect();
        self.playback_files.sort();
        self.playback_files.reverse();
    }
    fn open_playback(&mut self, p: PathBuf) {
        self.playback = Some(p.clone());
        self.stream = None;
        match Stream::start(&p.to_string_lossy()) {
            Ok(s) => {
                self.stream = Some(s);
                self.status = String::new()
            }
            Err(e) => self.status = e,
        }
    }
    fn snapshot(&mut self) {
        if let Some(data) = self.stream.as_ref().and_then(|s| s.last_frame.as_ref()) {
            let dir = dirs::picture_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("CCTV-PPV");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("snapshot-{}.png", chrono_stamp()));
            if image::save_buffer(&path, data, 640, 360, image::ColorType::Rgb8).is_ok() {
                self.status = format!("Đã lưu {}", path.display());
            }
        }
    }
}
fn chrono_stamp() -> String {
    format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    )
}
fn set_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = if dark {
        Color32::from_rgb(0, 0, 0)
    } else {
        Color32::from_rgb(237, 240, 246)
    };
    visuals.window_fill = if dark {
        Color32::from_rgb(15, 15, 18)
    } else {
        Color32::WHITE
    };
    visuals.widgets.active.bg_fill = Color32::from_rgb(52, 102, 235);
    visuals.widgets.hovered.bg_fill = if dark {
        Color32::from_rgb(30, 35, 48)
    } else {
        Color32::from_rgb(226, 234, 250)
    };
    ctx.set_visuals(visuals);
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 12.0);
    style.spacing.button_padding = egui::vec2(16.0, 10.0);
    ctx.set_style(style);
}
fn set_font(ctx: &egui::Context) {
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "Segoe UI".into());
        ctx.set_fonts(fonts);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.scan_rx {
            if let Ok(result) = rx.try_recv() {
                self.scan_rx = None;
                match result {
                    Ok(cams) => {
                        let n = cams.len();
                        for c in cams {
                            if !self.config.cameras.iter().any(|x| x.xaddr == c.xaddr) {
                                self.config.cameras.push(c);
                            }
                        }
                        save(&self.config);
                        self.status =
                            format!("Tìm thấy {n} thiết bị ONVIF. Mở thiết bị để lấy luồng.");
                    }
                    Err(e) => self.status = format!("Quét thất bại: {e}"),
                }
            }
        }
        if let Some(rx) = &self.resolve_rx {
            if let Ok(result) = rx.try_recv() {
                self.resolve_rx = None;
                match result {
                    Ok(uri) => {
                        self.form.url = uri;
                        self.status = "Đã lấy URL luồng. Bấm Lưu để xem.".into()
                    }
                    Err(e) => self.status = format!("Không lấy được luồng: {e}"),
                }
            }
        }
        if let Some(stream) = &mut self.stream {
            stream.update(ctx);
        }
        let dark = self.config.dark;
        let card = if dark {
            Color32::from_rgb(12, 12, 15)
        } else {
            Color32::WHITE
        };
        let video = Color32::from_rgb(35, 39, 48);
        let ink = if dark {
            Color32::WHITE
        } else {
            Color32::from_rgb(31, 37, 49)
        };
        let muted = if dark {
            Color32::from_rgb(162, 169, 181)
        } else {
            Color32::from_rgb(94, 103, 120)
        };
        egui::TopBottomPanel::bottom("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(if dark {
                        Color32::BLACK
                    } else {
                        Color32::from_rgb(237, 240, 246)
                    })
                    .inner_margin(egui::Margin::symmetric(24, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    for (label, page) in [
                        ("◉  Trực tiếp", Page::Live),
                        ("◷  Xem lại", Page::Playback),
                        ("▣  Thiết bị", Page::Devices),
                        ("⚙  Cài đặt", Page::Settings),
                    ] {
                        if ui.selectable_label(self.page == page, label).clicked() {
                            if page == Page::Playback {
                                self.refresh_files();
                            }
                            self.page = page;
                        }
                    }
                });
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).color(muted));
                }
            });
        if self.page == Page::Live || self.page == Page::Playback {
            egui::SidePanel::left("camera_list")
                .resizable(false)
                .exact_width(240.0)
                .frame(
                    egui::Frame::new()
                        .fill(card)
                        .inner_margin(egui::Margin::same(18))
                        .corner_radius(22.0),
                )
                .show(ctx, |ui| {
                    ui.add_space(12.0);
                    ui.heading(RichText::new("Camera").size(25.0).color(ink));
                    ui.add_space(8.0);
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Tìm camera..."));
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let items: Vec<_> = self
                            .config
                            .cameras
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| {
                                c.name.to_lowercase().contains(&self.search.to_lowercase())
                            })
                            .map(|(i, c)| (i, c.name.clone(), !c.url.is_empty()))
                            .collect();
                        for (i, name, ready) in items {
                            let dot = if ready { "●" } else { "○" };
                            if ui
                                .add_sized(
                                    [ui.available_width(), 40.0],
                                    egui::Button::new(format!("{dot}   {name}"))
                                        .fill(if self.selected == i {
                                            Color32::from_rgb(229, 236, 253)
                                        } else {
                                            card
                                        })
                                        .corner_radius(16.0),
                                )
                                .clicked()
                            {
                                self.select(i);
                            }
                        }
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin::same(18)))
            .show(ctx, |ui| match self.page {
                Page::Live => {
                    ui.horizontal(|ui| {
                        ui.heading(RichText::new("Xem trực tiếp").size(25.0).color(ink));
                        ui.separator();
                        for (n, label) in [(1, "1 ô"), (4, "4 ô"), (9, "9 ô")] {
                            if ui.selectable_label(self.layout == n, label).clicked() {
                                self.layout = n;
                            }
                        }
                        if ui.button("⛶ Toàn màn hình").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                        }
                        if ui.button("📷 Chụp ảnh").clicked() {
                            self.snapshot();
                        }
                        if ui
                            .button(if self.recording.is_some() {
                                "■ Dừng ghi"
                            } else {
                                "● Ghi hình"
                            })
                            .clicked()
                        {
                            self.record();
                        }
                    });
                    ui.add_space(12.0);
                    if self.config.cameras.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                "Chưa có camera. Vào Thiết bị để quét ONVIF hoặc thêm URL RTSP.",
                            );
                        });
                    } else {
                        let cols = (self.layout as f32).sqrt() as usize;
                        let count = self.layout.min(self.config.cameras.len());
                        let gap = 12.0;
                        let tile_width = (ui.available_width()
                            - gap * (cols.saturating_sub(1)) as f32)
                            / cols as f32;
                        let tile_height = if self.layout == 1 {
                            ui.available_height() - 16.0
                        } else {
                            (tile_width * 0.60).max(150.0)
                        };
                        egui::Grid::new("camera_grid")
                            .spacing([gap, gap])
                            .show(ui, |ui| {
                                for n in 0..count {
                                    let i = if self.layout == 1 {
                                        self.selected.min(self.config.cameras.len() - 1)
                                    } else {
                                        n
                                    };
                                    let name = self.config.cameras[i].name.clone();
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(tile_width, tile_height),
                                        egui::Sense::click(),
                                    );
                                    ui.painter().rect_filled(rect, 22.0, video);
                                    if i == self.selected {
                                        if let Some(texture) =
                                            self.stream.as_ref().and_then(|s| s.texture.as_ref())
                                        {
                                            ui.put(
                                                rect.shrink(6.0),
                                                egui::Image::new(texture)
                                                    .fit_to_exact_size(rect.shrink(6.0).size()),
                                            );
                                        } else {
                                            let message = self
                                                .stream
                                                .as_ref()
                                                .and_then(|s| s.error.as_deref())
                                                .unwrap_or("Đang kết nối / chưa có tín hiệu");
                                            let display = if message.chars().count() > 90 {
                                                format!(
                                                    "{}…",
                                                    message.chars().take(90).collect::<String>()
                                                )
                                            } else {
                                                message.to_owned()
                                            };
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                display,
                                                egui::FontId::proportional(18.0),
                                                Color32::from_rgb(170, 178, 190),
                                            );
                                        }
                                        ui.painter().rect_stroke(
                                            rect,
                                            22.0,
                                            egui::Stroke::new(3.0, Color32::from_rgb(52, 102, 235)),
                                            egui::StrokeKind::Outside,
                                        );
                                    }
                                    let tag = egui::Rect::from_min_size(
                                        rect.left_bottom() + egui::vec2(16.0, -48.0),
                                        egui::vec2(
                                            (name.chars().count() as f32 * 9.0 + 30.0)
                                                .min(tile_width - 32.0),
                                            32.0,
                                        ),
                                    );
                                    ui.painter().rect_filled(
                                        tag,
                                        16.0,
                                        Color32::from_rgb(17, 22, 31),
                                    );
                                    ui.painter().text(
                                        tag.center(),
                                        egui::Align2::CENTER_CENTER,
                                        &name,
                                        egui::FontId::proportional(16.0),
                                        Color32::WHITE,
                                    );
                                    if response.clicked() {
                                        self.select(i);
                                    }
                                    if (n + 1) % cols == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    }
                }
                Page::Playback => {
                    ui.heading(RichText::new("Xem lại").size(25.0));
                    if ui.button("Làm mới bản ghi").clicked() {
                        self.refresh_files();
                    }
                    ui.add_space(12.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for path in self.playback_files.clone() {
                            let name = path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string();
                            if ui
                                .selectable_label(self.playback.as_ref() == Some(&path), name)
                                .clicked()
                            {
                                self.open_playback(path.clone());
                            }
                        }
                        if let Some(texture) = self.stream.as_ref().and_then(|s| s.texture.as_ref())
                        {
                            ui.image(texture);
                        }
                    });
                }
                Page::Devices => {
                    ui.horizontal(|ui| {
                        ui.heading(RichText::new("Thiết bị").size(28.0).color(ink));
                        if ui.button("＋  Thêm camera").clicked() {
                            self.edit = Some(self.config.cameras.len());
                            self.form = Camera {
                                name: String::new(),
                                host: String::new(),
                                url: String::new(),
                                xaddr: String::new(),
                                username: String::new(),
                                password: String::new(),
                            };
                        }
                        if ui.button("⌕  Quét ONVIF").clicked() {
                            self.scan();
                        }
                    });
                    ui.add_space(18.0);
                    let items: Vec<_> = self.config.cameras.iter().cloned().enumerate().collect();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (i, c) in items {
                            egui::Frame::new()
                                .fill(card)
                                .corner_radius(22.0)
                                .inner_margin(egui::Margin::same(18))
                                .show(ui, |ui| {
                                    ui.set_min_width((ui.available_width() - 40.0).max(300.0));
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("▣")
                                                .size(28.0)
                                                .color(Color32::from_rgb(52, 102, 235)),
                                        );
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(&c.name)
                                                    .size(20.0)
                                                    .strong()
                                                    .color(ink),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}  ·  {}",
                                                    c.host,
                                                    if c.url.is_empty() {
                                                        "Cần cấu hình luồng"
                                                    } else {
                                                        "Đã cấu hình"
                                                    }
                                                ))
                                                .color(muted),
                                            );
                                        });
                                        if ui.button("Sửa").clicked() {
                                            self.edit = Some(i);
                                            self.form = c.clone();
                                        }
                                        if ui.button("Xóa").clicked() {
                                            self.config.cameras.remove(i);
                                            save(&self.config);
                                            self.stream = None;
                                        }
                                    });
                                });
                            ui.add_space(10.0);
                        }
                    });
                }
                Page::Settings => {
                    ui.heading(RichText::new("Cài đặt").size(28.0));
                    ui.add_space(16.0);
                    if ui
                        .checkbox(&mut self.config.dark, "Chế độ tối (đen)")
                        .changed()
                    {
                        set_theme(ctx, self.config.dark);
                        save(&self.config);
                    }
                    ui.label(format!("Bản ghi: {}", recordings_dir().display()));
                    ui.label(format!("Cấu hình: {}", config_path().display()));
                }
            });
        if let Some(i) = self.edit {
            let mut open = true;
            egui::Window::new("Cấu hình camera")
                .open(&mut open)
                .min_width(460.0)
                .show(ctx, |ui| {
                    ui.label("Tên camera");
                    ui.text_edit_singleline(&mut self.form.name);
                    ui.label("Địa chỉ IP");
                    ui.text_edit_singleline(&mut self.form.host);
                    ui.label("Tài khoản camera / đầu ghi");
                    ui.text_edit_singleline(&mut self.form.username);
                    ui.label("Mật khẩu");
                    ui.add(egui::TextEdit::singleline(&mut self.form.password).password(true));
                    ui.label("Địa chỉ ONVIF");
                    ui.text_edit_singleline(&mut self.form.xaddr);
                    if ui.button("Tự lấy URL RTSP từ ONVIF").clicked() {
                        self.resolve_form();
                    }
                    ui.label("URL RTSP / HTTP");
                    ui.text_edit_singleline(&mut self.form.url);
                    ui.label("Nếu ONVIF không trả về luồng, nhập URL RTSP của thiết bị tại đây.");
                    if ui.button("Lưu camera").clicked() && !self.form.name.trim().is_empty() {
                        if i == self.config.cameras.len() {
                            self.config.cameras.push(self.form.clone());
                        } else {
                            self.config.cameras[i] = self.form.clone();
                        }
                        save(&self.config);
                        self.edit = None;
                    }
                });
            if !open {
                self.edit = None;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
fn main() -> eframe::Result {
    let icon = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .expect("icon")
        .resize(256, 256, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_icon(egui::IconData {
            rgba: icon.into_raw(),
            width: 256,
            height: 256,
        });
    eframe::run_native(
        "CCTV PPV",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
