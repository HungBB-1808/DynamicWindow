//! Tiến trình phụ: chính file chạy này với một cờ riêng. Việc nặng làm ở đó để khi xong thì
//! bộ nhớ được trả hết, và có sập cũng không ảnh hưởng tới đảo.
use std::io::{BufReader, Read, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub type From = BufReader<ChildStdout>;

pub struct Helper<T> {
    args: Vec<String>,
    read: fn(&mut From) -> Option<T>,
    hwnd: isize,
    msg: u32,
    child: Option<ChildStdin>,
    pid: u32,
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
        Self { args, read, hwnd: hwnd.0 as isize, msg, child: None, pid: 0, turn: 0, tell, got, waiting: 0 }
    }

    fn start(&mut self) -> std::io::Result<ChildStdin> {
        let mut c = Command::new(std::env::current_exe()?).args(&self.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        self.pid = c.id();
        let (input, output) = (c.stdin.take().unwrap(), c.stdout.take().unwrap());
        self.turn += 1;
        let (turn, tell, to, msg, read) = (self.turn, self.tell.clone(), self.hwnd, self.msg, self.read);
        std::thread::spawn(move || {
            let wake = || unsafe { let _ = PostMessageW(Some(HWND(to as _)), msg, WPARAM(0), LPARAM(0)); };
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
        Ok(input)
    }

    /// `line` phải kết thúc bằng dấu xuống dòng.
    pub fn ask(&mut self, line: &str) {
        if self.child.is_none() { self.child = self.start().ok(); }
        self.waiting += 1;
        // Tiến trình phụ được đưa cửa sổ lên trước. Quyền này chỉ cho được ngay sau khi người dùng
        // bấm vào đảo, nên phải cấp ở từng yêu cầu.
        unsafe { let _ = AllowSetForegroundWindow(self.pid); }
        let sent = self.child.as_mut().is_some_and(|c| c.write_all(line.as_bytes()).is_ok());
        if !sent { let _ = self.tell.send((self.turn, None)); }
    }

    /// `Some(None)`: tiến trình phụ đã dừng khi còn việc.
    pub fn next(&mut self) -> Option<Option<T>> {
        loop {
            let (turn, g) = self.got.try_recv().ok()?;
            if g.is_some() { self.waiting = self.waiting.saturating_sub(1); return Some(g); }
            if turn != self.turn || self.waiting == 0 { continue; }
            (self.waiting, self.child) = (0, None);
            return Some(None);
        }
    }

    pub fn idle(&self) -> bool { self.child.is_some() && self.waiting == 0 }
    /// Đóng đường vào là tiến trình phụ tự kết thúc.
    pub fn rest(&mut self) { self.child = None; }
}

pub fn put(w: &mut impl Write, s: &[u8]) -> std::io::Result<()> { w.write_all(&(s.len() as u32).to_le_bytes())?; w.write_all(s) }
pub fn get_num(r: &mut impl Read) -> Option<u32> { let mut b = [0; 4]; r.read_exact(&mut b).ok()?; Some(u32::from_le_bytes(b)) }
pub fn get(r: &mut impl Read) -> Option<Vec<u8>> { let mut v = vec![0; get_num(r)?.min(64 << 20) as usize]; r.read_exact(&mut v).ok()?; Some(v) }
pub fn get_text(r: &mut impl Read) -> Option<String> { String::from_utf8(get(r)?).ok() }
