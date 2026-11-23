//! 메인 창/뷰어 창 크기 기억, 정본은 ZipMania.toml, 기록은 창이 파괴될 때 1회
//! 압축/해제 창 제외, 진행↔폼 전환이 FORM_SIZE 로 크기를 되돌린다(D3.4)

use crate::settings::Settings;

/// 메인 창 최소 크기(CSS px)
pub const MIN_W: i32 = 690;
pub const MIN_H: i32 = 420;

/// 메인 창 기본 크기(CSS px), 폭 = Windows 최소 폭, macOS 압축 크기 열까지(트리 240 + 이름, 크기, 압축 484 + 여유) (D3.22)
#[cfg(not(target_os = "macos"))]
pub const DEF_W: i32 = MIN_W;
#[cfg(target_os = "macos")]
pub const DEF_W: i32 = 740;
pub const DEF_H: i32 = 600;

/// 마지막 비최대화 크기, width/height 의 0 = 아직 모름
#[derive(Default, Clone, Copy)]
pub struct Geom {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub dirty: bool,
}

/// 저장값 → 실제로 적용할 크기, 최소 크기와 주 모니터 작업 영역으로 clamp
pub fn restore_size(s: &Settings) -> (i32, i32) {
    let (mut w, mut h) = if s.window_width > 0 && s.window_height > 0 {
        (s.window_width as i32, s.window_height as i32)
    } else {
        (DEF_W, DEF_H)
    };
    let (mw, mh) = crate::wnd::primary_work_area();
    if mw > 0 && mh > 0 {
        w = w.min(mw);
        h = h.min(mh);
    }
    (w.max(MIN_W), h.max(MIN_H))
}

/// 크기 이벤트 → 캐시, 최대화는 플래그만, 숨긴 창의 이벤트는 사용자 조작이 아니라 버린다
pub fn track(g: &mut Geom, visible: bool, w: i32, h: i32, maximized: bool) {
    if !visible {
        return;
    }
    if maximized {
        g.maximized = true;
        g.dirty = true;
        return;
    }
    if w <= 0 || h <= 0 {
        return;
    }
    g.width = w;
    g.height = h;
    g.maximized = false;
    g.dirty = true;
}

/// 기록, 저장 직전 재읽기로 다른 창이 바꾼 필드 보존, 읽지 못하면 미저장
pub fn save(g: &Geom) {
    if !g.dirty {
        return;
    }
    let (mut s, trusted) = crate::settings::load_checked();
    if !trusted {
        return;
    }
    if g.width > 0 && g.height > 0 {
        s.window_width = g.width as u32;
        s.window_height = g.height as u32;
    }
    s.window_maximized = g.maximized;
    let _ = crate::settings::save(&s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 최대화와_최소화는_크기를_덮지_않는다() {
        let mut g = Geom::default();
        track(&mut g, true, 900, 700, false);
        track(&mut g, true, 1920, 1040, true);
        assert_eq!((g.width, g.height, g.maximized), (900, 700, true));
        track(&mut g, true, 0, 0, false);
        assert_eq!((g.width, g.height), (900, 700));
        track(&mut g, false, 300, 300, false);
        assert_eq!((g.width, g.height), (900, 700), "숨긴 창의 크기가 기록됐다");
        track(&mut g, true, 800, 600, false);
        assert!(!g.maximized);
    }
}
