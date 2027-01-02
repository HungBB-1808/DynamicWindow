//! Tiến trình phụ: chính file chạy này với một cờ riêng. Việc nặng làm ở đó để khi xong thì
//! bộ nhớ được trả hết, và có sập cũng không ảnh hưởng tới đảo.
use std::io::{BufReader, Read, Write};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::*;

pub type From = BufReader<ChildStdout>;

pub struct Helper<T> {
    args: Vec<String>,
    read: fn(&mut From) -> Option<T>,
    hwnd: isize,
    msg: u32,
    /// Đường đưa yêu cầu tới tiến trình đang chạy, và số của nó (0 là chưa mở xong).
    child: Option<Sender<String>>,
    pid: Arc<AtomicU32>,
    /// Lần mở thứ mấy, để bỏ qua tin báo kết thúc của tiến trình cũ.
    turn: u32,
    tell: Sender<(u32, Option<T>)>,
    got: Receiver<(u32, Option<T>)>,
    waiting: usize,
}

impl<T: Send + 'static> Helper<T> {
    /// Mỗi khi có trả lời, gửi `msg` tới `hwnd` để đánh thức vòng lặp chính.
    pub fn new(args: Vec<String>, read: fn(&mut From) -> Option<T>, hwnd: HWND, msg: u32) -> Self {
        let (tell, got) = channel();
        Self { args, read, hwnd: hwnd.0 as isize, msg, child: None, pid: Arc::default(), turn: 0, tell, got, waiting: 0 }
    }

    /// Mở một tiến trình mất tới gần 100 mili giây, nên mở ở luồng riêng để đảo không khựng.
    fn start(&mut self) -> Sender<String> {
        self.turn += 1;
        self.pid = Arc::default();
        let (line, lines) = channel::<String>();
        let (turn, tell, to, msg, read, args, pid) = (self.turn, self.tell.clone(), self.hwnd, self.msg, self.read, self.args.clone(), self.pid.clone());
        std::thread::spawn(move || {
            let wake = move || unsafe { let _ = PostMessageW(Some(HWND(to as _)), msg, WPARAM(0), LPARAM(0)); };
            let gone = |tell: &Sender<(u32, Option<T>)>| { let _ = tell.send((turn, None)); wake(); };
            let born = std::env::current_exe().and_then(|e| Command::new(e).args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn());
            let Ok(mut c) = born else { return gone(&tell) };
            let (mut input, output, id) = (c.stdin.take().unwrap(), c.stdout.take().unwrap(), c.id());
            // `kill` đến trước khi mở xong thì để lại dấu, và tiến trình này không còn ai cần.
            if pid.compare_exchange(0, id, SeqCst, SeqCst).is_err() { let _ = c.kill(); }
            let told = tell.clone();
            std::thread::spawn(move || {
                let mut from = BufReader::new(output);
                loop {
                    let g = read(&mut from);
                    let end = g.is_none();
                    if tell.send((turn, g)).is_err() || end { break; }
                    wake();
                }
                let _ = c.wait();
                wake();
            });
            for l in lines {
                // Tiến trình phụ được đưa cửa sổ lên trước. Quyền này chỉ cho được ngay sau khi người dùng
                // bấm vào đảo, nên phải cấp ở từng yêu cầu.
                unsafe { let _ = AllowSetForegroundWindow(id); }
                // Không ghi được là tiến trình đã dừng.
                if input.write_all(l.as_bytes()).is_err() { return gone(&told); }
            }
        });
        line
    }

    /// `line` phải kết thúc bằng dấu xuống dòng.
    pub fn ask(&mut self, line: &str) {
        self.waiting += 1;
        if self.child.is_none() { self.child = Some(self.start()); }
        if self.child.as_ref().is_some_and(|c| c.send(line.into()).is_ok()) { return; }
        let _ = self.tell.send((self.turn, None));
        unsafe { let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(0), LPARAM(0)); }
    }

    /// `Some(None)`: tiến trình phụ đã dừng khi còn việc.
    pub fn next(&mut self) -> Option<Option<T>> {
        loop {
            let (turn, g) = self.got.try_recv().ok()?;
            if g.is_some() { self.waiting = self.waiting.saturating_sub(1); return Some(g); }
            if turn != self.turn { continue; }
            // Dừng lúc đang rảnh thì không ai cần biết, lần hỏi sau sẽ mở tiến trình mới.
            self.child = None;
            if std::mem::take(&mut self.waiting) == 0 { continue; }
            return Some(None);
        }
    }

    pub fn idle(&self) -> bool { self.child.is_some() && self.waiting == 0 }
    /// Không trả lời nữa thì dẹp đi; lần hỏi sau sẽ mở tiến trình mới.
    pub fn kill(&mut self) {
        if self.child.take().is_none() { return; }
        // Luồng đọc còn giữ tiến trình này, nên số của nó chưa thể thuộc về ai khác.
        let pid = self.pid.swap(u32::MAX, SeqCst);
        if pid != 0 { unsafe { if let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, pid) { let _ = TerminateProcess(p, 1); let _ = CloseHandle(p); } } }
        // Lời báo dừng của nó không còn ai đợi.
        self.waiting = 0;
    }
    /// Đóng đường vào là tiến trình phụ tự kết thúc.
    pub fn rest(&mut self) { self.child = None; }
}

pub fn put(w: &mut impl Write, s: &[u8]) -> std::io::Result<()> { w.write_all(&(s.len() as u32).to_le_bytes())?; w.write_all(s) }
pub fn get_num(r: &mut impl Read) -> Option<u32> { let mut b = [0; 4]; r.read_exact(&mut b).ok()?; Some(u32::from_le_bytes(b)) }
pub fn get(r: &mut impl Read) -> Option<Vec<u8>> { let mut v = vec![0; get_num(r)?.min(64 << 20) as usize]; r.read_exact(&mut v).ok()?; Some(v) }
pub fn get_text(r: &mut impl Read) -> Option<String> { String::from_utf8(get(r)?).ok() }
