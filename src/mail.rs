//! Tin nhắn đến: hiện trên đảo, mở hoặc trả lời. Có ba nơi báo tin, và một tin có thể tới từ hai nơi:
//! thông báo của Windows, cửa sổ thông báo do ứng dụng tự vẽ (xem `popup`), và trang Messenger đang
//! hiện trên màn hình, vì lúc đó trang chỉ báo ngay trong trang.
//! Nội dung chỉ nằm trong bộ nhớ, không ghi ra đĩa và không ghi vào nhật ký.
use super::*;
use crate::answer::{self, Way};
use crate::apps::{self, Ask, Icon};
use crate::chat::{borrowed, goes_by, tidy, zalo_window, Person, Site, Web, BROWSERS};
use crate::face;
use crate::logo;
use crate::notes;
use crate::popup::Popups;
use crate::gpu::Bitmap;
use crate::reply::{self, Reply};
use crate::share::{initials, tint, Asked};
use crate::shelf::Item;
use crate::ui::{Letter, SEND, WARN};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

/// Windows không báo cho ứng dụng thường khi có tin mới, nên phải hỏi. Mỗi lần khoảng 1 ms CPU.
const EVERY: Duration = Duration::from_millis(1000);
/// Đọc lại trang Messenger đang báo có tin.
const REREAD: Duration = Duration::from_secs(4);
/// Hai nơi cùng báo một tin trong khoảng này thì chỉ tính một.
const TWICE: Duration = Duration::from_secs(20);
/// Tiêu đề thẻ không có nội dung tin, nên đợi xem nơi khác có báo đầy đủ hơn không.
const HOLD: Duration = Duration::from_secs(3);
/// Thẻ khuất lâu thì trình duyệt chỉ cho nó đổi tiêu đề mỗi phút một lần.
const SLOW: Duration = Duration::from_secs(150);
/// Chưa từng nhận được thông báo đầy đủ thì không cần đợi lâu như vậy.
const HOLD_SHORT: Duration = Duration::from_millis(1200);
/// Thẻ báo tin hiện bao lâu nếu không rê chuột tới, tính cả lúc bung ra.
const BANNER_FOR: Duration = Duration::from_millis(3000);
/// Tin tới lúc đảo đang bận thì còn đáng hiện bù trong bao lâu.
const FRESH_FOR: Duration = Duration::from_secs(60);
/// Coi như đã ngơi tay sau chừng này, và chờ việc đó lâu nhất bao lâu.
const HANDS_OFF: Duration = Duration::from_millis(700);
const HANDS_BUSY: Duration = Duration::from_secs(6);
/// Mở cửa sổ riêng để đọc tin dày nhất là chừng này, và hỏng mấy lần liền thì thôi.
const PEEK_EVERY: Duration = Duration::from_secs(4);
const PEEK_TRIES: u32 = 2;
/// Sau khi hỏng nhiều lần thì bao lâu mới thử lại.
const PEEK_REST: Duration = Duration::from_secs(300);
/// Người đã báo mà tin vẫn chưa đọc thì xem lại, vì tiêu đề không cho biết họ có nhắn thêm. Mỗi lần
/// chờ lâu gấp đôi lần trước, và chỉ vài lần rồi thôi.
const AGAIN: Duration = Duration::from_secs(20);
const AGAIN_TIMES: u32 = 4;
/// Trang ghi giờ tới từng phút, nên chỉ tin là vừa nhắn khi chưa quá chừng này phút.
const JUST_NOW: u32 = 3;
/// Không xem lại được trang thì trong khoảng này coi như vẫn là tin đã báo.
const UNSURE: Duration = Duration::from_secs(600);
/// Thông báo của Windows có thể tới sau khi đảo đã tự đọc được tin.
const LATE: Duration = Duration::from_secs(300);
/// Đang bận tay thì bao lâu thử xem lại một lần.
const RETRY: Duration = Duration::from_secs(1);
/// Số người trong danh sách, và số tin gần nhất giữ lại của mỗi người.
pub const MAX: usize = 5;
const KEPT: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum From { Zalo, Messenger, Other(&'static str) }

impl From {
    fn name(self) -> &'static str { match self { Self::Zalo => "Zalo", Self::Messenger => "Messenger", Self::Other(n) => n } }
    fn site(self) -> Option<Site> { match self { Self::Zalo => Some(Site::Zalo), Self::Messenger => Some(Site::Messenger), Self::Other(_) => None } }
}

/// Nơi báo tin: cửa sổ tự vẽ của ứng dụng, thông báo của Windows, trang đang hiện, hoặc tiêu đề thẻ (kèm
/// nội dung đọc trong cửa sổ riêng). Hai nơi đầu báo từng tin một. Hai nơi sau chỉ cho thấy tin cuối còn
/// chưa đọc, nên cùng một tin sẽ thấy đi thấy lại.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Via { Popup, Toast, Page, Title }

#[derive(Clone, PartialEq, Debug)]
pub struct Mail { from: From,
    /// Mã ứng dụng đã gửi, hoặc địa chỉ của trang web.
    app: String,
    /// Nơi lấy logo, xem `logo`.
    logo: String,
    who: String, text: String, at: String, face: Option<Icon>,
    /// Cách gọi lại ứng dụng qua chính thông báo, nếu có.
    way: Option<Way>,
    /// Các tin trước đó của cùng người, cũ nhất đứng đầu, và số tin chưa xem.
    old: Vec<String>, new: usize,
    /// Biết tin này từ đâu, và trang ghi nó tới từ bao nhiêu phút trước.
    via: Via, age: Option<u32> }

/// Thêm một tin. Cùng một người thì gom vào chung một mục và đưa lên đầu.
fn join(list: &mut Vec<Mail>, mut m: Mail) {
    let exact = list.iter().position(|o| o.from == m.from && o.who == m.who);
    let at = exact.or_else(|| {
        // Tiêu đề thẻ chỉ ghi tên gọi. Có hai người cùng tên gọi thì không đoán.
        let near = |o: &Mail| o.from == m.from && (m.text.is_empty() && goes_by(&o.who, &m.who) || o.text.is_empty() && o.old.is_empty() && goes_by(&m.who, &o.who));
        let mut hits = list.iter().enumerate().filter(|(_, o)| near(o)).map(|h| h.0);
        hits.next().filter(|_| hits.next().is_none())
    });
    if let Some(o) = at.map(|i| list.remove(i)) {
        if m.text.is_empty() { m.who = o.who; }
        // Biết tên trước rồi mới biết nội dung: vẫn là một tin.
        m.new = if o.text.is_empty() && o.new > 0 && !m.text.is_empty() { m.new.max(o.new) } else { m.new + o.new };
        // Mục chỉ đếm số tin thì số mới thay số cũ.
        if m.who != m.from.name() {
            m.old = o.old;
            if !o.text.is_empty() { m.old.push(o.text); }
            m.old.drain(..(m.old.len() + 1).saturating_sub(KEPT));
        }
        m.face = m.face.or(o.face);
        m.way = m.way.or(o.way);
    }
    list.insert(0, m);
    list.truncate(MAX);
}

/// Những tin Messenger đã hiện, để không báo lại. Vẫn nhớ khi người dùng đã xem hay xoá khỏi danh sách.
struct Past { start: Instant, all: Vec<Shown> }
struct Shown { who: String, text: String, via: Via,
    /// Lần cuối biết chắc đây là tin mới nhất của người đó.
    at: Instant }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Verdict { New,
    /// Chưa hiện nhưng đã cũ: đưa vào danh sách mà không báo.
    Quiet,
    /// Đã hiện rồi.
    Twice }

fn same_person(a: &str, b: &str) -> bool { a == b || goes_by(a, b) || goes_by(b, a) }
/// Nơi này có thể cắt ngắn tin mà nơi kia ghi đủ. Chữ quá ngắn thì phải giống hẳn.
fn same_text(a: &str, b: &str) -> bool { a == b || a.chars().count().min(b.chars().count()) >= 12 && (a.contains(b) || b.contains(a)) }

impl Past {
    fn new(start: Instant) -> Self { Self { start, all: Vec::new() } }

    /// Tin cuối đã biết của người này.
    fn last(&self, who: &str) -> Option<&Shown> { self.all.iter().filter(|s| same_person(&s.who, who)).max_by_key(|s| s.at) }

    fn judge(&self, m: &Mail, now: Instant) -> Verdict {
        if m.from != From::Messenger { return Verdict::New; }
        let (last, since) = (self.last(&m.who), |s: &Shown| now.saturating_duration_since(s.at));
        // Chỉ biết tên, không xem được nội dung.
        if m.text.is_empty() { return if last.is_some_and(|l| since(l) < UNSURE) { Verdict::Twice } else { Verdict::New }; }
        let same = self.all.iter().filter(|s| same_person(&s.who, &m.who) && !s.text.is_empty() && same_text(&s.text, &m.text)).max_by_key(|s| s.at);
        if matches!(m.via, Via::Popup | Via::Toast) {
            return if same.is_some_and(|s| matches!(s.via, Via::Page | Via::Title) && since(s) < LATE) { Verdict::Twice } else { Verdict::New };
        }
        if let Some(s) = same {
            // Cũng có khi người ta nhắn lại đúng chữ đó. Chỉ tin khi trang ghi là vừa mới tới, sau hẳn lần đã
            // biết. Cửa sổ riêng nằm khuất nên giờ ghi trong đó có thể chậm.
            let gap = if m.via == Via::Page { Duration::from_secs(m.age.unwrap_or(0) as u64 * 60 + 90) } else { UNSURE };
            return if m.age.is_some_and(|a| a <= JUST_NOW) && since(s) > gap { Verdict::New } else { Verdict::Twice };
        }
        // Muộn nhất thì tin này đã tới lúc nào. Tin vừa tới cũng đã được ghi là một phút, nên bớt đi một.
        let Some(sent) = m.age.filter(|a| *a > 1).and_then(|a| now.checked_sub(Duration::from_secs((a as u64 - 1) * 60))) else { return Verdict::New };
        if sent < self.start { return Verdict::Quiet; }
        match last {
            // Dòng này là tin mới nhất, mà lại tới trước tin đã hiện: vẫn là tin đó, viết theo cách khác.
            Some(l) if sent + Duration::from_secs(30) < l.at => if l.text.is_empty() { Verdict::Quiet } else { Verdict::Twice },
            _ => Verdict::New,
        }
    }

    /// Xét một tin rồi nhớ nó.
    fn take(&mut self, m: &Mail, now: Instant) -> Verdict {
        let v = self.judge(m, now);
        if m.from != From::Messenger { return v; }
        if v != Verdict::Twice {
            self.all.push(Shown { who: m.who.clone(), text: m.text.clone(), via: m.via, at: now });
            if self.all.len() > 120 { self.all.remove(0); }
        } else if let Some(s) = self.all.iter_mut().filter(|s| !m.text.is_empty() && same_person(&s.who, &m.who) && same_text(&s.text, &m.text)).max_by_key(|s| s.at) { s.at = now; }
        v
    }
}

type Line = (String, String, Option<Icon>, Option<u32>);

/// Thay những tin chỉ biết tên, hoặc chưa biết của ai, bằng nội dung đọc được.
fn reveal(mail: Vec<Mail>, rows: Vec<Line>, past: &Past, now: Instant) -> Vec<Mail> {
    let mut out: Vec<Mail> = Vec::new();
    let all: Vec<Mail> = rows.into_iter().map(|(who, text, face, age)| Mail { via: Via::Title, age, ..told_by_page(who, text, face) }).collect();
    let mut add = |m: &Mail| if !out.iter().any(|o| o.who == m.who && o.text == m.text) { out.push(m.clone()); };
    for m in &mail {
        if m.who.is_empty() {
            // Danh sách để tin mới nhất ở trên cùng.
            all.iter().rev().filter(|r| r.age.is_some_and(|a| a <= JUST_NOW) && past.judge(r, now) == Verdict::New).for_each(&mut add);
            continue;
        }
        let hits: Vec<&Mail> = all.iter().filter(|r| goes_by(&r.who, &m.who)).collect();
        // Người này không còn tin nào chưa đọc: tiêu đề nói về tin đã hiện.
        if hits.is_empty() { if past.last(&m.who).is_none() { add(m); } continue; }
        // Trùng tên ngắn thì không đoán là ai, trừ khi chỉ một người có tin chưa hiện.
        let fresh: Vec<&Mail> = hits.into_iter().filter(|r| past.judge(r, now) != Verdict::Twice).collect();
        match fresh[..] { [] => {} [r] => add(r), _ => add(m) }
    }
    out
}

impl Mail {
    fn can_answer(&self) -> bool { self.from.site().is_some() || self.way.as_ref().is_some_and(|w| w.can_reply()) }
}

/// Ứng dụng nhắn tin cài trên máy, nhận ra theo mã ứng dụng.
const APPS: [(&str, &str); 19] = [("telegram", "Telegram"), ("unigram", "Telegram"), ("ayugram", "Telegram"), ("64gram", "Telegram"), ("wechat", "WeChat"), ("weixin", "WeChat"),
    ("kakaotalk", "KakaoTalk"), ("im.riot", "Element"), ("snapchat", "Snapchat"), ("twitter", "X"), ("discord", "Discord"), ("whatsapp", "WhatsApp"), ("slack", "Slack"), ("teams", "Teams"),
    ("viber", "Viber"), ("skype", "Skype"), ("signal", "Signal"), ("linecorp", "LINE"), ("instagram", "Instagram")];
/// Trang nhắn tin trong trình duyệt, nhận ra theo tên miền trình duyệt ghi cùng thông báo.
const SITES: [(&str, From); 18] = [("x.com", From::Other("X")), ("twitter.com", From::Other("X")), ("app.slack.com", From::Other("Slack")), ("chat.google.com", From::Other("Google Chat")),
    ("messages.google.com", From::Other("Google Messages")), ("linkedin.com", From::Other("LinkedIn")), ("reddit.com", From::Other("Reddit")), ("tiktok.com", From::Other("TikTok")),
    ("teams.live.com", From::Other("Teams")), ("teams.cloud.microsoft", From::Other("Teams")),
    ("messenger.com", From::Messenger), ("facebook.com", From::Messenger), ("chat.zalo.me", From::Other("Zalo Web")),
    ("web.telegram.org", From::Other("Telegram")), ("web.whatsapp.com", From::Other("WhatsApp")), ("instagram.com", From::Other("Instagram")),
    ("discord.com", From::Other("Discord")), ("teams.microsoft.com", From::Other("Teams"))];
/// Trang thử trên máy này, chỉ dùng khi chạy với --debug.
const TEST: [(&str, From); 4] = [("tele.test", From::Other("Telegram")), ("127.0.0.1:8139", From::Messenger), ("www.facebook.com", From::Messenger), ("zalo.test", From::Zalo)];

fn site(host: &str, test: bool) -> Option<From> {
    let h = host.to_lowercase();
    if test { return TEST.iter().find(|t| t.0 == h).map(|t| t.1); }
    SITES.iter().find(|(d, _)| h == *d || h.strip_suffix(d).is_some_and(|s| s.ends_with('.'))).map(|s| s.1)
}

/// Nơi gửi, nếu đây là tin nhắn. `host` là tên miền do trình duyệt ghi, nếu là thông báo web.
fn source(app: &str, host: Option<&str>, test: bool) -> Option<From> {
    let id = app.to_lowercase();
    // Bản thử chỉ nhận thông báo do chính kịch bản thử gửi, không đụng tới tin thật.
    if test { return site(host?, true); }
    if id == "com.vng.zalo" { return Some(From::Zalo); }
    // Ứng dụng Messenger trong Microsoft Store.
    if id.starts_with("facebook.317180") { return Some(From::Messenger); }
    if let Some(h) = host { return site(h, false); }
    // Trang được cài như ứng dụng: mã ứng dụng bắt đầu bằng tên miền.
    if let Some(f) = id.split(['-', '_']).next().and_then(|h| site(h, false)) { return Some(f); }
    APPS.iter().find(|(k, _)| id.contains(k)).map(|a| From::Other(a.1))
}

/// Giữ một tên suốt đời chương trình. Số ứng dụng biết gửi tin rất ít nên không lo tốn bộ nhớ.
fn keep(name: &str) -> &'static str {
    static ALL: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut v = ALL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = v.iter().find(|n| **n == name) { return n; }
    let n: &'static str = Box::leak(name.to_string().into_boxed_str());
    v.push(n);
    n
}

/// Trang nhắn tin đang mở ở thẻ khuất, nhận ra theo tiêu đề có số tin chưa đọc: "(2) WhatsApp".
/// Trang nào cũng tự đặt được tiêu đề, nên phải khớp đúng cách từng trang này ghi.
fn waiting(title: &str) -> Option<(&'static str, &'static str, u32)> {
    let t = title.split(" - Memory usage").next().unwrap_or(title);
    let t = t.strip_suffix(" - Google Chrome").unwrap_or(t).trim();
    let (n, t) = match t.strip_prefix('(').and_then(|r| r.split_once(')')) {
        Some((n, r)) => match n.trim_end_matches('+').parse() { Ok(n) => (n, r.trim()), Err(_) => return None },
        None => (0, t),
    };
    let hit = |ok: bool, name, url| ok.then_some((name, url, n));
    hit(t == "WhatsApp" || t == "WhatsApp Web", "WhatsApp", "https://web.whatsapp.com/")
        .or_else(|| hit(t == "Discord" || t.starts_with("Discord | "), "Discord", "https://discord.com/channels/@me"))
        .or_else(|| hit(t == "Instagram" || t.starts_with("Instagram •"), "Instagram", "https://www.instagram.com/direct/inbox/"))
        .or_else(|| hit(t == "Telegram Web" || t == "Telegram", "Telegram", "https://web.telegram.org/"))
        .or_else(|| hit(t.ends_with("| Microsoft Teams"), "Teams", "https://teams.microsoft.com/"))
        .or_else(|| hit(t.starts_with("Messages / X") || t.starts_with("Tin nhắn / X"), "X", "https://x.com/messages"))
}

/// Facebook báo cả lượt thích, bình luận... bằng cùng một cách; những thứ đó không trả lời được.
fn sort(from: From, who: &str) -> From {
    let w = who.to_lowercase();
    let general = from == From::Messenger && ["facebook", "thông báo", "notification"].iter().any(|k| w.contains(k));
    if general { From::Other("Facebook") } else { from }
}

/// Nơi lấy logo của ứng dụng gửi. `exe` là trình duyệt, dùng khi trang không có logo riêng.
fn badge(from: From, app: &str, web: bool, exe: &str) -> String {
    match from {
        From::Zalo => logo::ZALO.into(),
        From::Messenger => logo::MESSENGER.into(),
        From::Other("Facebook") => logo::FACEBOOK.into(),
        From::Other(_) if web => if exe.is_empty() { "shell:AppsFolder\\MSEdge".into() } else { exe.into() },
        From::Other(_) => format!("shell:AppsFolder\\{app}"),
    }
}

/// Khi chỉ biết ai nhắn mà không biết nhắn gì.
const CALLED: &str = "đã nhắn tin cho bạn";
fn sentence(s: &str) -> String { let mut c = s.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) }

/// Người gửi và nội dung.
fn parts(lines: &[String]) -> Option<(String, String)> {
    let who = tidy(lines.first()?);
    let text = lines[1..].iter().map(|l| tidy(l)).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    (!who.is_empty()).then_some((who, text))
}

/// Giờ phút của một mốc thời gian Windows; 0 là bây giờ.
fn clock(t: u64) -> String {
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let ft = if t == 0 { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() } else { FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 } };
        let ok = FileTimeToSystemTime(&ft, &mut utc).and_then(|_| SystemTimeToTzSpecificLocalTime(None, &utc, &mut here));
        if ok.is_err() { return String::new(); }
    }
    format!("{:02}:{:02}", here.wHour, here.wMinute)
}

/// Đọc một thông báo của Windows. Err là mã ứng dụng không phải nơi nhắn tin.
fn open(n: &UserNotification, test: bool) -> std::result::Result<Option<Mail>, String> {
    let app = n.AppInfo().and_then(|a| a.AppUserModelId()).map(|a| a.to_string()).unwrap_or_default();
    // Ứng dụng nhận ra ngay thì khỏi phải mở kho thông báo, trừ khi cần ảnh.
    let deep = n.Id().ok().and_then(origin::of);
    let host = deep.as_ref().and_then(|o| o.site.clone()).or_else(|| origin::host(&app));
    let app = if app.is_empty() { deep.as_ref().map(|o| o.app.clone()).unwrap_or_default() } else { app };
    let acts = deep.as_ref().map(|o| o.acts.clone()).unwrap_or_default();
    // Ứng dụng lạ mà thông báo có ô trả lời thì chắc chắn là tin nhắn.
    let from = source(&app, host.as_deref(), test).or_else(|| {
        if test || acts.reply.is_none() { return None; }
        let name = host.clone().or_else(|| n.AppInfo().and_then(|a| a.DisplayInfo()).and_then(|d| d.DisplayName()).map(|s| s.to_string()).ok())?;
        Some(From::Other(keep(tidy(&name).trim())))
    });
    let Some(from) = from else { return Err(host.map_or(app.clone(), |h| format!("{h} ({app})"))) };
    let way = if test { fake_way(&app, acts) } else { answer::way(deep.as_ref().map_or(&app, |o| &o.app), acts) };
    let all = n.Notification().and_then(|n| n.Visual()).and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?)).and_then(|b| b.GetTextElements());
    let Ok(all) = all else { return Ok(None) };
    let lines: Vec<String> = all.into_iter().filter_map(|t| t.Text().ok()).map(|s| s.to_string()).filter(|s| !s.trim().is_empty()).collect();
    let Some((who, text)) = parts(&lines) else { return Ok(None) };
    let from = sort(from, &who);
    let face = deep.and_then(|o| o.image).filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() < 4 << 20))
        .and_then(|p| media::decode(&std::fs::read(p).ok()?, face::SIDE).ok()).map(|px| Icon { w: face::SIDE, h: face::SIDE, px });
    let at = clock(n.CreationTime().map_or(0, |t| t.UniversalTime as u64));
    let logo = badge(from, &app, host.is_some(), "");
    Ok(Some(Mail { from, logo, app: host.map_or(app, |h| format!("https://{h}/")), who, text, at, face, way, old: Vec::new(), new: 0, via: Via::Toast, age: None }))
}

/// Khi chạy thử thì gọi về kịch bản thử thay cho ứng dụng thật.
fn fake_way(app: &str, acts: answer::Acts) -> Option<Way> {
    let id = std::env::var("DW_ACTIVATOR").ok()?;
    (acts != answer::Acts::default()).then(|| Way { app: app.into(), clsid: windows::core::GUID::from_u128(u128::from_str_radix(&id, 16).unwrap_or(0)), acts })
}

/// Tin mới theo thứ tự cũ tới mới; lần đầu là những thông báo có sẵn từ trước.
struct Batch { first: bool, mail: Vec<Mail> }

/// Tiêu đề của một trang Facebook hoặc Messenger đang có tin chưa đọc: "(2) Messenger", hoặc
/// "An đã nhắn tin cho bạn" khi trang nhấp nháy tiêu đề. Trả về người gửi nếu tiêu đề có ghi.
pub fn calling(title: &str) -> Option<Option<String>> {
    // Trình duyệt thêm tên mình vào cuối.
    let t = title.split(" - ").next().unwrap_or("").trim();
    let count = t.strip_prefix('(').and_then(|r| r.split_once(')')).filter(|(n, _)| !n.is_empty() && n.trim_end_matches('+').chars().all(|c| c.is_ascii_digit()));
    let t = count.map_or(t, |c| c.1.trim());
    let l = t.to_lowercase();
    for k in [" đã nhắn tin cho bạn", " đã gửi tin nhắn cho bạn", " đã gửi cho bạn", " messaged you", " sent you a message", " sent a message"] {
        if let Some(i) = l.find(k).filter(|i| *i > 0 && t.is_char_boundary(*i)) { return Some(Some(tidy(&t[..i]))); }
    }
    // Số trên trang chủ Facebook tính cả các thông báo khác, nên chỉ tin số của trang tin nhắn.
    (count.is_some() && (l.contains("messenger") || l.contains("dw chat thu"))).then_some(None)
}

/// Tiêu đề của trang Facebook hoặc Messenger.
fn ours(title: &str, test: bool) -> bool {
    let l = title.to_lowercase();
    if test { l.contains("dw chat thu") || l.contains("dw facebook") } else { l.contains("messenger") || l.contains("facebook") }
}

/// Các thẻ của một cửa sổ. Trang Facebook ở thẻ khuất chỉ còn cách báo tin bằng tiêu đề, lúc là
/// "Sơn đã nhắn tin cho bạn", lúc là "(1) Facebook".
#[derive(Default)]
struct Tabs { count: usize,
    /// Thẻ của Facebook và lần cuối thấy tiêu đề của nó. Trang khác có tiêu đề giống vậy thì không tính.
    ours: HashMap<usize, Instant>,
    /// Số ghi trên tiêu đề của từng thẻ Facebook.
    counts: HashMap<usize, u32>,
    /// Những người đã báo, theo thẻ.
    told: HashMap<(usize, String), Told> }

#[derive(Clone, Copy)]
struct Told { seen: Instant, next: Instant, times: u32 }

impl Tabs {
    /// Những người vừa nhắn; tên trống là có dấu hiệu của tin mới nhưng chưa biết từ ai. `active` là
    /// thẻ đang hiện trong cửa sổ người dùng đang dùng, `reading` cho biết đó có phải trang tin nhắn.
    fn feed(&mut self, names: &[String], active: Option<usize>, test: bool, now: Instant, reading: &dyn Fn() -> bool) -> Vec<String> {
        if self.count != names.len() { (self.count, self.ours, self.counts) = (names.len(), HashMap::new(), HashMap::new()); }
        names.iter().enumerate().filter_map(|(i, t)| self.see(i, t, active == Some(i), test, now, reading)).collect()
    }

    /// Tiêu đề hiện giờ của một thẻ.
    fn see(&mut self, i: usize, title: &str, active: bool, test: bool, now: Instant, reading: &dyn Fn() -> bool) -> Option<String> {
        self.told.retain(|_, t| now - t.seen < SLOW);
        if let Some(Some(who)) = calling(title) {
            if self.ours.get(&i).is_none_or(|t| now - *t > SLOW) { return None; }
            self.ours.insert(i, now);
            // Đang xem trang chủ hay xem phim trên Facebook thì vẫn chưa thấy tin.
            if active && reading() { return None; }
            let old = self.told.iter().filter(|k| k.0.1 == who).map(|k| *k.1).max_by_key(|t| t.seen);
            let mut t = old.unwrap_or(Told { seen: now, next: now + AGAIN, times: 0 });
            let again = now >= t.next && t.times < AGAIN_TIMES;
            if again { t.times += 1; t.next = now + AGAIN * 2u32.pow(t.times); }
            t.seen = now;
            self.told.retain(|k, _| k.1 != who || k.0 == i || k.0 == ALONE);
            for (_, o) in self.told.iter_mut().filter(|k| k.0.1 == who) { *o = t; }
            self.told.insert((i, who.clone()), t);
            return if old.is_none() { Some(who) } else { again.then(String::new) };
        }
        if ours(title, test) {
            self.ours.insert(i, now);
            let n = title.trim_start().strip_prefix('(').and_then(|r| r.split_once(')')).and_then(|n| n.0.trim_end_matches('+').parse().ok()).unwrap_or(0);
            // Hết số là đã đọc hết; đang mở trang tin nhắn thì cũng coi như đã đọc.
            if n == 0 || active && self.told.keys().any(|k| k.0 == i || k.0 == ALONE) && reading() { self.told.retain(|k, _| k.0 != i && k.0 != ALONE); }
            // Trang đang hiện không nhấp nháy tên ai, chỉ tăng số; số này gồm cả thông báo khác.
            let old = self.counts.insert(i, n);
            if old.is_some_and(|o| n > o) && !(active && reading()) { return Some(String::new()); }
        }
        None
    }
}

/// Cửa sổ thu nhỏ không cho đọc thanh thẻ, chỉ còn tiêu đề của thẻ đang chọn.
const ALONE: usize = usize::MAX;

/// Thanh thẻ của một cửa sổ trình duyệt, và khi nào cần đọc lại.
#[derive(Default)]
struct Strip { bar: Option<windows::Win32::UI::Accessibility::IUIAutomationElement>, tabs: Tabs, due: Option<Instant>, counts: Counts }

/// Số tin chưa đọc của từng trang nhắn tin, theo tiêu đề thẻ.
#[derive(Default)]
struct Counts(HashMap<&'static str, (u32, Instant)>);

impl Counts {
    /// Những trang vừa có thêm tin. Tiêu đề có thể nhấp nháy, nên số giảm phải giữ một lúc mới tính.
    fn feed(&mut self, names: &[String], active: Option<usize>, now: Instant) -> Vec<(&'static str, &'static str, u32)> {
        let mut out = Vec::new();
        for (i, t) in names.iter().enumerate() {
            let Some((name, url, n)) = waiting(t) else { continue };
            let Some(old) = self.0.get_mut(name) else { self.0.insert(name, (n, now)); continue };
            if n > old.0 && active != Some(i) { out.push((name, url, n)); }
            if n >= old.0 || now - old.1 > Duration::from_secs(10) { *old = (n, now); }
        }
        out
    }
}

/// Trang Messenger đang hiện mà không phải cửa sổ người dùng đang gõ: khi đó trang không gửi
/// thông báo nào ra ngoài. Tiêu đề cửa sổ cho biết khi nào cần đọc.
#[derive(Default)]
struct Pages { web: Option<Web>, strips: HashMap<isize, Strip>, seen: HashMap<isize, Page>, exes: HashMap<isize, bool> }
#[derive(Default)]
struct Page { read_at: Option<Instant>,
    /// Số lần đọc hụt liên tiếp: trình duyệt cần một lúc mới cho đọc nội dung trang.
    missed: u32, known: Option<HashSet<(String, String)>>, name: Option<String> }

impl Pages {
    /// Tin đọc được từ trang, và tên những người chỉ biết qua tiêu đề.
    fn poll(&mut self, test: bool) -> (Vec<Mail>, Vec<Mail>) {
        let (mut out, mut names) = (Vec::new(), Vec::new());
        let bare = |who: String| Mail { via: Via::Title, ..told_by_page(who, String::new(), None) };
        let front = unsafe { GetForegroundWindow() };
        let mut alive = HashSet::new();
        for (h, title, small) in apps::titled(&mut self.exes, |exe| BROWSERS.iter().any(|b| exe.rsplit('\\').next() == Some(b))) {
            let id = h.0 as isize;
            alive.insert(id);
            if borrowed(h) { continue; }
            if self.web.is_none() { self.web = Web::new(test.then(|| std::env::var("DW_CHAT_HOST").unwrap_or_default())).ok(); }
            let Some(web) = &self.web else { return (out, names) };
            let s = self.strips.entry(id).or_default();
            if small {
                names.extend(s.tabs.see(ALONE, &title, false, test, Instant::now(), &|| false).map(bare));
                s.due = None;
                continue;
            }
            if s.due.is_none_or(|t| Instant::now() >= t) {
                let all = web.names(h, &mut s.bar);
                // Tiêu đề cửa sổ là tên của thẻ đang hiện.
                let shown = |t: &String| !t.is_empty() && title.starts_with(t.split(" - ").next().unwrap_or(t));
                if let Some(all) = &all {
                    let looking = all.iter().position(shown).filter(|_| h == front);
                    names.extend(s.tabs.feed(all, looking, test, Instant::now(), &|| web.inbox(h)).into_iter().map(bare));
                    let exe = self.exes.get(&id).map(|_| apps::exe(h)).unwrap_or_default();
                    names.extend(s.counts.feed(all, looking, Instant::now()).into_iter().map(|(name, url, n)| Mail { from: From::Other(name), app: url.into(), logo: exe.clone(),
                        who: name.into(), text: if n == 1 { tr!("Có 1 tin chưa đọc", "1 unread message").into() } else { trf!("Có {n} tin chưa đọc", "{n} unread messages") }, at: clock(0), face: None, way: None, old: Vec::new(), new: 0, via: Via::Title, age: None }));
                }
                s.due = Some(Instant::now() + Duration::from_millis(match all { None => 10_000, Some(_) if s.tabs.ours.is_empty() => 3000, _ => 900 }));
            }
            let Some(name) = calling(&title) else {
                // Trang đang yên: mọi dòng chưa đọc từ giờ trở đi đều là tin mới.
                if test && !title.contains("DW Chat Thu") || !test && !["messenger", "facebook"].iter().any(|k| title.to_lowercase().contains(k)) { continue; }
                let p = self.seen.entry(id).or_default();
                p.known.get_or_insert_default().clear();
                p.name = None;
                continue;
            };
            if test && !title.contains("DW Chat Thu") || h == front { continue; }
            let p = self.seen.entry(id).or_default();
            let new_name = name.is_some() && p.name != name;
            if !new_name && p.read_at.is_some_and(|t| t.elapsed() < if p.missed < 6 { REREAD } else { REREAD * 4 }) { continue; }
            p.read_at = Some(Instant::now());
            match web.unread(h) {
                Some(rows) => {
                    p.missed = 0;
                    let first = p.known.is_none();
                    let known = p.known.get_or_insert_default();
                    let now: HashSet<_> = rows.iter().map(|r| (r.0.id.clone(), r.1.clone())).collect();
                    // Danh sách để tin mới nhất ở trên cùng.
                    for (who, text, face, age) in rows.into_iter().rev() {
                        let called = name.as_ref().is_some_and(|n| goes_by(&who.name, n));
                        // Tiêu đề báo cho một người, còn trong danh sách có thể có những dòng để đó từ lâu.
                        let due = called || !first && age.is_none_or(|a| a <= JUST_NOW);
                        if due && !known.contains(&(who.id, text.clone())) { out.push(Mail { age, ..told_by_page(who.name, text, face) }); }
                    }
                    *known = now;
                }
                None => { p.missed += 1; if p.missed < 6 { p.read_at = None; continue; } }
            }
            if name.is_some() { p.name = name; }
        }
        self.seen.retain(|h, _| alive.contains(h));
        self.strips.retain(|h, _| alive.contains(h));
        (out, names)
    }
}

fn told_by_page(who: String, text: String, face: Option<Icon>) -> Mail {
    Mail { from: From::Messenger, app: "https://www.facebook.com/messages/".into(), logo: logo::MESSENGER.into(), who, text, at: clock(0), face, way: None, old: Vec::new(), new: 0, via: Via::Page, age: None }
}

/// Bao lâu rồi người dùng không gõ phím hay động chuột.
fn idle_for() -> Duration {
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let ok = unsafe { GetLastInputInfo(&mut i).as_bool() };
    if !ok { return Duration::MAX; }
    Duration::from_millis(unsafe { windows::Win32::System::SystemInformation::GetTickCount() }.wrapping_sub(i.dwTime) as u64)
}

/// Chờ tới hạn hoặc tới khi Windows báo có cửa sổ vừa hiện, và chuyển các báo hiệu đó đi.
fn doze(ms: Duration) {
    unsafe {
        MsgWaitForMultipleObjectsEx(None, ms.as_millis() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
    }
}

/// Theo dõi trong một luồng riêng. Huỷ đầu nhận `quit` là luồng dừng.
fn watch(hwnd: isize, test: bool, tell: Sender<Option<Batch>>, quit: Receiver<()>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let wake = || unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), WM_CHAT, WPARAM(0), LPARAM(0)); };
    let access = UserNotificationListener::Current().and_then(|l| Ok((l.RequestAccessAsync()?.join()?, l)));
    let toasts = match access { Ok((UserNotificationListenerAccessStatus::Allowed, l)) => Some(l), _ => { let _ = tell.send(None); wake(); None } };
    let (mut popups, mut pages) = (Popups::new(test), Pages::default());
    let mut seen: Option<HashSet<u32>> = None;
    // Các tin vừa báo, và những nơi gửi đã ghi vào nhật ký.
    let mut told: Vec<(Instant, u8, String, String, From)> = Vec::new();
    let mut held: Vec<(Instant, Mail)> = Vec::new();
    // Trình duyệt có gửi được thông báo đầy đủ của Messenger không.
    let mut full = false;
    let mut logged = HashSet::new();
    let mut note = |s: String| if logged.len() < 40 && logged.insert(s.clone()) { log::line(&s); };
    let mut due = Instant::now();
    while quit.try_recv() == Err(TryRecvError::Empty) {
        let mut fresh = Vec::new();
        for n in popups.poll() {
            let from = match &n.site { None => Some(From::Zalo), Some(s) => site(s, test) };
            let Some(from) = from else { continue };
            let from = sort(from, &n.words.who);
            note(format!("Nhận tin từ {} qua cửa sổ thông báo riêng", from.name()));
            let app = n.site.map_or("com.vng.zalo".to_string(), |s| format!("https://{s}/"));
            fresh.push((0, Mail { from, logo: badge(from, &app, true, &n.exe), app, who: n.words.who, text: n.words.text, at: clock(0), face: n.face, way: None, old: Vec::new(), new: 0, via: Via::Popup, age: None }));
        }
        let mut first = false;
        if Instant::now() >= due {
            due = Instant::now() + EVERY;
            if let Some(all) = toasts.as_ref().and_then(|l| l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.join()).ok()) {
                let mut now = HashSet::new();
                let mut new = Vec::new();
                for n in &all {
                    let Ok(id) = n.Id() else { continue };
                    now.insert(id);
                    let at = n.CreationTime().map_or(0, |t| t.UniversalTime);
                    if notes::NEWEST.fetch_max(at, std::sync::atomic::Ordering::Relaxed) < at { wake(); }
                    if seen.as_ref().is_some_and(|s| s.contains(&id)) { continue; }
                    match open(&n, test) {
                        Ok(Some(m)) => { note(format!("Nhận tin từ {} qua thông báo của Windows", m.from.name())); new.push((n.CreationTime().map_or(0, |t| t.UniversalTime), m)); }
                        Ok(None) => note("Có thông báo nhắn tin nhưng không đọc được chữ".into()),
                        Err(app) => if !test { note(format!("Bỏ qua thông báo từ {app}")); }
                    }
                }
                new.sort_by_key(|f| f.0);
                first = seen.replace(now).is_none();
                fresh.extend(new.into_iter().map(|f| (1, f.1)));
            }
            let (read, names) = pages.poll(test);
            for m in read { note("Nhận tin từ trang Messenger đang mở".into()); fresh.push((2, m)); }
            for m in names {
                // Nhiều dấu hiệu cùng lúc thì chỉ xem lại một lần.
                if m.who.is_empty() && held.iter().any(|h| h.1.from == m.from) { continue; }
                held.push((Instant::now(), m));
            }
        }
        full |= fresh.iter().any(|(way, m)| *way != 2 && m.from == From::Messenger);
        told.retain(|t| t.0.elapsed() < SLOW);
        // Chỉ bỏ khi tới từ nơi khác: cùng một nơi báo hai lần là hai tin thật.
        fresh.retain(|(way, m)| {
            let again = told.iter().any(|t| t.0.elapsed() < TWICE && t.1 != *way && t.4 == m.from && t.2 == m.who && (t.3.contains(&m.text) || (!t.3.is_empty() && m.text.contains(&t.3))));
            if !again { told.push((Instant::now(), *way, m.who.clone(), m.text.clone(), m.from)); }
            !again
        });
        let named = held.iter().any(|h| h.1.from == From::Messenger && !h.1.who.is_empty());
        held.retain(|(t, m)| {
            let count = m.who == m.from.name();
            // Đã có nơi khác báo tin này rồi.
            let probe = m.who.is_empty();
            if probe && (named || told.iter().any(|o| o.4 == m.from && o.0 >= *t)) { return false; }
            if told.iter().any(|t| t.1 != 3 && t.4 == m.from && if count { t.0.elapsed() < TWICE } else { goes_by(&t.2, &m.who) }) { return false; }
            let mut wait = t.elapsed() < if full || probe { HOLD } else { HOLD_SHORT };
            // Cửa sổ riêng giữ bàn phím trong chốc lát lúc mở, nên chờ người dùng ngơi tay đã.
            wait |= !count && t.elapsed() < HANDS_BUSY && idle_for() < HANDS_OFF;
            if !wait && probe { note("Xem lại Messenger vì trang Facebook báo có thêm".into()); fresh.push((3, m.clone())); return false; }
            if !wait { note(format!("Nhận tin từ tiêu đề thẻ {}", m.from.name())); told.push((Instant::now(), 3, m.who.clone(), String::new(), m.from)); fresh.push((3, m.clone())); }
            wait
        });
        if !fresh.is_empty() {
            if tell.send(Some(Batch { first, mail: fresh.into_iter().map(|f| f.1).collect() })).is_err() { return; }
            wake();
        }
        let rest = due.saturating_duration_since(Instant::now());
        doze(popups.next().map_or(rest, |n| n.min(rest)).max(Duration::from_millis(10)));
    }
}

enum Act { Replied(String, Option<String>), Opened(Option<String>) }

pub struct Inbox {
    got: Receiver<Option<Batch>>,
    _quit: Sender<()>,
    list: Vec<Mail>,
    past: Past,
    /// Tin chỉ biết tên của người đã báo, đợi rảnh tay để xem có đúng là tin mới không: từ lúc nào, và lúc
    /// thử lại.
    later: Option<(Instant, Instant, Vec<Mail>)>,
    /// Có tin chưa được hiện ra, và còn đáng hiện tới lúc nào.
    until: Option<Instant>,
    /// Lần đọc tin gần nhất trong cửa sổ riêng, và số lần hỏng liên tiếp.
    peeked: Option<Instant>,
    failed: u32,
    /// Kết quả trả lời qua thông báo: người nhận, và lỗi nếu có.
    acted: (Sender<Act>, Receiver<Act>),
    reply: Option<(Reply, Mail)>,
    /// Chữ đang gõ dở hoặc chưa gửi được, theo người nhận.
    drafts: HashMap<String, String>,
    /// Ảnh đại diện đã đưa lên GPU, theo người gửi.
    faces: HashMap<String, Bitmap>,
}

impl Inbox {
    pub fn start(hwnd: HWND, debug: bool) -> Self {
        let ((tell, got), (stop, quit)) = (channel(), channel());
        let h = hwnd.0 as isize;
        std::thread::spawn(move || watch(h, debug, tell, quit));
        Self { got, _quit: stop, list: Vec::new(), past: Past::new(Instant::now()), later: None, until: None, peeked: None, failed: 0, acted: channel(), reply: None, drafts: HashMap::new(), faces: HashMap::new() }
    }
}

impl App {
    /// Đang gõ trả lời: giữ bảng mở.
    pub fn replying(&self) -> bool { self.inbox.as_ref().is_some_and(|i| i.reply.is_some()) }

    pub fn load_mail(&mut self) {
        if self.cfg.mail == self.inbox.is_some() { return; }
        self.inbox = self.cfg.mail.then(|| Inbox::start(self.touch, self.debug.is_some()));
        (self.ui.mail, self.ui.unread, self.ui.mail_open) = (Vec::new(), 0, false);
    }

    pub fn mail_poll(&mut self) {
        while let Some(e) = reply::next_event() { self.reply_event(e); }
        while let Some(a) = self.inbox.as_ref().and_then(|i| i.acted.1.try_recv().ok()) {
            match a {
                Act::Replied(who, failed) => self.replied(&who, failed),
                // Ứng dụng không nhận thì mở nó theo cách thường.
                Act::Opened(app) => if let Some(app) = app { self.open_app(&app); },
            }
        }
        let mut late = None;
        if let Some(l) = self.inbox.as_mut().and_then(|i| i.later.as_mut()).filter(|l| Instant::now() >= l.1) { l.1 = Instant::now() + RETRY; late = Some(()); }
        // Đang gõ hoặc sắp bấm thì để yên, để không trả lời nhầm tin của người khác.
        if self.replying() || (self.opened && self.ui.banner && self.inside) { return; }
        if let Some((since, _, mail)) = late.and_then(|_| self.inbox.as_mut()?.later.take()) {
            let mail = if since.elapsed() < UNSURE { self.peek(mail) } else { mail };
            if let Some(l) = self.inbox.as_mut().and_then(|i| i.later.as_mut()) { l.0 = since; }
            self.receive(mail, true);
        }
        while let Some(b) = self.inbox.as_ref().and_then(|i| i.got.try_recv().ok()) {
            let Some(b) = b else { log::line("Windows không cho đọc thông báo nên không hiện được tin nhắn đến"); continue };
            let mail = if b.first { b.mail } else { self.peek(b.mail) };
            self.receive(mail, !b.first);
        }
    }

    /// Lúc cần thử xem lại những tin còn đợi.
    pub fn mail_due(&self) -> Option<Instant> { self.inbox.as_ref().and_then(|i| i.later.as_ref()).map(|l| l.1) }

    /// Tin chỉ biết tên người gửi thì đi đọc nội dung trước. Trả về những tin hiện được ngay.
    fn peek(&mut self, mail: Vec<Mail>) -> Vec<Mail> {
        let Some(i) = &mut self.inbox else { return mail };
        let may = self.cfg.peek && !self.hidden && idle_for() >= HANDS_OFF / 2 && self.share.free() && i.peeked.is_none_or(|t| t.elapsed() >= if i.failed < PEEK_TRIES { PEEK_EVERY } else { PEEK_REST });
        let (bare, mut rest): (Vec<Mail>, Vec<Mail>) = mail.into_iter().partition(|m| may && m.from == From::Messenger && m.text.is_empty());
        if !bare.is_empty() {
            i.peeked = Some(Instant::now());
        }
        rest.retain(|m| !m.who.is_empty());
        // Người này đã báo rồi mà lúc này chưa xem lại được: đợi, thay vì báo bừa lần nữa.
        if self.cfg.peek && i.failed < PEEK_TRIES {
            let (wait, now): (Vec<Mail>, Vec<Mail>) = rest.into_iter().partition(|m| m.from == From::Messenger && m.text.is_empty() && i.past.last(&m.who).is_some());
            rest = now;
            for m in wait {
                let l = i.later.get_or_insert_with(|| (Instant::now(), Instant::now() + RETRY, Vec::new()));
                if !l.2.iter().any(|o| o.who == m.who) { l.2.push(m); }
            }
        }
        if !bare.is_empty() { self.ask_chat(Asked::Peek(bare), |c| c.peek()); }
        rest
    }

    pub fn peeked(&mut self, mail: Vec<Mail>, got: std::result::Result<Vec<Line>, String>) {
        let Some(i) = &mut self.inbox else { return };
        let mail = match got {
            Ok(rows) => { i.failed = 0; reveal(mail, rows, &i.past, Instant::now()) }
            Err(why) => {
                i.failed += 1;
                log::line(&format!("Chưa đọc được nội dung tin Messenger: {why}"));
                mail.into_iter().filter(|m| !m.who.is_empty()).collect()
            }
        };
        self.receive(mail, true);
    }

    fn receive(&mut self, mail: Vec<Mail>, new: bool) {
        let Some(i) = &mut self.inbox else { return };
        let now = Instant::now();
        let mail: Vec<(Mail, bool)> = mail.into_iter().filter_map(|m| match i.past.take(&m, now) { Verdict::Twice if new => None, v => Some((m, v == Verdict::New)) }).collect();
        if mail.is_empty() { return; }
        let seen = !new || (self.opened && self.ui.mail_open);
        let loud = !seen && mail.iter().any(|m| m.1);
        // Danh sách đổi thứ tự thì người đang xổ ra vẫn phải là người đó.
        let spread = self.ui.spread.filter(|_| !self.ui.banner).and_then(|n| i.list.get(n)).map(|m| (m.from, m.who.clone()));
        for (mut m, fresh) in mail {
            if let Some(f) = m.face.as_ref().and_then(|f| self.gpu.bitmap(f.w, f.h, &f.px)) { i.faces.insert(m.who.clone(), f); }
            m.new = (!seen && fresh) as usize;
            join(&mut i.list, m);
        }
        i.faces.retain(|k, _| i.list.iter().any(|m| m.who == *k));
        self.ui.spread = spread.and_then(|s| i.list.iter().position(|m| m.from == s.0 && m.who == s.1));
        self.mail_changed();
        if !loud { return; }
        self.fresh_mail();
        self.banner();
    }

    pub fn mail_changed(&mut self) {
        let list = self.inbox.as_ref().map_or(Vec::new(), |i| i.list.clone());
        self.ui.unread = list.iter().map(|m| m.new).sum();
        self.ui.mail = list.into_iter().map(|m| Letter {
            photo: self.mail_face(&m), badge: self.logo(&m.logo, logo::SMALL), face: initials(&m.who), tint: tint(&m.who),
            answer: m.can_answer(), count: m.old.len() + 1,
            // Có nút xổ ra thì nhường chỗ cho nó: logo đã cho biết là ứng dụng nào.
            at: m.at.clone(), app: m.from.name(),
            text: if m.text.is_empty() { sentence(CALLED) } else { m.text.clone() },
            lines: ui::lay(m.old.iter().map(|s| s.as_str()).chain([if m.text.is_empty() { CALLED } else { m.text.as_str() }]), |s| self.gpu.measure(s, crate::gpu::Font::Body)),
            who: m.who,
        }).collect();
        self.sync();
        self.dirty = true;
    }

    /// Ảnh kèm tin; không có thì dùng ảnh của người cùng tên đã thấy trong danh sách gửi.
    fn mail_face(&self, m: &Mail) -> Option<Bitmap> {
        self.inbox.as_ref().and_then(|i| i.faces.get(&m.who).cloned()).or_else(|| self.share.photo(m.from.site()?, &m.who))
    }

    /// Thiết bị đồ hoạ vừa được tạo lại: đưa ảnh lên lần nữa.
    pub fn redo_faces(&mut self) {
        let Some(i) = &mut self.inbox else { return };
        i.faces = i.list.iter().rev().filter_map(|m| { let f = m.face.as_ref()?; Some((m.who.clone(), self.gpu.bitmap(f.w, f.h, &f.px)?)) }).collect();
        self.mail_changed();
    }

    fn fresh_mail(&mut self) { if let Some(i) = &mut self.inbox { i.until = Some(Instant::now() + FRESH_FOR); } }
    /// Tin tới trong lúc đảo ẩn thì giờ mới được thấy, nên tính lại thời gian từ đầu.
    pub fn keep_mail(&mut self) { if self.inbox.as_ref().is_some_and(|i| i.until.is_some()) { self.fresh_mail(); } }

    /// Bung thẻ báo tin mới nhất rồi tự thu lại. Đảo đang bận hoặc đang ẩn thì thôi; khi rảnh, hàm này
    /// được gọi lại.
    pub fn banner(&mut self) {
        let open = self.opened && self.ui.banner;
        let busy = (self.opened && !open) || self.hidden || self.pull.is_some() || self.time_up.is_some() || matches!(self.hud, Some((Compact::Note, _)));
        if busy || self.ui.unread == 0 { return; }
        let Some(i) = &mut self.inbox else { return };
        if i.list.is_empty() || i.until.is_none_or(|t| Instant::now() >= t) { return; }
        i.until = None;
        if open { self.ui.wide = false; } else { self.set_panel(true, true); }
        // Con trỏ nằm sẵn ở đó không có nghĩa là người dùng muốn giữ thẻ lại.
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        self.still = Some((p.x, p.y));
        self.close_at = Some(Instant::now() + BANNER_FOR);
        self.sync();
        self.retarget();
    }

    /// Đã xem hoặc trả lời người này (None là mọi người): bớt khỏi số tin chưa xem.
    fn read_from(&mut self, who: Option<&str>) {
        let Some(i) = &mut self.inbox else { return };
        for m in i.list.iter_mut().filter(|m| who.is_none_or(|w| m.who == w)) { m.new = 0; }
        self.ui.unread = i.list.iter().map(|m| m.new).sum();
    }

    pub fn open_mail(&mut self) {
        self.set_open(true);
        self.ui.mail_open = true;
        self.read_from(None);
        self.sync();
        self.retarget();
    }

    pub fn clear_mail(&mut self) {
        if let Some(i) = &mut self.inbox { i.list.clear(); }
        (self.ui.unread, self.ui.mail_open) = (0, false);
        self.mail_changed();
    }

    /// Bấm vào một tin: mở đúng cuộc trò chuyện trong ứng dụng đang chạy.
    pub fn show_mail(&mut self, n: usize) {
        let Some(m) = self.inbox.as_ref().and_then(|i| i.list.get(n).cloned()) else { return };
        let to = Person::named(&m.who);
        self.read_from(Some(&m.who));
        match m.from {
            // Ứng dụng tự mở đúng cuộc trò chuyện, như khi bấm vào thông báo của Windows.
            From::Other(_) if m.way.as_ref().is_some_and(|w| !w.acts.open.is_empty()) => self.call_app(&m, None),
            From::Zalo => match zalo_window(self.share.fake) {
                Some(h) => { dock::focus(h); self.ask_chat(Asked::Show(None), |c| c.open(Site::Zalo, &to)); }
                None => self.launch(&m.app),
            },
            From::Messenger => self.ask_chat(Asked::Show(Some("https://www.facebook.com/messages/".into())), |c| c.open(Site::Messenger, &to)),
            From::Other(_) => self.open_app(&m.app),
        }
        self.set_open(false);
    }

    /// `app` là địa chỉ trang hoặc mã ứng dụng.
    fn open_app(&mut self, app: &str) {
        if app.starts_with("https://") { return self.open_path(app.into()); }
        let mine = |id: &apps::Id| id.aumid.as_deref() == Some(app);
        match apps::windows(&mut HashMap::new()).into_iter().find(|(_, id)| mine(id)) {
            Some((h, _)) => dock::focus(h),
            None => self.launch(app),
        }
    }

    /// Trả lời hoặc mở qua chính thông báo. Ứng dụng có thể phải khởi động nên làm ở luồng riêng.
    fn call_app(&mut self, m: &Mail, text: Option<String>) {
        let (Some(i), Some(way)) = (&self.inbox, m.way.clone()) else { return };
        let (tell, to, who, app) = (i.acted.0.clone(), self.touch.0 as isize, m.who.clone(), m.app.clone());
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let r = way.go(text.as_deref()).map_err(|e| { log::line(&format!("Ứng dụng không nhận qua thông báo: {e}")); tr!("Ứng dụng không nhận tin trả lời", "The app didn't accept the reply").to_string() });
            let _ = tell.send(if text.is_some() { Act::Replied(who, r.err()) } else { Act::Opened(r.err().map(|_| app)) });
            let _ = PostMessageW(Some(HWND(to as _)), WM_CHAT, WPARAM(0), LPARAM(0));
        });
    }

    fn launch(&mut self, aumid: &str) { self.open_path(format!("shell:AppsFolder\\{aumid}")); }
    pub fn open_path(&mut self, p: String) { self.share.shell.ask(Ask::Open(p)); }

    pub fn start_reply(&mut self, n: usize) {
        self.ui.answering = Some(n);
        if self.ui.banner { self.ui.wide = true; }
        let Some(r) = self.ui.mail_field(n) else { self.ui.answering = None; return };
        let s = self.screen.scale;
        let left = self.screen.origin.0 as f32 + self.screen.left(OPEN_W * s);
        let top = self.screen.origin.1 as f32 + self.cfg.gap as f32 * s;
        let at = RECT { left: (left + r.x * s) as i32, top: (top + r.y * s) as i32, right: (left + (r.x + r.w) * s) as i32, bottom: (top + (r.y + r.h) * s) as i32 };
        self.retarget();
        let Some(i) = &mut self.inbox else { return };
        let Some(m) = i.list.get(n).cloned() else { return };
        i.reply = None;
        let draft = i.drafts.get(&m.who).cloned().unwrap_or_default();
        match Reply::open(at, s, &trf!("Trả lời {}", "Reply to {}", m.who), &draft, self.cap.is_some()) {
            Ok(b) => i.reply = Some((b, m)),
            Err(e) => { self.ui.answering = None; log::line(&format!("Không mở được ô trả lời: {e}")); }
        }
        self.sync();
        self.close_at = None;
    }

    fn reply_event(&mut self, e: reply::Ev) {
        let Some((b, m)) = self.inbox.as_mut().and_then(|i| i.reply.take()) else { return };
        let text = b.text();
        drop(b);
        self.ui.answering = None;
        self.sync();
        if !self.inside { self.close_at = Some(Instant::now() + CLOSE_AFTER); }
        let Some(i) = &mut self.inbox else { return };
        i.drafts.remove(&m.who);
        if text.trim().is_empty() { return; }
        // Giữ lại chữ cho tới khi biết chắc đã gửi xong.
        i.drafts.insert(m.who.clone(), text.clone());
        if e != reply::Ev::Send { return; }
        self.read_from(Some(&m.who));
        if let Some(on) = m.from.site() {
            let to = Person::named(&m.who);
            let items = [Item { path: PathBuf::new(), text: Some(text.trim().into()) }];
            self.ask_chat(Asked::Reply(m.who.clone()), |c| c.send(on, &to, &items));
        } else { self.call_app(&m, Some(text.trim().into())); }
        self.say(SEND, &trf!("Đang gửi tới {}…", "Sending to {}…", m.who), false, 70.0);
    }

    pub fn replied(&mut self, who: &str, failed: Option<String>) {
        match failed {
            None => {
                if let Some(i) = &mut self.inbox { i.drafts.remove(who); }
                self.say(ui::DONE, &trf!("Đã gửi tới {who}", "Sent to {who}"), false, 2.6);
            }
            Some(why) => { log::line(&format!("Chưa trả lời được: {why}")); self.say(WARN, &why, true, 7.0); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_messages_are_taken() {
        let go = |id: &str, h: Option<&str>| source(id, h, false);
        let edge = "Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!CgdEZWZhdWx0EAAY37aw3_j_____AQ https://www.facebook.com/";
        assert_eq!(go(edge, origin::host(edge).as_deref()), Some(From::Messenger));
        assert_eq!(go("com.vng.zalo", None), Some(From::Zalo));
        assert_eq!(go("MSEdge", Some("www.facebook.com")), Some(From::Messenger));
        assert_eq!(go("www.messenger.com-5C0A_abc!App", None), Some(From::Messenger));
        assert_eq!(go("org.telegram.desktop", None), Some(From::Other("Telegram")));
        assert_eq!((go("MSEdge", Some("x.com")), go("Chrome", Some("netflix.com"))), (Some(From::Other("X")), None));
        for (id, h) in [("Microsoft.WindowsStore_8wekyb3d8bbwe!App", None), ("MSEdge", None), ("MSEdge", Some("evil.com")),
            ("Chrome", Some("facebook.com.evil.com")), ("Chrome", Some("notfacebook.com")), (edge, Some("evil.com")), ("MSEdge", Some("zalo.test"))] { assert_eq!(go(id, h), None, "{id} {h:?}"); }
        assert_eq!(parts(&["Mẹ ".into(), "Về\năn cơm".into()]), Some(("Mẹ".into(), "Về ăn cơm".into())));
        assert_eq!(parts(&[]), None);
        assert_eq!((sort(From::Messenger, "Thông báo mới"), sort(From::Messenger, "Mẹ")), (From::Other("Facebook"), From::Messenger));
    }

    #[test]
    fn one_person_is_one_entry() {
        let m = |who: &str, text: &str| Mail { new: 1, ..told_by_page(who.into(), text.into(), None) };
        let mut l = Vec::new();
        for i in 1..=7 { join(&mut l, m("Nguyễn Sơn", &i.to_string())); }
        assert_eq!((l.len(), l[0].old.join(" ").as_str(), l[0].text.as_str(), l[0].new), (1, "3 4 5 6", "7", 7));
        join(&mut l, m("Mẹ", "Ăn cơm"));
        join(&mut l, m("Sơn", ""));
        assert_eq!((l.len(), l[0].who.as_str(), l[0].old.len()), (2, "Nguyễn Sơn", 5 - 1));
        // Hai người cùng tên gọi, và cùng tên nhưng ở ứng dụng khác: để riêng.
        join(&mut l, m("Trần Sơn", "Chào"));
        join(&mut l, m("Sơn", ""));
        join(&mut l, Mail { from: From::Zalo, ..m("Mẹ", "Alo") });
        assert_eq!(l.iter().map(|m| m.who.as_str()).collect::<Vec<_>>(), ["Mẹ", "Sơn", "Trần Sơn", "Nguyễn Sơn", "Mẹ"]);
        let n = |t: &str| Mail { from: From::Other("WhatsApp"), ..m("WhatsApp", t) };
        let mut l = vec![n("Có 1 tin chưa đọc")];
        join(&mut l, n("Có 2 tin chưa đọc"));
        assert_eq!((l.len(), l[0].old.len(), l[0].text.as_str()), (1, 0, "Có 2 tin chưa đọc"));
    }

    #[test]
    fn hidden_tabs_tell_who_wrote() {
        let (mut t, start) = (Tabs::default(), Instant::now());
        let mut go = |s: u64, a: &str, active| t.feed(&["Phim hay - YouTube".into(), a.into()], active, false, start + Duration::from_secs(s), &|| true);
        let (sơn, số) = ("Sơn messaged you - Memory usage - 212 MB", "(1) Facebook - Memory usage - 212 MB");
        assert!(go(0, sơn, Some(0)).is_empty(), "chưa biết là trang nào");
        assert!(go(2, số, Some(0)).is_empty());
        assert_eq!(go(4, sơn, Some(0)), ["Sơn"]);
        let again: Vec<String> = (3..60).flat_map(|s| go(s * 2, if s % 2 == 0 { số } else { sơn }, Some(0))).collect();
        assert_eq!(again, ["", ""], "không báo lại, chỉ xem lại thưa dần");
        assert_eq!(go(121, "Mai messaged you", None), ["Mai"]);
        assert!(go(130, "Facebook", None).is_empty());
        assert_eq!(go(140, sơn, None), ["Sơn"], "đã đọc rồi nhắn tiếp");
        go(150, số, Some(1));
        assert!(go(152, sơn, Some(1)).is_empty(), "đang nhìn trang đó");
        assert_eq!(go(154, sơn, Some(0)), ["Sơn"]);
        // Thu nhỏ rồi mở lại: cùng một tin thì không báo hai lần.
        let mut t = Tabs::default();
        let mut one = |s: u64, a: &str| t.see(ALONE, a, false, false, start + Duration::from_secs(s), &|| true);
        assert_eq!((one(0, "Facebook - Microsoft Edge"), one(1, "Sơn messaged you - Microsoft Edge")), (None, Some("Sơn".into())));
        assert!(t.feed(&[số.into()], None, false, start + Duration::from_secs(3), &|| true).is_empty());
        assert!(t.feed(&[sơn.into()], None, false, start + Duration::from_secs(5), &|| true).is_empty());
        // Đang xem trang chủ Facebook: có tin thì vẫn phải báo, kể cả khi tiêu đề chỉ tăng số.
        let mut t = Tabs::default();
        let mut home = |s: u64, a: &str, reading: bool| t.feed(&[a.into()], Some(0), false, start + Duration::from_secs(s), &move || reading);
        assert!(home(0, "(2) Facebook", false).is_empty(), "có sẵn từ trước");
        assert_eq!(home(1, sơn, false), ["Sơn"]);
        assert_eq!((home(3, "(3) Facebook", false), home(5, "(3) Facebook", false)), (vec![String::new()], vec![]));
        assert!(home(7, "(4) Messenger | Facebook", true).is_empty());
    }

    #[test]
    fn unread_lines_fill_in_what_titles_leave_out() {
        let (m, r) = (|w: &str, t: &str| told_by_page(w.into(), t.into(), None), |w: &str, t: &str, age| (w.to_string(), t.to_string(), None, Some(age)));
        let t0 = Instant::now();
        let go = |mail: Vec<Mail>, rows, had: &[Mail]| {
            let mut p = Past::new(t0);
            for m in had { p.take(m, t0); }
            reveal(mail, rows, &p, t0 + Duration::from_secs(400)).into_iter().map(|m| format!("{}:{}", m.who, m.text)).collect::<Vec<_>>()
        };
        assert_eq!(go(vec![m("Sơn", "")], vec![r("Nguyễn Sơn", "Alo", 5)], &[]), ["Nguyễn Sơn:Alo"]);
        // Chưa biết của ai: chỉ lấy tin vừa tới và chưa có trên đảo.
        let rows = vec![r("Mẹ", "Về chưa", 0), r("Nguyễn Sơn", "Alo", 1), r("Lớp", "Tin cũ", 120)];
        assert_eq!(go(vec![m("", "")], rows.clone(), &[m("Nguyễn Sơn", "Alo")]), ["Mẹ:Về chưa"]);
        assert_eq!(go(vec![m("", ""), m("", "")], rows, &[]), ["Nguyễn Sơn:Alo", "Mẹ:Về chưa"]);
        assert!(go(vec![m("", "")], vec![], &[]).is_empty());
        // Tiêu đề nhắc lại tin đã hiện, hoặc tin đã đọc ở nơi khác.
        assert!(go(vec![m("Sơn", "")], vec![r("Nguyễn Sơn", "Alo", 6)], &[m("Nguyễn Sơn", "Alo")]).is_empty());
        assert!(go(vec![m("Sơn", "")], vec![r("Mẹ", "Về chưa", 0)], &[m("Nguyễn Sơn", "Alo")]).is_empty());
        assert_eq!(go(vec![m("Sơn", "")], vec![], &[]), ["Sơn:"]);
        // Hai người cùng tên gọi: chỉ một người có tin chưa hiện thì biết là ai.
        let two = vec![r("Trần Sơn", "Mai nhé", 0), r("Nguyễn Sơn", "Alo", 6)];
        assert_eq!(go(vec![m("Sơn", "")], two.clone(), &[m("Nguyễn Sơn", "Alo")]), ["Trần Sơn:Mai nhé"]);
        assert_eq!(go(vec![m("Sơn", "")], two, &[]), ["Sơn:"]);
    }

    #[test]
    fn a_message_is_told_once() {
        use Verdict::*;
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let m = |via, who: &str, text: &str, age| Mail { via, age, ..told_by_page(who.into(), text.into(), None) };
        let mut p = Past::new(t0);
        assert_eq!(p.take(&m(Via::Title, "Nguyễn Sơn", "Tối nay đi ăn không", Some(0)), at(600)), New);
        // Trang nhắc lại, dù bao lâu sau; thông báo của Windows tới trễ; chỉ còn tên.
        for (s, age) in [(640, 0), (800, 3), (1500, 15), (9000, 120)] { assert_eq!(p.take(&m(Via::Title, "Nguyễn Sơn", "Tối nay đi ăn không", Some(age)), at(s)), Twice, "{s}"); }
        assert_eq!(p.take(&m(Via::Page, "Nguyễn Sơn", "Tối nay đi ăn không", None), at(9100)), Twice);
        assert_eq!(p.take(&m(Via::Toast, "Nguyễn Sơn", "Tối nay đi ăn không", None), at(9200)), Twice);
        assert_eq!((p.take(&m(Via::Title, "Sơn", "", None), at(9300)), p.take(&m(Via::Title, "Mẹ", "", None), at(9300))), (Twice, New));
        // Tin khác, người khác.
        assert_eq!(p.take(&m(Via::Title, "Nguyễn Sơn", "Ok", Some(0)), at(9400)), New);
        assert_eq!(p.take(&m(Via::Title, "Trần Sơn", "Ok", Some(0)), at(9400)), New);
        // Nhắn lại đúng chữ đó, lâu sau.
        assert_eq!(p.take(&m(Via::Title, "Nguyễn Sơn", "Ok", Some(0)), at(9500)), Twice);
        assert_eq!(p.take(&m(Via::Title, "Nguyễn Sơn", "Ok", Some(1)), at(10_400)), New);
        assert_eq!(p.take(&m(Via::Page, "Nguyễn Sơn", "Ok", Some(0)), at(10_500)), New);
        // Windows báo hai lần là hai tin.
        assert_eq!((p.take(&m(Via::Toast, "Mẹ", "Alo", None), at(10_600)), p.take(&m(Via::Toast, "Mẹ", "Alo", None), at(10_605))), (New, New));
        // Cùng tin đó mà trang viết khác đi: giờ ghi cũ hơn lúc đã hiện.
        assert_eq!(p.take(&m(Via::Title, "Mẹ", "Mẹ đã gửi một ảnh", Some(10)), at(11_100)), Twice);
        assert_eq!(p.take(&m(Via::Title, "Mẹ", "Ăn cơm", Some(2)), at(11_100)), New);
        // Có từ trước khi mở đảo: vào danh sách mà không báo.
        let mut p = Past::new(t0);
        assert_eq!(p.take(&m(Via::Title, "Bích", "Alo", Some(1)), at(5)), New, "đảo vừa mở, tin vừa tới");
        assert_eq!((p.take(&m(Via::Title, "Lan", "Hôm qua", Some(1440)), at(60)), p.take(&m(Via::Title, "Lan", "Hôm qua", Some(1440)), at(90))), (Quiet, Twice));
        // Chỉ biết tên trước, một lúc sau mới đọc được chữ.
        assert_eq!((p.take(&m(Via::Title, "Hà", "", None), at(300)), p.take(&m(Via::Title, "Trần Hà", "Xong chưa", Some(5)), at(420))), (New, Quiet));
        assert_eq!(p.take(&Mail { from: From::Zalo, ..m(Via::Toast, "Hà", "Alo", None) }, at(500)), New);
    }

    #[test]
    fn other_chat_pages_are_counted() {
        let some = |t: &str| waiting(t).map(|w| (w.0, w.2));
        assert_eq!(some("(2) WhatsApp - Memory usage - 200 MB"), Some(("WhatsApp", 2)));
        assert_eq!(some("(1) Discord | @An"), Some(("Discord", 1)));
        assert_eq!(some("Instagram"), Some(("Instagram", 0)));
        for t in ["(3) Cách dùng WhatsApp - YouTube", "(9) Home / X", "(x) WhatsApp", "Discord là gì", ""] { assert_eq!(some(t), None, "{t}"); }
        let (mut c, t) = (Counts::default(), Instant::now());
        let mut go = |s: u64, a: &str, on| c.feed(&[a.into()], on, t + Duration::from_secs(s)).len();
        assert_eq!(go(0, "(2) WhatsApp", None), 0, "có sẵn từ trước");
        assert_eq!((go(3, "(3) WhatsApp", None), go(6, "(3) WhatsApp", None)), (1, 0));
        assert_eq!((go(9, "WhatsApp", None), go(12, "(3) WhatsApp", None)), (0, 0), "nhấp nháy");
        go(15, "WhatsApp", None);
        assert_eq!((go(30, "WhatsApp", None), go(33, "(1) WhatsApp", None)), (0, 1), "đọc rồi có tin mới");
        assert_eq!(go(36, "(2) WhatsApp", Some(0)), 0, "đang nhìn");
    }

    #[test]
    fn page_titles_tell_when_there_is_mail() {
        assert_eq!(calling("(2) Messenger | Facebook - Personal - Microsoft Edge"), Some(None));
        assert_eq!(calling("Nguyễn Ánh đã nhắn tin cho bạn - Google Chrome"), Some(Some("Nguyễn Ánh".into())));
        assert_eq!(calling("(1) An messaged you"), Some(Some("An".into())));
        for t in ["Messenger | Facebook", "(3) Facebook - Personal", "(12) Nhạc hay - YouTube", "(xem) Messenger", "đã nhắn tin cho bạn", ""] { assert_eq!(calling(t), None, "{t}"); }
    }
}
