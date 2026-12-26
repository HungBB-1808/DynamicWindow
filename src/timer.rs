//! Hẹn giờ đếm ngược.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Timer {
    Off,
    Running { end: Instant, total: Duration },
    Paused { left: Duration, total: Duration },
}

impl Timer {
    pub fn start(minutes: u64, now: Instant) -> Self {
        let total = Duration::from_secs(minutes * 60);
        Self::Running { end: now + total, total }
    }

    pub fn left(&self, now: Instant) -> Option<Duration> {
        match *self {
            Self::Off => None,
            Self::Running { end, .. } => Some(end.saturating_duration_since(now)),
            Self::Paused { left, .. } => Some(left),
        }
    }

    pub fn running(&self) -> bool { matches!(self, Self::Running { .. }) }

    pub fn toggle(&mut self, now: Instant) {
        *self = match *self {
            Self::Off => Self::Off,
            Self::Running { end, total } => Self::Paused { left: end.saturating_duration_since(now), total },
            Self::Paused { left, total } => Self::Running { end: now + left, total },
        };
    }

    pub fn add(&mut self, d: Duration) {
        match self {
            Self::Off => {}
            Self::Running { end, total } => { *end += d; *total += d; }
            Self::Paused { left, total } => { *left += d; *total += d; }
        }
    }

    /// Phần còn lại, từ 1 về 0.
    pub fn fraction(&self, now: Instant) -> f32 {
        match (self.left(now), *self) {
            (Some(l), Self::Running { total, .. } | Self::Paused { total, .. }) => l.as_secs_f32() / total.as_secs_f32().max(1.0),
            _ => 0.0,
        }
    }

    pub fn label(&self, now: Instant) -> String {
        // Làm tròn lên để vừa bấm 5 phút thì thấy 5:00.
        let s = self.left(now).unwrap_or_default().as_millis().div_ceil(1000);
        if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
    }

    /// Thời điểm con số hiển thị đổi lần tới.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        let Self::Running { end, .. } = *self else { return None };
        let left = end.saturating_duration_since(now);
        let part = left.subsec_nanos() as u64;
        Some(now + Duration::from_nanos(if part == 0 { 1_000_000_000 } else { part }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_and_formats() {
        let t0 = Instant::now();
        let t = Timer::start(5, t0);
        assert_eq!(t.label(t0), "5:00");
        assert_eq!(t.label(t0 + Duration::from_millis(1)), "5:00");
        assert_eq!(t.label(t0 + Duration::from_secs(1)), "4:59");
        assert_eq!(t.label(t0 + Duration::from_secs(400)), "0:00");
        assert_eq!(Timer::start(65, t0).label(t0), "1:05:00");
    }

    #[test]
    fn pause_keeps_time_left() {
        let t0 = Instant::now();
        let mut t = Timer::start(5, t0);
        t.toggle(t0 + Duration::from_secs(60));
        assert_eq!(t.label(t0 + Duration::from_secs(9999)), "4:00");
        t.toggle(t0 + Duration::from_secs(100));
        assert_eq!(t.label(t0 + Duration::from_secs(110)), "3:50");
        t.add(Duration::from_secs(60));
        assert_eq!(t.label(t0 + Duration::from_secs(110)), "4:50");
    }

    #[test]
    fn wakes_exactly_when_the_number_changes() {
        let t0 = Instant::now();
        let t = Timer::start(1, t0);
        let next = t.next_change(t0 + Duration::from_millis(300)).unwrap();
        assert_eq!(next, t0 + Duration::from_secs(1));
        assert_eq!(t.next_change(t0), Some(t0 + Duration::from_secs(1)));
    }
}
