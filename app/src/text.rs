//! 화면 문구 조회, {치환자} 채우기, 오류 코드 → errors.<code> 번역

use zipmania_i18n::text;

/// 문구 하나
pub fn t(key: &'static str, lang: &str) -> &'static str {
    text(key, lang)
}

/// {이름} 치환, 짝은 (이름, 값)
pub fn tf(key: &'static str, lang: &str, args: &[(&str, &str)]) -> String {
    let mut s = text(key, lang).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// 백엔드 오류 → 그 언어의 문장, errors.<code> 가 없으면 message(한국어 원문)
/// 파일 오류(output_error, io_error, read_error)는 message 끝의 OS 오류 원문(마지막 ": " 뒤, Windows 언어)만 보여 준다
/// missing_volume 은 번역 + message 끝의 빠진 볼륨 이름
pub fn err_text(code: &str, message: &str, lang: &str) -> String {
    let base = err_base(code, message, lang);
    if code == "missing_volume" {
        return match message.rsplit_once(": ") {
            Some((_, name)) if !name.trim().is_empty() => format!("{base} ({})", name.trim()),
            _ => base,
        };
    }
    if !matches!(code, "output_error" | "io_error" | "read_error") {
        return base;
    }
    match message.rsplit_once(": ") {
        Some((_, detail)) if !detail.trim().is_empty() => detail.trim().to_string(),
        _ => base,
    }
}

fn err_base(code: &str, message: &str, lang: &str) -> String {
    let key: &'static str = match code {
        "password_required" => "errors.password_required",
        "wrong_password" => "errors.wrong_password",
        "unsupported" => "errors.unsupported",
        "corrupt" => "errors.corrupt",
        "spawn_failed" => "errors.spawn_failed",
        "resource_error" => "errors.resource_error",
        "io_error" => "errors.io_error",
        "parse_error" => "errors.parse_error",
        "no_input" => "errors.no_input",
        "read_error" => "errors.read_error",
        "engine_error" => "errors.engine_error",
        "canceled" => "errors.canceled",
        "not_found" => "errors.not_found",
        "output_error" => "errors.output_error",
        "invalid_volume" => "errors.invalid_volume",
        "stale_volume" => "errors.stale_volume",
        "missing_volume" => "errors.missing_volume",
        "unsafe_path" => "errors.unsafe_path",
        "job_busy" => "errors.job_busy",
        "window_closed" => "errors.window_closed",
        "amsi_unavailable" => "errors.amsi_unavailable",
        "too_large" => "errors.too_large",
        "drag_failed" => "errors.drag_failed",
        _ => {
            return if message.is_empty() { text("errors.unknown", lang).to_string() } else { message.to_string() };
        }
    };
    text(key, lang).to_string()
}

#[cfg(test)]
mod err_tests {
    #[test]
    fn 파일_오류는_os_원문만_보여준다() {
        let m = "산출물을 제자리에 놓지 못했습니다(기존 파일은 그대로입니다): 다른 프로세스가 사용 중입니다. (os error 32)";
        let s = super::err_text("output_error", m, "en");
        assert_eq!(s, "다른 프로세스가 사용 중입니다. (os error 32)");
        assert_eq!(super::err_text("output_error", "", "en"), "Failed to write the output file.");
        assert_eq!(super::err_text("corrupt", "x: y", "en"), super::err_text("corrupt", "", "en"));
    }

    #[test]
    fn 빠진_볼륨은_이름을_붙인다() {
        let base = super::err_text("missing_volume", "", "en");
        assert!(base.starts_with("A volume of the split archive is missing"));
        assert_eq!(super::err_text("missing_volume", "분할 볼륨이 없습니다: a.vol3.egg", "en"), format!("{base} (a.vol3.egg)"));
        assert_eq!(super::err_text("missing_volume", "분할 볼륨이 없습니다.", "en"), base);
    }
}

/// 바이트 → 표시 문자열(1024 단위, 소수 한 자리)
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// 빠진 항목 → 작업 로그 줄, 항목마다 "<라벨>: <경로> — <사유> (원문)", 상한을 넘은 나머지는 마지막 한 줄
pub fn missing_log_lines(
    lang: &str,
    missing: &[zipmania_archive::MissingItem],
    total: usize,
    label: &str,
) -> Vec<String> {
    let count = total.max(missing.len());
    if count == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = missing
        .iter()
        .map(|m| {
            let detail = m.detail.as_deref().filter(|d| !d.is_empty()).map(|d| format!(" ({d})")).unwrap_or_default();
            format!("{label}: {} — {}{detail}", m.path, text(missing_key(&m.reason), lang))
        })
        .collect();
    if count > missing.len() {
        lines.push(tf("missing.more", lang, &[("count", &(count - missing.len()).to_string())]));
    }
    lines
}

/// MissingReason → missing.<reason> 키, 코드가 부르는 키는 i18n 테스트가 본다
fn missing_key(reason: &zipmania_archive::MissingReason) -> &'static str {
    use zipmania_archive::MissingReason as R;
    match reason {
        R::UnsafePath => "missing.unsafePath",
        R::SizeMismatch => "missing.sizeMismatch",
        R::CreateDir => "missing.createDir",
        R::CreateFile => "missing.createFile",
        R::Write => "missing.write",
        R::Commit => "missing.commit",
        R::Read => "missing.read",
        R::Link => "missing.link",
        R::Stat => "missing.stat",
        R::DirRead => "missing.dirRead",
        R::EntryRead => "missing.entryRead",
        R::Missing => "missing.missing",
        R::Unnamed => "missing.unnamed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 치환과_크기() {
        assert_eq!(tf("common.countParen", "en", &[("count", "3")]), text("common.countParen", "en").replace("{count}", "3"));
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }
}
