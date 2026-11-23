//! 테마 프리셋, 라이트/다크 = 스킨 CSS 값 그대로, 나머지 = 스킨 시트 뒤에 붙는 변수 덮어쓰기

/// 화면 변수 묶음
struct Ui {
    bg: u32,
    surface: u32,
    border: u32,
    text: u32,
    muted: u32,
    btn_bg: u32,
}

/// 테마 하나, ui 가 None 이면 스킨 CSS 값 그대로
pub struct Preset {
    pub id: &'static str,
    pub dark: bool,
    accent: u32,
    ui: Option<Ui>,
}

/// 설정 창 순서, system 은 OS 에 따라 light/dark
pub const PRESETS: &[Preset] = &[
    Preset { id: "light", dark: false, accent: 0x3b82f6, ui: None },
    Preset { id: "dark", dark: true, accent: 0x3b82f6, ui: None },
    Preset {
        id: "lavender",
        dark: false,
        accent: 0x7c5cd6,
        ui: Some(Ui { bg: 0xf7f5fc, surface: 0xece8f6, border: 0xd9d2ea, text: 0x2a2438, muted: 0x857c99, btn_bg: 0xfbfaff }),
    },
    Preset {
        id: "mint",
        dark: false,
        accent: 0x10a37f,
        ui: Some(Ui { bg: 0xf3faf7, surface: 0xe4f2ec, border: 0xcde4da, text: 0x1d2e27, muted: 0x7a978b, btn_bg: 0xf9fdfb }),
    },
    Preset {
        id: "sepia",
        dark: false,
        accent: 0xb5651d,
        ui: Some(Ui { bg: 0xf8f1e3, surface: 0xefe4cf, border: 0xdccdb0, text: 0x3b2f22, muted: 0x8f7d66, btn_bg: 0xfbf6ec }),
    },
    Preset {
        id: "pink",
        dark: false,
        accent: 0xd6457f,
        ui: Some(Ui { bg: 0xfdf5f8, surface: 0xf8e6ee, border: 0xecd0dc, text: 0x33222a, muted: 0x9c7b89, btn_bg: 0xfffafc }),
    },
    Preset {
        id: "midnight",
        dark: true,
        accent: 0x5b8def,
        ui: Some(Ui { bg: 0x0f1626, surface: 0x151e33, border: 0x26314d, text: 0xd8e0f0, muted: 0x8592ad, btn_bg: 0x1c2640 }),
    },
    Preset {
        id: "forest",
        dark: true,
        accent: 0x4caf7a,
        ui: Some(Ui { bg: 0x142019, surface: 0x1a2920, border: 0x2c3f33, text: 0xd6e5da, muted: 0x8aa292, btn_bg: 0x213328 }),
    },
];

/// 스킨 CSS 의 툴바 맨 위 색, 라이트 = --toolbar-deep, 다크 = --surface
const SKIN_LIGHT_TOOLBAR: u32 = 0x2563eb;
const SKIN_DARK_TOOLBAR: u32 = 0x252526;

/// 라이트 툴바 위 가장자리에서 가장 밝은 곳(x 12%)의 흰빛 비율, light.css 의 radial-gradient(ellipse at 12% -30%, 45% → 60%)
const LIGHT_TOOLBAR_HIGHLIGHT: f32 = 0.33;

impl Preset {
    /// 캡션 바탕 = 툴바 위 가장자리의 가장 밝은 색(라이트 계열 = 물결 시작색 + 흰빛, 다크 계열 surface)
    pub fn caption(&self) -> u32 {
        match (&self.ui, self.dark) {
            (None, false) => mix(SKIN_LIGHT_TOOLBAR, 0xffffff, LIGHT_TOOLBAR_HIGHLIGHT),
            (None, true) => SKIN_DARK_TOOLBAR,
            (Some(_), false) => mix(toolbar_deep(self.accent), 0xffffff, LIGHT_TOOLBAR_HIGHLIGHT),
            (Some(u), true) => u.surface,
        }
    }
}

fn toolbar_deep(accent: u32) -> u32 {
    mix(accent, 0x000000, 0.18)
}

/// 설정의 theme 이름 → 프리셋, system 과 모르는 이름은 OS 다크 여부로 light/dark
pub fn preset(id: &str, system_dark: bool) -> &'static Preset {
    PRESETS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(if system_dark { &PRESETS[1] } else { &PRESETS[0] })
}

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

/// a 와 b 를 t(0~1, b 쪽)만큼 섞은 색
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 0xff) as f32;
        let y = ((b >> s) & 0xff) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// 스킨 시트 뒤에 붙일 :root 변수 덮어쓰기, 라이트/다크는 빈 문자열
pub fn overrides(p: &Preset) -> String {
    let Some(u) = &p.ui else { return String::new() };
    let acc = p.accent;
    let (on_bg, on_border) = if p.dark { (0.25, 0.5) } else { (0.16, 0.38) };
    let mut v = vec![
        ("bg", u.bg),
        ("surface", u.surface),
        ("border", u.border),
        ("text", u.text),
        ("text-muted", u.muted),
        ("btn-bg", u.btn_bg),
        ("accent", acc),
        ("icon-archive", acc),
        ("tree-bg", u.bg),
        ("neutral-bg", u.surface),
        ("scroll-thumb", mix(u.bg, u.text, 0.18)),
        ("scroll-thumb-hover", mix(u.bg, u.text, 0.32)),
        ("nav-on-bg", mix(u.bg, acc, on_bg)),
        ("nav-on-border", mix(u.bg, acc, on_border)),
    ];
    if !p.dark {
        // 라이트 툴바 물결 = 강조색 계열
        v.extend([
            ("toolbar-deep", toolbar_deep(acc)),
            ("toolbar-shallow", mix(acc, 0xffffff, 0.3)),
            ("toolbar-foam", mix(acc, 0xffffff, 0.7)),
            ("toolbar-ink", mix(acc, 0x000000, 0.6)),
        ]);
    }
    let body: String = v.iter().map(|(k, c)| format!("--{k}: {}; ", hex(*c))).collect();
    format!("\n:root {{ {body}}}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 프리셋_고르기() {
        assert_eq!(preset("system", true).id, "dark");
        assert_eq!(preset("system", false).id, "light");
        assert_eq!(preset("sepia", true).id, "sepia");
        assert_eq!(preset("??", false).id, "light");
        assert!(preset("forest", false).dark);
        let mut ids: Vec<_> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
    }

    #[test]
    fn 덮어쓰기_규칙() {
        assert_eq!(mix(0x000000, 0xffffff, 0.5), 0x808080);
        assert!(overrides(preset("light", false)).is_empty());
        assert!(overrides(preset("dark", true)).is_empty());
        let c = overrides(preset("sepia", false));
        assert!(c.contains("--accent: #b5651d;") && c.contains("--bg: #f8f1e3;") && c.contains("--toolbar-deep:"));
        assert!(!overrides(preset("midnight", true)).contains("--toolbar-deep:"));
    }

    #[test]
    fn 캡션은_툴바_색이다() {
        let light = include_str!("../../skin/default/light.css");
        let dark = include_str!("../../skin/default/dark.css");
        assert!(light.contains(&format!("--toolbar-deep: {};", hex(SKIN_LIGHT_TOOLBAR))));
        assert!(dark.contains(&format!("--surface: {};", hex(SKIN_DARK_TOOLBAR))));
        assert!(dark.contains("--toolbar-bg: var(--surface);"));
        assert!(light.contains("radial-gradient(ellipse at 12% -30%, rgb(255 255 255 / 45%) 0%, rgb(255 255 255 / 0%) 60%)"));
        let sepia = preset("sepia", false);
        let deep = toolbar_deep(sepia.accent);
        assert!(overrides(sepia).contains(&format!("--toolbar-deep: {};", hex(deep))));
        assert_eq!(sepia.caption(), mix(deep, 0xffffff, LIGHT_TOOLBAR_HIGHLIGHT));
        assert_eq!(preset("midnight", true).caption(), 0x151e33);
    }

    #[test]
    fn 설정_창에_모든_테마가_있다() {
        let html = include_str!("../ui/settings.html");
        for id in std::iter::once("system").chain(PRESETS.iter().map(|p| p.id)) {
            assert!(html.contains(&format!("<option value=\"{id}\">")), "{id}");
        }
    }
}
