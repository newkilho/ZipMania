//! UI 텍스트 정본(strings.rs)과 셸 확장용 생성물 만들기
//!
//! strings 정본 표(LANGS, LANG_LABELS, STRINGS)
//! text/lang_index Rust 쪽 조회
//! shell_header 생성물 본문, 파일로 쓰는 것은 gen-strings
//! mac_lproj_files macOS 번들 지역화 본문, 번들에 쓰는 것은 gen-strings --mac

mod strings;

pub use strings::{LANGS, LANG_LABELS, STRINGS};

/// 모르는 언어가 떨어질 자리, LANGS 안의 영어 위치
const FALLBACK: usize = 0;

/// 셸 확장이 포함하는 헤더, 정본에서 생성
pub const SHELL_HEADER_PATH: &str = "shellext/strings.generated.h";

/// 언어 코드 → LANGS 인덱스, 모르는 언어는 영어
pub fn lang_index(lang: &str) -> usize {
    LANGS.iter().position(|&c| c == lang).unwrap_or(FALLBACK)
}

/// 키와 언어로 번역 하나, 없는 키는 키 문자열 그대로
pub fn text(key: &'static str, lang: &str) -> &'static str {
    let i = lang_index(lang);
    STRINGS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v[i])
        .unwrap_or(key)
}

/// HTML 템플릿의 {{키}} → 그 언어의 문구, 모르는 키는 그대로, load_html 전에 한 번
pub fn fill(template: &str, lang: &str) -> String {
    let i = lang_index(lang);
    let mut out = String::with_capacity(template.len() + 512);
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let key = after[..end].trim();
                match STRINGS.iter().find(|(k, _)| *k == key) {
                    Some((_, v)) => html_escape(v[i], &mut out),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// 문구를 HTML 텍스트 자리에 넣을 때의 이스케이프
pub fn html_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// C 와이드 문자열 리터럴 하나
fn c_str(s: &str, out: &mut String) {
    out.push_str("L\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Finder 서비스 메뉴 문구 키, 순서 = Info.plist NSServices 순서, 영어 값 = NSMenuItem default (D3.22)
pub const MAC_SERVICE_KEYS: [&str; 2] = ["shell.compress", "shell.extract"];

/// macOS 번들 지역화 파일들(lproj 폴더, 파일 이름, 본문), 언어마다 ServicesMenu.strings + InfoPlist.strings (D3.22)
pub fn mac_lproj_files() -> Vec<(String, &'static str, String)> {
    let mut out = Vec::new();
    for code in LANGS {
        let mut services = String::from("/* 생성물, 정본은 zipmania-i18n 의 strings.rs */\n");
        for key in MAC_SERVICE_KEYS {
            strings_line(text(key, "en"), text(key, code), &mut services);
        }
        let mut info = String::from("/* 생성물, 정본은 zipmania-i18n 의 strings.rs */\n");
        let name = text("app.name", code);
        strings_line("CFBundleDisplayName", name, &mut info);
        strings_line("CFBundleName", name, &mut info);
        let dir = format!("{code}.lproj");
        out.push((dir.clone(), "ServicesMenu.strings", services));
        out.push((dir, "InfoPlist.strings", info));
    }
    out
}

/// .strings 한 줄, "키" = "값";
fn strings_line(key: &str, value: &str, out: &mut String) {
    for (i, s) in [key, value].into_iter().enumerate() {
        if i > 0 {
            out.push_str(" = ");
        }
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push_str(";\n");
}

/// 셸 확장 메뉴 문구, (정본 키, C 필드명) 짝을 언어 순서로
pub fn shell_header() -> String {
    const FIELDS: [(&str, &str); 11] = [
        ("shell.compressZipPre", "compressZipPre"),
        ("shell.compressZipPost", "compressZipPost"),
        ("shell.compress", "compress"),
        ("shell.compressEach", "compressEach"),
        ("shell.extractHere", "extractHere"),
        ("shell.extractToPre", "extractToPre"),
        ("shell.extractToPost", "extractToPost"),
        ("shell.extract", "extract"),
        ("shell.open", "open"),
        ("shell.extractEach", "extractEach"),
        ("app.name", "appName"),
    ];

    let mut s = String::with_capacity(16 * 1024);
    s.push_str("// 생성물 — 손으로 고치지 말 것, 정본은 zipmania-i18n 의 strings.rs\n");
    s.push_str("// 갱신 = cargo run -p zipmania-i18n --bin gen-strings\n");
    s.push_str("#pragma once\n\n");
    s.push_str("// 메뉴 문구 한 벌, Pre/Post 는 이름을 사이에 끼우는 앞뒤 조각\n");
    s.push_str("struct MenuText\n{\n");
    for (_, field) in FIELDS {
        s.push_str("    const wchar_t* ");
        s.push_str(field);
        s.push_str(";\n");
    }
    s.push_str("};\n\n");
    s.push_str("// 언어별 메뉴 문구, 코드 순서는 LANGS 와 같다\n");
    s.push_str("static const struct\n{\n    const wchar_t* code;\n    MenuText text;\n} kMenuTexts[] = {\n");
    for (i, code) in LANGS.iter().enumerate() {
        s.push_str("    {");
        c_str(code, &mut s);
        s.push_str(",\n     {");
        for (j, (key, _)) in FIELDS.iter().enumerate() {
            if j > 0 {
                s.push_str(",\n      ");
            }
            c_str(text(key, code), &mut s);
        }
        s.push_str("}},\n");
        let _ = i;
    }
    s.push_str("};\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 저장소 루트, 이 크레이트는 crates/zipmania-i18n 에 있다
    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn 폴백은_영어다() {
        assert_eq!(LANGS[FALLBACK], "en");
        assert_eq!(lang_index("xx"), FALLBACK);
        assert_eq!(lang_index("ko"), 4);
    }

    /// 표준 22개 언어 + 맨 뒤 th(klib_lang::lang_key 가 그대로 돌려주는 예외) (D3.23)
    #[test]
    fn 언어는_표준_22개와_태국어다() {
        assert_eq!(LANGS[..22], klib_lang::LANGS);
        assert_eq!(LANGS[22], "th");
        assert_eq!(klib_lang::lang_key("th-TH"), "th");
    }

    /// 표기 개수가 어긋나면 선택 목록에 빈 항목이 생긴다
    #[test]
    fn 언어_표기가_코드와_짝이다() {
        assert_eq!(LANGS.len(), LANG_LABELS.len());
        for (i, label) in LANG_LABELS.iter().enumerate() {
            assert!(!label.trim().is_empty(), "{} 표기가 비었다", LANGS[i]);
        }
    }

    /// 빈 번역은 화면에 빈칸으로 나온다, 키 중복은 뒤엣것이 영영 안 불린다
    #[test]
    fn 모든_항목이_모든_언어를_채운다() {
        let mut seen: Vec<&str> = Vec::new();
        for (key, vals) in STRINGS {
            assert!(!seen.contains(key), "{key} 가 두 번 있다");
            seen.push(key);
            for (i, v) in vals.iter().enumerate() {
                assert!(!v.trim().is_empty(), "{key} 의 {} 번역이 비었다", LANGS[i]);
            }
        }
    }

    /// 치환자가 어긋나면 {count} 가 그대로 노출되거나 값이 사라진다
    #[test]
    fn 치환자가_언어마다_같다() {
        fn holders(s: &str) -> Vec<String> {
            let mut v: Vec<String> = Vec::new();
            let b: Vec<char> = s.chars().collect();
            let mut i = 0;
            while i < b.len() {
                if b[i] == '{' {
                    if let Some(end) = b[i + 1..].iter().position(|&c| c == '}') {
                        v.push(b[i + 1..i + 1 + end].iter().collect());
                        i += end + 2;
                        continue;
                    }
                }
                i += 1;
            }
            v.sort();
            v
        }
        for (key, vals) in STRINGS {
            let want = holders(vals[0]);
            for (i, v) in vals.iter().enumerate() {
                assert_eq!(holders(v), want, "{key} 의 {} 치환자가 다르다", LANGS[i]);
            }
        }
    }

    /// Rust 코드가 부르는 키가 빠지면 화면에 키 문자열이 나온다
    #[test]
    fn 코드가_쓰는_키가_표에_있다() {
        for key in [
            "assoc.typeName",
            "app.name",
            "compress.windowTitle",
            "extract.windowTitle",
            "settings.title",
        ] {
            assert!(
                STRINGS.iter().any(|(k, _)| *k == key),
                "{key} 가 표에 없다"
            );
        }
        assert!(text("assoc.typeName", "ko").contains("{ext}"));
    }

    /// 화면 HTML(app/ui/**/*.html)의 {{키}} 가 표에 없으면 화면에 키 문자열이 나온다
    #[test]
    fn 화면_html_의_키가_표에_있다() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().map(|x| x == "html").unwrap_or(false) {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&repo_root().join("app").join("ui"), &mut files);
        assert!(!files.is_empty(), "app/ui 에 html 이 없다");
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            let mut rest = src.as_str();
            while let Some(i) = rest.find("{{") {
                let after = &rest[i + 2..];
                let Some(j) = after.find("}}") else { break };
                let key = after[..j].trim();
                assert!(
                    STRINGS.iter().any(|(k, _)| *k == key),
                    "{} 의 {{{{{key}}}}} 가 표에 없다",
                    f.display()
                );
                rest = &after[j + 2..];
            }
        }
        assert_eq!(fill("<b>{{common.close}}</b> {{없는키}}", "en"), "<b>Close</b> {{없는키}}");
    }

    /// 언어마다 두 파일, 따옴표 이스케이프
    #[test]
    fn 맥_지역화_파일() {
        let files = mac_lproj_files();
        assert_eq!(files.len(), LANGS.len() * 2);
        let ko = files.iter().find(|(d, f, _)| d == "ko.lproj" && *f == "ServicesMenu.strings").unwrap();
        assert!(ko.2.contains("\"Compress with ZipMania\" = \"집매니아로 압축하기\";\n"));
        let mut s = String::new();
        strings_line("a\"b", "c\\d", &mut s);
        assert_eq!(s, "\"a\\\"b\" = \"c\\\\d\";\n");
    }

    /// 정본을 고치고 생성기를 돌리지 않으면 셸 확장이 옛 문구로 남는다
    #[test]
    fn 생성물이_정본과_같다() {
        for (path, want) in [(SHELL_HEADER_PATH, shell_header())] {
            let full = repo_root().join(path);
            let got = std::fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("{path} 를 읽지 못했다: {e}"));
            assert_eq!(
                got.replace("\r\n", "\n"),
                want.replace("\r\n", "\n"),
                "{path} 가 정본과 다르다 — cargo run -p zipmania-i18n --bin gen-strings"
            );
        }
    }
}
