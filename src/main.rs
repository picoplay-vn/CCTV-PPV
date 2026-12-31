use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle};
use serde::{Deserialize, Serialize};
use std::{io::Read, net::{Ipv4Addr, SocketAddrV4, UdpSocket}, path::PathBuf, process::{Child, Command, Stdio}, sync::mpsc::{self, Receiver}, thread, time::{Duration, Instant}};

#[derive(Clone, Serialize, Deserialize)]
struct Camera { name: String, host: String, url: String }
#[derive(Serialize, Deserialize)]
struct Config { cameras: Vec<Camera>, dark: bool }
impl Default for Config { fn default() -> Self { Self { cameras: vec![], dark: false } } }
fn config_path() -> PathBuf { dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("cctv-ppv").join("config.json") }
fn recordings_dir() -> PathBuf { dirs::video_dir().unwrap_or_else(|| PathBuf::from(".")).join("CCTV-PPV") }
fn ffmpeg_path() -> PathBuf {
    std::env::current_exe().ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("ffmpeg.exe")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("ffmpeg"))
}
fn load() -> Config { std::fs::read(config_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
fn save(c: &Config) { let p=config_path(); if let Some(d)=p.parent() { let _=std::fs::create_dir_all(d); } if let Ok(b)=serde_json::to_vec_pretty(c) { let _=std::fs::write(p,b); } }

fn discover() -> Vec<Camera> {
    let Ok(sock)=UdpSocket::bind("0.0.0.0:0") else { return vec![] };
    let _=sock.set_read_timeout(Some(Duration::from_millis(350)));
    let probe=format!(r#"<?xml version="1.0" encoding="UTF-8"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:dn="http://www.onvif.org/ver10/network/wsdl"><e:Header><w:MessageID>uuid:{}</w:MessageID><w:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To><w:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</w:Action></e:Header><e:Body><d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types></d:Probe></e:Body></e:Envelope>"#,uuid::Uuid::new_v4());
    let _=sock.send_to(probe.as_bytes(),SocketAddrV4::new(Ipv4Addr::new(239,255,255,250),3702));
    let mut found=Vec::new(); let start=Instant::now(); let mut buf=[0u8;8192];
    while start.elapsed()<Duration::from_secs(3) {
        if let Ok((_,addr))=sock.recv_from(&mut buf) { let host=addr.ip().to_string(); if !found.iter().any(|c:&Camera|c.host==host) { found.push(Camera { name:format!("Camera {host}"),host,url:String::new() }); } }
    }
    found
}

struct Stream { child: Child, rx: Receiver<Vec<u8>>, texture: Option<TextureHandle>, last_frame:Option<Vec<u8>> }
impl Stream {
    fn start(url: &str) -> Result<Self,String> {
        if url.is_empty() { return Err("Nhập URL RTSP/HTTP trong Thiết bị".into()) }
        let mut child=Command::new(ffmpeg_path()).args(["-loglevel","error","-rtsp_transport","tcp","-i",url,"-an","-vf","fps=8,scale=640:360","-pix_fmt","rgb24","-f","rawvideo","pipe:1"]).stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn().map_err(|e|format!("Không mở được FFmpeg: {e}"))?;
        let mut out=child.stdout.take().ok_or("Không đọc được video")?; let (tx,rx)=mpsc::sync_channel(2);
        thread::spawn(move || { loop { let mut frame=vec![0;640*360*3]; if out.read_exact(&mut frame).is_err() || tx.send(frame).is_err() { break; } } });
        Ok(Self { child, rx, texture:None, last_frame:None })
    }
    fn update(&mut self, ctx:&egui::Context) { while let Ok(data)=self.rx.try_recv() { let img=ColorImage::from_rgb([640,360],&data); self.texture=Some(ctx.load_texture("stream",img,egui::TextureOptions::LINEAR)); self.last_frame=Some(data); } }
}
impl Drop for Stream { fn drop(&mut self) { let _=self.child.kill(); let _=self.child.wait(); } }

#[derive(PartialEq)] enum Page { Live, Playback, Devices, Settings }
struct App { config:Config, page:Page, selected:usize, layout:usize, stream:Option<Stream>, scan_rx:Option<Receiver<Vec<Camera>>>, edit:Option<usize>, form:Camera, status:String, recording:Option<Child>, playback_files:Vec<PathBuf>, playback:Option<PathBuf>, search:String }
impl App {
    fn new(cc:&eframe::CreationContext<'_>) -> Self { let config=load(); set_theme(&cc.egui_ctx,config.dark); Self { config,page:Page::Live,selected:0,layout:1,stream:None,scan_rx:None,edit:None,form:Camera{name:String::new(),host:String::new(),url:String::new()},status:String::new(),recording:None,playback_files:vec![],playback:None,search:String::new() } }
    fn select(&mut self,i:usize) { self.selected=i; self.stream=None; if let Some(c)=self.config.cameras.get(i) { match Stream::start(&c.url) { Ok(s)=>{self.stream=Some(s);self.status=String::new()},Err(e)=>self.status=e } } }
    fn scan(&mut self) { let (tx,rx)=mpsc::channel(); self.scan_rx=Some(rx); self.status="Đang quét ONVIF...".into(); thread::spawn(move||{let _=tx.send(discover());}); }
    fn record(&mut self) { if let Some(mut child)=self.recording.take() { let _=child.kill();let _=child.wait();self.status="Đã dừng ghi".into(); return }
        let Some(c)=self.config.cameras.get(self.selected) else {return}; if c.url.is_empty() {self.status="Camera chưa có URL".into();return} let dir=recordings_dir();let _=std::fs::create_dir_all(&dir);let path=dir.join(format!("camera-{}-{}.mkv",self.selected,chrono_stamp()));
        match Command::new(ffmpeg_path()).args(["-y","-loglevel","error","-rtsp_transport","tcp","-i",&c.url,"-c","copy"]).arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {Ok(p)=>{self.recording=Some(p);self.status=format!("Đang ghi: {}",path.display())},Err(e)=>self.status=format!("Không ghi được: {e}")}
    }
    fn refresh_files(&mut self) {self.playback_files=std::fs::read_dir(recordings_dir()).ok().into_iter().flatten().filter_map(|x|x.ok().map(|v|v.path())).filter(|p|p.extension().is_some_and(|e|e=="mkv")).collect();self.playback_files.sort();self.playback_files.reverse();}
    fn open_playback(&mut self,p:PathBuf) {self.playback=Some(p.clone());self.stream=None;match Stream::start(&p.to_string_lossy()){Ok(s)=>{self.stream=Some(s);self.status=String::new()},Err(e)=>self.status=e}}
    fn snapshot(&mut self) {if let Some(data)=self.stream.as_ref().and_then(|s|s.last_frame.as_ref()) {let dir=dirs::picture_dir().unwrap_or_else(||PathBuf::from(".")).join("CCTV-PPV");let _=std::fs::create_dir_all(&dir);let path=dir.join(format!("snapshot-{}.png",chrono_stamp()));if image::save_buffer(&path,data,640,360,image::ColorType::Rgb8).is_ok(){self.status=format!("Đã lưu {}",path.display());}}}
}
fn chrono_stamp()->String {format!("{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs())}
fn set_theme(ctx:&egui::Context,dark:bool) { if dark {ctx.set_visuals(egui::Visuals::dark())} else {ctx.set_visuals(egui::Visuals::light())} }

impl eframe::App for App {
    fn update(&mut self,ctx:&egui::Context,_frame:&mut eframe::Frame) {
        if let Some(rx)=&self.scan_rx {if let Ok(cams)=rx.try_recv(){let n=cams.len();for c in cams {if !self.config.cameras.iter().any(|x|x.host==c.host){self.config.cameras.push(c)}}save(&self.config);self.scan_rx=None;self.status=format!("Tìm thấy {n} thiết bị. Nhập URL luồng để xem.");}}
        if let Some(s)=&mut self.stream{s.update(ctx)}
        egui::TopBottomPanel::bottom("nav").show(ctx,|ui|{ui.horizontal_centered(|ui|{for (label,page) in [("◉ Trực tiếp",Page::Live),("◷ Xem lại",Page::Playback),("▣ Thiết bị",Page::Devices),("⚙ Cài đặt",Page::Settings)] {if ui.selectable_label(self.page==page,label).clicked(){if page==Page::Playback{self.refresh_files()}self.page=page;}}});if !self.status.is_empty(){ui.label(&self.status);}});
        if self.page==Page::Live || self.page==Page::Playback {egui::SidePanel::left("cameras").min_width(220.0).show(ctx,|ui|{ui.heading("Camera");ui.text_edit_singleline(&mut self.search);ui.separator();egui::ScrollArea::vertical().show(ui,|ui|{let items:Vec<_>=self.config.cameras.iter().enumerate().filter(|(_,c)|c.name.to_lowercase().contains(&self.search.to_lowercase())).map(|(i,c)|(i,c.name.clone())).collect();for (i,name) in items {if ui.selectable_label(self.selected==i,format!("●  {name}")).clicked(){self.select(i)}}});});}
        egui::CentralPanel::default().show(ctx,|ui| match self.page {Page::Live=>{ui.horizontal(|ui|{ui.heading("Xem trực tiếp");ui.separator();for (n,label) in [(1,"1"),(4,"4"),(9,"9")] {if ui.selectable_label(self.layout==n,label).clicked(){self.layout=n}}if ui.button("⛶").clicked(){ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true))}if ui.button("📷").clicked(){self.snapshot()}if ui.button(if self.recording.is_some(){"■ Dừng ghi"}else{"● Ghi hình"}).clicked(){self.record()}});ui.separator();if self.config.cameras.is_empty(){ui.centered_and_justified(|ui|{ui.label("Chưa có camera. Vào Thiết bị để quét hoặc thêm mới.");});}else{let cols=(self.layout as f32).sqrt() as usize;egui::Grid::new("grid").spacing([8.0,8.0]).show(ui,|ui|{for n in 0..self.layout.min(self.config.cameras.len()){let i=if self.layout==1{self.selected}else{n};let name=self.config.cameras[i].name.clone();egui::Frame::new().fill(Color32::from_rgb(36,40,49)).corner_radius(16.0).show(ui,|ui|{ui.set_min_size(egui::vec2(if self.layout==1{ui.available_width()-20.0}else{300.0},if self.layout==1{ui.available_height()-30.0}else{220.0}));if i==self.selected {if let Some(t)=self.stream.as_ref().and_then(|s|s.texture.as_ref()){ui.image(t);}else{ui.label(RichText::new("Không có tín hiệu").color(Color32::WHITE));}}else{ui.label(RichText::new("Chọn để xem").color(Color32::WHITE));}if ui.button(name).clicked(){self.select(i)}});if (n+1)%cols==0{ui.end_row()}}});}},Page::Playback=>{ui.heading("Xem lại");ui.horizontal(|ui|{if ui.button("Làm mới").clicked(){self.refresh_files()}ui.label("Bản ghi do ứng dụng tạo");});ui.separator();egui::ScrollArea::vertical().show(ui,|ui|{for p in self.playback_files.clone(){let label=p.file_name().unwrap_or_default().to_string_lossy().to_string();if ui.selectable_label(self.playback.as_ref()==Some(&p),label).clicked(){self.open_playback(p.clone());}if self.playback.as_ref()==Some(&p){if let Some(t)=self.stream.as_ref().and_then(|s|s.texture.as_ref()){ui.image(t);};ui.label("Mở bằng trình phát mặc định để tua bản ghi.");if ui.button("Mở bản ghi").clicked(){let _=Command::new("explorer").arg(&p).spawn();}}}});},Page::Devices=>{ui.horizontal(|ui|{ui.heading("Thiết bị");if ui.button("＋ Thêm").clicked(){self.edit=Some(self.config.cameras.len());self.form=Camera{name:String::new(),host:String::new(),url:String::new()}}if ui.button("⌕ Quét ONVIF").clicked(){self.scan()}});ui.separator();let list:Vec<_>=self.config.cameras.iter().cloned().enumerate().collect();for (i,c) in list{egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(18.0).inner_margin(20.0).show(ui,|ui|{ui.horizontal(|ui|{ui.label("▣");ui.vertical(|ui|{ui.strong(&c.name);ui.label(format!("{} · {}",c.host,if c.url.is_empty(){"Cần URL luồng"}else{"Đã cấu hình"}));});if ui.button("✎ Sửa").clicked(){self.edit=Some(i);self.form=c.clone()}if ui.button("Xóa").clicked(){self.config.cameras.remove(i);save(&self.config);self.stream=None;}});});ui.add_space(8.0);}},Page::Settings=>{ui.heading("Cài đặt");if ui.checkbox(&mut self.config.dark,"Chế độ tối (đen)").changed(){set_theme(ctx,self.config.dark);save(&self.config)}ui.label(format!("Bản ghi: {}",recordings_dir().display()));ui.label(format!("Cấu hình: {}",config_path().display()));}});
        if let Some(i)=self.edit {let mut open=true;egui::Window::new("Cấu hình camera").open(&mut open).show(ctx,|ui|{ui.label("Tên camera");ui.text_edit_singleline(&mut self.form.name);ui.label("Địa chỉ IP / tên máy");ui.text_edit_singleline(&mut self.form.host);ui.label("URL RTSP hoặc HTTP (có thể gồm tài khoản)");ui.text_edit_singleline(&mut self.form.url);ui.label("Ví dụ: rtsp://user:pass@192.168.1.10:554/stream1");if ui.button("Lưu").clicked(){if !self.form.name.trim().is_empty(){if i==self.config.cameras.len(){self.config.cameras.push(self.form.clone())}else{self.config.cameras[i]=self.form.clone()}save(&self.config);self.edit=None;}}});if !open{self.edit=None}}
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
fn main()->eframe::Result {eframe::run_native("CCTV PPV",eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([1280.0,800.0]),..Default::default()},Box::new(|cc|Ok(Box::new(App::new(cc)))))}
