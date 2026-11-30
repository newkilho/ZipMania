//! 테마 프리셋 = klib_theme 표, 앱 몫 = 캡션 색(툴바 맨 위), 앱 고유 변수

pub use klib_theme::{preset, Preset, PRESETS};
use klib_theme::mix;

/// 스킨 CSS 의 툴바 맨 위 색, 라이트 = --toolbar-deep, 다크 = --surface
const SKIN_LIGHT_TOOLBAR: u32 = 0x2563eb;
const SKIN_DARK_TOOLBAR: u32 = 0x252526;

/// 캡션 바탕 = 툴바 맨 위 색(라이트 계열 물결 그라데이션 시작, 다크 계열 surface)
pub fn caption(p: &Preset) -> u32 {
    match (&p.ui, p.dark) {
        (None, false) => SKIN_LIGHT_TOOLBAR,
        (None, true) => SKIN_DARK_TOOLBAR,
        (Some(_), false) => toolbar_deep(p.accent),
        (Some(u), true) => u.surface,
    }
}

fn toolbar_deep(accent: u32) -> u32 {
    mix(accent, 0x000000, 0.18)
}

/// 스킨 시트 뒤에 붙일 프리셋 규칙(표준 변수 + 앱 고유 변수), 라이트/다크는 빈 문자열
pub fn overrides(p: &Preset) -> String {
    let Some(u) = &p.ui else { return String::new() };
    let acc = p.accent;
    let mut own = vec![("icon-archive", acc), ("tree-bg", u.bg), ("neutral-bg", u.surface)];
    if !p.dark {
        // 라이트 툴바 물결 = 강조색 계열
        own.extend([
            ("toolbar-deep", toolbar_deep(acc)),
            ("toolbar-shallow", mix(acc, 0xffffff, 0.3)),
            ("toolbar-foam", mix(acc, 0xffffff, 0.7)),
            ("toolbar-ink", mix(acc, 0x000000, 0.6)),
        ]);
    }
    format!("\n{}", p.rule(&own))
}

#[cfg(test)]
mod tests {
    use super::*;
    use klib_theme::hex;

    #[test]
    fn 프리셋_고르기() {
        assert_eq!(preset("system", true).id, "dark");
        assert_eq!(preset("system", false).id, "light");
        assert_eq!(preset("sepia", true).id, "sepia");
        assert_eq!(preset("??", false).id, "light");
        assert!(preset("forest", false).dark);
    }

    #[test]
    fn 덮어쓰기_규칙() {
        assert!(overrides(preset("light", false)).is_empty());
        assert!(overrides(preset("dark", true)).is_empty());
        let c = overrides(preset("sepia", false));
        assert!(c.contains("--accent: #b5651d !important;") && c.contains("--bg: #f8f1e3 !important;"), "{c}");
        assert!(c.contains("--tree-bg: #f8f1e3 !important;") && c.contains("--toolbar-deep:"), "{c}");
        assert!(!overrides(preset("midnight", true)).contains("--toolbar-deep:"));
    }

    #[test]
    fn 캡션은_툴바_색이다() {
        let light = include_str!("../../skin/default/light.css");
        let dark = include_str!("../../skin/default/dark.css");
        assert!(light.contains(&format!("--toolbar-deep: {};", hex(SKIN_LIGHT_TOOLBAR))));
        assert!(dark.contains(&format!("--surface: {};", hex(SKIN_DARK_TOOLBAR))));
        assert!(dark.contains("--toolbar-bg: var(--surface);"));
        let sepia = preset("sepia", false);
        assert!(overrides(sepia).contains(&format!("--toolbar-deep: {} !important;", hex(caption(sepia)))));
        assert_eq!(caption(preset("midnight", true)), 0x151e33);
    }

    #[test]
    fn 설정_창에_모든_테마가_있다() {
        let html = include_str!("../ui/settings.html");
        for id in std::iter::once("system").chain(PRESETS.iter().map(|p| p.id)) {
            assert!(html.contains(&format!("<option value=\"{id}\">")), "{id}");
        }
    }
}
