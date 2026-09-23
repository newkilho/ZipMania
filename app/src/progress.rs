//! 진행 속도, 남은 시간 계산 + 표시 문자열, 시각을 호출측이 넘기는 순수 함수(테스트용)
//! 속도는 지수이동평균, 순간값은 파일 경계마다 튀고 누적 평균은 뒤늦게 따라온다

use std::time::Instant;

/// 표본 최소 간격, 이보다 잦은 이벤트는 앞 표본에 합친다
const MIN_SAMPLE_MS: u128 = 400;
/// 지수이동평균 가중치, 최근 표본 비중
const ALPHA: f64 = 0.3;

/// 속도 측정기, bps = 초당 바이트(0 = 아직 모름)
#[derive(Debug, Clone, Copy)]
pub struct Meter {
    pub start: Instant,
    last: Instant,
    last_done: u64,
    pub bps: f64,
}

impl Meter {
    pub fn new(now: Instant, done: u64) -> Self {
        Meter { start: now, last: now, last_done: done, bps: 0.0 }
    }

    /// 표본 추가, 간격 미달이면 그대로, 처리량이 줄면(배치 다음 항목) 속도를 유지한 채 기준만 옮긴다
    pub fn sample(&mut self, done: u64, now: Instant) {
        if done < self.last_done {
            self.last = now;
            self.last_done = done;
            return;
        }
        let dt = now.duration_since(self.last).as_millis();
        if dt < MIN_SAMPLE_MS {
            return;
        }
        let inst = (done - self.last_done) as f64 * 1000.0 / dt as f64;
        self.bps = if self.bps > 0.0 { ALPHA * inst + (1.0 - ALPHA) * self.bps } else { inst };
        self.last = now;
        self.last_done = done;
    }

    /// 남은 시간(초), 속도를 모르거나 총량이 없으면 None
    pub fn eta_sec(&self, done: u64, total: u64) -> Option<f64> {
        if self.bps <= 0.0 || total == 0 || total <= done {
            return None;
        }
        Some((total - done) as f64 / self.bps)
    }

    pub fn elapsed_sec(&self, now: Instant) -> f64 {
        now.duration_since(self.start).as_secs_f64()
    }
}

/// 초 → 시:분:초, 한 시간 미만이면 분:초, 모르면 —
pub fn format_duration(sec: Option<f64>) -> String {
    let Some(sec) = sec else { return "—".into() };
    if !sec.is_finite() || sec < 0.0 {
        return "—".into();
    }
    let total = sec.floor() as u64;
    let s = total % 60;
    let m = (total / 60) % 60;
    let h = total / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// 초당 바이트 → 표시, 모르면 —
pub fn format_speed(bps: f64) -> String {
    if !(bps > 0.0) || !bps.is_finite() {
        return "—".into();
    }
    format!("{}/s", crate::text::format_size(bps as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn 측정기_표본과_예상시간() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0, 0);
        m.sample(1000, t0 + Duration::from_millis(100));
        assert_eq!(m.bps, 0.0, "간격 미달 표본을 받았다");
        m.sample(1000, t0 + Duration::from_millis(1000));
        assert!((m.bps - 1000.0).abs() < 1.0);
        assert_eq!(m.eta_sec(1000, 3000).map(|e| e.round()), Some(2.0));
        assert_eq!(m.eta_sec(1000, 0), None, "총량 미상인데 남은 시간을 냈다");
        // 배치 다음 항목, 처리량이 줄어도 속도는 남는다
        m.sample(10, t0 + Duration::from_millis(2000));
        assert!(m.bps > 0.0);
    }

    #[test]
    fn 시간_문자열() {
        assert_eq!(format_duration(None), "—");
        assert_eq!(format_duration(Some(65.0)), "1:05");
        assert_eq!(format_duration(Some(3725.0)), "1:02:05");
        assert_eq!(format_speed(0.0), "—");
        assert_eq!(format_speed(2048.0), "2.0 KB/s");
    }
}
