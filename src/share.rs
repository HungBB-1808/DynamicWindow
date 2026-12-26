//! Kéo thả lên đảo: chọn nơi gửi, chọn người nhận, và khay giữ tạm.
use super::*;
use crate::apps::{Ask, Got as Shown, Shell};
use crate::chat::{zalo_window, Chat, Got, Person, Site};
use crate::gpu::{Bitmap, Font};
use crate::shelf::{Item, Shelf};
use crate::strip::{Cell as Choice, Face, Strip};
use crate::ui::{Say, Tile, DONE, SEND, TRAY, WARN};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pick { Keep, Open, Save, Messenger, Zalo, Gmail, Copy, Remove }

/// Việc đã nhờ tiến trình gửi tin, theo thứ tự.
enum Asked { Check, People(Site), Send(Vec<Item>, String) }

pub struct Share {
    shelf: Shelf,
    chat: Chat,
    asked: VecDeque<Asked>,
    shell: Shell,
    /// Thứ đang chờ chọn nơi gửi. Rỗng khi còn đang kéo, vì chưa được thả thì chưa có nội dung.
    held: Vec<Item>,
    picks: Vec<Pick>,
    /// Đang ở bước chọn người, và những người lần trước đã đọc được.
    choosing: Option<Site>,
    people: HashMap<char, Vec<Person>>,
    zalo: Option<HWND>,
    /// Ảnh nhỏ của từng mục, kèm điểm ảnh gốc để vẽ hình bay theo chuột.
    pics: HashMap<PathBuf, Option<(Bitmap, crate::apps::Icon)>>,
    saved: (Sender<std::io::Result<&'static str>>, Receiver<std::io::Result<&'static str>>),
    /// Nơi lưu thay cho thư mục thật khi chạy thử.
    test: Option<PathBuf>,
    /// Zalo cũng là cửa sổ giả.
    fake: bool,
}

impl Share {
    pub fn new(touch: HWND, dir: &std::path::Path, debug: bool) -> Self {
        let shelf = Shelf::load(dir);
        if let Err(e) = crate::shelf::listen(touch, shelf.folder()) { log::line(&format!("Không nhận được kéo thả: {e}")); }
        let host = std::env::var("DW_CHAT_HOST").ok().filter(|_| debug);
        let fake = host.is_some();
        Self {
            shelf, fake, chat: Chat::new(touch, WM_CHAT, host), asked: VecDeque::new(), shell: Shell::new(touch, WM_CHAT),
            held: Vec::new(), picks: Vec::new(), choosing: None, people: HashMap::new(), zalo: None, pics: HashMap::new(), saved: channel(),
            test: debug.then(|| dir.join("saved")),
        }
    }
    /// Ảnh nhỏ thuộc về thiết bị đồ hoạ cũ.
    pub fn forget_pics(&mut self) { self.pics.clear(); }
}

/// Màu ổn định cho từng người.
fn tint(id: &str) -> [f32; 3] {
    const C: [[f32; 3]; 6] = [[0.36, 0.45, 0.95], [0.80, 0.33, 0.62], [0.16, 0.60, 0.52], [0.86, 0.45, 0.20], [0.52, 0.36, 0.88], [0.20, 0.55, 0.80]];
    C[id.bytes().fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)) % C.len()]
}

/// Chữ cái đầu của từ đầu và từ cuối trong tên.
fn initials(name: &str) -> String {
    let w: Vec<char> = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).collect();
    match w.as_slice() { [] => "?".into(), [a] => a.to_uppercase().collect(), [a, .., b] => a.to_uppercase().chain(b.to_uppercase()).collect() }
}

impl App {
    /// Báo ngắn trên viên thuốc.
    pub fn say(&mut self, icon: &'static str, text: &str, bad: bool, secs: f32) {
        self.set_open(false);
        self.ui.say = Say { icon, text: text.into(), w: self.gpu.measure(text, Font::Small), bad };
        if self.hidden { return; }
        self.hud = Some((Compact::Note, Instant::now() + Duration::from_secs_f32(secs)));
        self.sync();
        self.retarget();
    }

    fn open_strip(&mut self, title: String, cells: Vec<Choice>) {
        let mut s = Strip::new(title);
        s.fill(cells);
        self.ui.strip = Some(s);
        self.ui.hot = None;
        self.hud = None;
        self.opened = true;
        self.close_at = None;
        self.release_at = None;
        self.ensure_capture();
        self.sync();
        self.retarget();
    }

    /// Hàng nơi gửi. `items` rỗng khi thứ đó vẫn đang được kéo.
    fn offer(&mut self, title: String, items: Vec<Item>) {
        let share = &mut self.share;
        share.zalo = zalo_window(share.fake);
        share.choosing = None;
        let stored = !items.is_empty();
        share.held = items;
        let mut p = if stored { vec![Pick::Open, Pick::Messenger, Pick::Gmail, Pick::Save, Pick::Copy, Pick::Remove] }
            else { vec![Pick::Keep, Pick::Messenger, Pick::Save, Pick::Gmail, Pick::Copy] };
        // Zalo đang mở thì đứng ngay sau Messenger, chưa mở thì nhường chỗ.
        p.insert(if share.zalo.is_some() { 2 } else { p.len() }, Pick::Zalo);
        if stored && share.held.len() > 1 { p.retain(|k| *k != Pick::Open); }
        let cells = p.iter().map(|k| {
            let (label, icon, tint) = match k {
                Pick::Keep => ("Giữ trên đảo", TRAY, [0.93, 0.56, 0.14]),
                Pick::Open => ("Mở", "\u{E8E5}", [0.93, 0.56, 0.14]),
                Pick::Save => ("Lưu về máy", "\u{E896}", [0.18, 0.62, 0.42]),
                Pick::Messenger => ("Messenger", "\u{E8BD}", [0.42, 0.36, 0.98]),
                Pick::Zalo => ("Zalo", "", [0.0, 0.41, 1.0]),
                Pick::Gmail => ("Gmail", "\u{E715}", [0.86, 0.26, 0.22]),
                Pick::Copy => ("Sao chép", "\u{E8C8}", [0.38, 0.42, 0.50]),
                Pick::Remove => ("Bỏ ra", "\u{E74D}", [0.38, 0.42, 0.50]),
            };
            let face = if *k == Pick::Zalo { Face::Word("Zalo".into()) } else { Face::Icon(icon) };
            let mut c = Choice::new(label, face, tint);
            if *k == Pick::Zalo && share.zalo.is_none() { c.why = Some("Mở cửa sổ Zalo trước đã".into()); }
            c
        }).collect();
        share.picks = p;
        share.asked.push_back(Asked::Check);
        share.chat.check();
        self.open_strip(title, cells);
    }

    pub fn point(&mut self, at: Option<(f32, f32)>) {
        if let Some(s) = &mut self.ui.strip { s.point(at); self.wake(); }
    }

    pub fn drag_event(&mut self, e: shelf::Ev) {
        // Từ toạ độ màn hình sang toạ độ của bảng đang mở.
        let k = self.screen.scale;
        let left = self.screen.origin.0 as f32 + self.screen.left(OPEN_W * k);
        let top = self.screen.origin.1 as f32 + self.cfg.gap as f32 * k;
        let at = |x: i32, y: i32| (((x as f32 - left) / k).clamp(12.0, OPEN_W - 12.0), (y as f32 - top) / k);
        match e {
            shelf::Ev::Enter(name) => {
                self.time_up = None;
                self.pull = None;
                self.offer(name, Vec::new());
                self.raise();
            }
            shelf::Ev::Over(x, y) => {
                if !self.opened { return; }
                self.close_at = None;
                self.point(Some(at(x, y)));
                let ok = self.ui.strip.as_ref().is_none_or(|s| s.over.is_none_or(|i| s.usable(i)));
                shelf::ACCEPT.set(ok);
            }
            shelf::Ev::Leave => {
                self.point(None);
                self.close_at = Some(Instant::now() + Duration::from_millis(350));
            }
            shelf::Ev::Drop(x, y, items) => {
                if items.is_empty() { return self.say(WARN, "Không lấy được nội dung này", true, 3.0); }
                self.point(Some(at(x, y)));
                let over = self.ui.strip.as_ref().and_then(|s| s.over.filter(|i| s.usable(*i)));
                let pick = over.and_then(|i| self.share.picks.get(i).copied()).unwrap_or(Pick::Keep);
                self.share.held = items;
                self.act(pick);
            }
        }
    }

    /// Bấm vào một ô trên hàng đang mở.
    pub fn choose(&mut self, i: usize) {
        if !self.ui.strip.as_ref().is_some_and(|s| s.usable(i)) { return; }
        let Some(on) = self.share.choosing else {
            if let Some(p) = self.share.picks.get(i).copied() { self.act(p); }
            return;
        };
        let Some(to) = self.crowd(on).get(i).cloned() else { return };
        let items = std::mem::take(&mut self.share.held);
        if items.is_empty() { return; }
        self.share.chat.send(on, &to, &items);
        self.share.asked.push_back(Asked::Send(items, to.name.clone()));
        self.say(SEND, &format!("Đang gửi tới {}…", to.name), false, 70.0);
    }

    fn act(&mut self, p: Pick) {
        if p == Pick::Messenger { return self.pick_person(Site::Messenger); }
        if p == Pick::Zalo { return self.pick_person(Site::Zalo); }
        let items = std::mem::take(&mut self.share.held);
        match p {
            Pick::Messenger | Pick::Zalo => {}
            Pick::Keep => { self.keep(&items); self.say(TRAY, "Đã giữ trên đảo", false, 1.8); }
            Pick::Open => {
                if let Some(i) = items.first() { self.share.shell.ask(Ask::Open(i.path.display().to_string())); }
                self.set_open(false);
            }
            Pick::Remove => {
                self.share.shelf.remove(&items);
                self.shelf_changed();
                self.set_open(true);
            }
            Pick::Save => {
                let (tell, to, test) = (self.share.saved.0.clone(), self.touch.0 as isize, self.share.test.clone());
                self.say(DONE, "Đang lưu…", false, 30.0);
                std::thread::spawn(move || {
                    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
                    let _ = tell.send(shelf::save_copies(&items, test.as_deref()));
                    unsafe { let _ = PostMessageW(Some(HWND(to as _)), WM_CHAT, WPARAM(0), LPARAM(0)); }
                });
            }
            Pick::Copy | Pick::Gmail => {
                if shelf::to_clipboard(self.touch, &items).is_err() {
                    self.keep(&items);
                    return self.say(WARN, "Không chép được, đã giữ trên đảo", true, 4.0);
                }
                if p == Pick::Gmail {
                    self.share.shell.ask(Ask::Open("https://mail.google.com/mail/?view=cm&fs=1&tf=1".into()));
                    self.say(SEND, "Nhấn Ctrl+V trong thư để đính kèm", false, 9.0);
                } else { self.say(DONE, "Đã sao chép", false, 1.8); }
            }
        }
    }

    /// Zalo đổi giao diện thì có thể không đọc được danh sách nữa: mở Zalo và chép sẵn.
    fn hand_to_zalo(&mut self, h: HWND) {
        let items = std::mem::take(&mut self.share.held);
        self.keep(&items);
        if shelf::to_clipboard(self.touch, &items).is_err() { return self.say(WARN, "Không chép được, đã giữ trên đảo", true, 4.0); }
        dock::focus(h);
        self.say(SEND, "Chọn người trong Zalo rồi nhấn Ctrl+V", false, 7.0);
    }

    fn crowd(&self, on: Site) -> &[Person] { self.share.people.get(&on.key()).map_or(&[], |v| v.as_slice()) }

    fn pick_person(&mut self, on: Site) {
        self.share.choosing = Some(on);
        let title = format!("{}: gửi “{}” tới", on.name(), shelf::title(&self.share.held));
        let known = self.faces(on);
        self.open_strip(if known.is_empty() { "Đang tìm người nhắn gần đây…".into() } else { title }, known);
        // Vừa thả xong thì Windows chưa báo chuột đang ở đây; để đủ lâu cho người dùng chọn.
        self.close_at = Some(Instant::now() + Duration::from_secs(12));
        self.share.asked.push_back(Asked::People(on));
        self.share.chat.people(on);
    }

    fn faces(&self, on: Site) -> Vec<Choice> {
        self.crowd(on).iter().map(|p| {
            let mut c = Choice::new(&p.name, Face::Word(initials(&p.name)), tint(&p.id));
            if p.twin { c.why = Some("Có người trùng tên, hãy gửi trong Zalo".into()); }
            c
        }).collect()
    }

    fn keep(&mut self, items: &[Item]) {
        self.share.shelf.add(items);
        self.shelf_changed();
    }

    /// Đóng bảng giữa chừng thì thứ vừa thả được giữ lại trên đảo, không mất.
    pub fn strip_closed(&mut self) {
        let items = std::mem::take(&mut self.share.held);
        self.share.choosing = None;
        if items.iter().any(|i| !self.share.shelf.items.contains(i)) { self.keep(&items); }
    }

    pub fn shelf_changed(&mut self) {
        let px = (44.0 * self.screen.scale).ceil() as i32;
        let share = &mut self.share;
        share.pics.retain(|p, _| share.shelf.items.iter().any(|i| i.path == *p));
        for i in &share.shelf.items {
            if share.pics.contains_key(&i.path) { continue; }
            share.pics.insert(i.path.clone(), None);
            share.shell.ask(Ask::Thumb(i.path.display().to_string(), px));
        }
        self.ui.shelf = share.shelf.items.iter().map(|i| Tile { name: i.name(), pic: share.pics.get(&i.path).and_then(|p| p.as_ref()).map(|(b, i)| (b.clone(), i.w as f32, i.h as f32)) }).collect();
        self.sync();
    }

    fn picked(&self, h: Hit) -> Vec<Item> {
        match h {
            Hit::Item(i) => self.share.shelf.items.get(i).cloned().into_iter().collect(),
            _ => self.share.shelf.items.clone(),
        }
    }

    /// Bấm vào một mục trên khay: hỏi muốn đưa nó đi đâu.
    pub fn offer_stored(&mut self, h: Hit) {
        let items = self.picked(h);
        if !items.is_empty() { self.offer(shelf::title(&items), items); }
    }

    /// Kéo từ khay ra ngoài. Đảo thu lại trước để không che chỗ thả.
    pub fn lift_out(&mut self, h: Hit) -> Result<()> {
        let items = self.picked(h);
        self.pressed = false;
        self.inside = false;
        self.set_open(false);
        let end = Instant::now() + Duration::from_millis(240);
        while self.animating && Instant::now() < end {
            unsafe { WaitForSingleObject(self.surface.waitable, 20); }
            self.frame()?;
        }
        let held = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
        let look = items.first().and_then(|i| self.share.pics.get(&i.path)).and_then(|p| p.as_ref()).map(|(_, i)| (i.w, i.h, i.px.as_slice()));
        if held && !items.is_empty() && shelf::drag_out(&items, look) {
            self.share.shelf.remove(&items);
            self.shelf_changed();
        }
        unsafe { let _ = ReleaseCapture(); }
        self.last = Instant::now();
        Ok(())
    }

    /// Nhận kết quả từ các tiến trình phụ.
    pub fn share_poll(&mut self) {
        while let Ok(r) = self.share.saved.1.try_recv() {
            match r {
                Ok(place) => self.say(DONE, &format!("Đã lưu vào {place}"), false, 2.4),
                Err(e) => { log::line(&format!("Không lưu được: {e}")); self.say(WARN, "Không lưu được nội dung này", true, 4.0); }
            }
        }
        while let Some(g) = self.share.shell.next() {
            match g {
                Shown::Icon(path, _, Some(i)) => {
                    let pic = self.gpu.bitmap(i.w, i.h, &i.px).map(|b| (b, i));
                    if let Some(p) = self.share.pics.get_mut(&PathBuf::from(path)) { *p = pic; }
                    self.shelf_changed();
                }
                Shown::Opened(false) => self.say(WARN, "Không mở được", true, 3.0),
                _ => {}
            }
        }
        while let Some(g) = self.share.chat.next() {
            // Tiến trình phụ dừng thì mọi việc đang chờ đều hỏng.
            if matches!(g, Got::Gone) {
                log::line("Tiến trình gửi tin dừng giữa chừng");
                chat::unveil_all();
                while let Some(a) = self.share.asked.pop_front() { self.answered(a, Got::Failed("Phần gửi tin dừng giữa chừng".into())); }
                continue;
            }
            if let Some(a) = self.share.asked.pop_front() { self.answered(a, g); }
        }
        if !self.opened {
            if self.share.chat.idle() { self.share.chat.rest(); }
            if self.share.shell.idle() { self.share.shell.rest(); }
        }
    }

    fn answered(&mut self, a: Asked, g: Got) {
        match (a, g) {
            (Asked::Check, Got::Ready(ok)) => {
                if self.share.choosing.is_some() || !self.opened { return; }
                let i = self.share.picks.iter().position(|p| *p == Pick::Messenger);
                if let Some(c) = i.and_then(|i| self.ui.strip.as_mut()?.cell(i)) {
                    c.why = (!ok).then(|| "Mở Messenger trong trình duyệt trước đã".into());
                    self.dirty = true;
                }
            }
            (Asked::People(on), Got::People(v)) => {
                let new = v != self.crowd(on);
                self.share.people.insert(on.key(), v);
                if self.share.choosing != Some(on) || !self.opened { return; }
                let (title, faces) = (format!("{}: gửi “{}” tới", on.name(), shelf::title(&self.share.held)), self.faces(on));
                if let Some(s) = self.ui.strip.as_mut().filter(|_| new) { s.title = title; s.fill(faces); }
                self.wake();
            }
            (Asked::People(on), Got::Failed(why)) => {
                if self.share.choosing != Some(on) || !self.opened { return; }
                log::line(&format!("Không đọc được danh sách người trên {}: {why}", on.name()));
                if let (Site::Zalo, Some(h)) = (on, self.share.zalo) { return self.hand_to_zalo(h); }
                self.say(WARN, &why, true, 5.0);
            }
            (Asked::Send(_, name), Got::Sent) => self.say(DONE, &format!("Đã gửi tới {name}"), false, 2.6),
            (Asked::Send(items, _), Got::Failed(why)) => {
                log::line(&format!("Chưa gửi được: {why}"));
                self.keep(&items);
                self.say(WARN, &why, true, 7.0);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_for_faces() {
        assert_eq!(initials("Nguyễn Văn Ánh"), "NÁ");
        assert_eq!(initials("lớp"), "L");
        assert_eq!(initials("🙂"), "?");
        assert_eq!(tint("123"), tint("123"));
    }
}
