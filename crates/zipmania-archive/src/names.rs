//! 옛 형식 항목 이름 인코딩, UTF-8 표시 없는 zip, egg, alz 이름 전용 (D3.25)
//! 판별 = 아카이브 이름 전체를 모아 한 번, 사용자 선택 = 아카이브 경로별 덮어쓰기(같은 프로세스의 창 공유)

use std::collections::HashMap;
use std::sync::Mutex;

use encoding_rs::Encoding;

/// 지원 인코딩, 순서 = 화면 목록 순서
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum NameEnc {
    Utf8,
    Cp949,
    ShiftJis,
    Gbk,
    Big5,
    Cp437,
    Cp866,
    Cp874,
}

impl NameEnc {
    pub const ALL: [NameEnc; 8] = [
        NameEnc::Utf8,
        NameEnc::Cp949,
        NameEnc::ShiftJis,
        NameEnc::Gbk,
        NameEnc::Big5,
        NameEnc::Cp437,
        NameEnc::Cp866,
        NameEnc::Cp874,
    ];

    /// 설정, 화면 값용 식별자
    pub fn id(self) -> &'static str {
        match self {
            NameEnc::Utf8 => "utf-8",
            NameEnc::Cp949 => "cp949",
            NameEnc::ShiftJis => "shift_jis",
            NameEnc::Gbk => "gbk",
            NameEnc::Big5 => "big5",
            NameEnc::Cp437 => "cp437",
            NameEnc::Cp866 => "cp866",
            NameEnc::Cp874 => "cp874",
        }
    }

    pub fn from_id(id: &str) -> Option<NameEnc> {
        NameEnc::ALL.into_iter().find(|e| e.id() == id)
    }

    /// Windows 코드 페이지 번호, 7z.dll cp 속성용
    pub fn codepage(self) -> u32 {
        match self {
            NameEnc::Utf8 => 65001,
            NameEnc::Cp949 => 949,
            NameEnc::ShiftJis => 932,
            NameEnc::Gbk => 936,
            NameEnc::Big5 => 950,
            NameEnc::Cp437 => 437,
            NameEnc::Cp866 => 866,
            NameEnc::Cp874 => 874,
        }
    }

    pub fn from_codepage(cp: u32) -> Option<NameEnc> {
        NameEnc::ALL.into_iter().find(|e| e.codepage() == cp)
    }

    fn encoding(self) -> Option<&'static Encoding> {
        match self {
            NameEnc::Utf8 => Some(encoding_rs::UTF_8),
            NameEnc::Cp949 => Some(encoding_rs::EUC_KR),
            NameEnc::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            NameEnc::Gbk => Some(encoding_rs::GBK),
            NameEnc::Big5 => Some(encoding_rs::BIG5),
            NameEnc::Cp437 => None,
            NameEnc::Cp866 => Some(encoding_rs::IBM866),
            NameEnc::Cp874 => Some(encoding_rs::WINDOWS_874),
        }
    }

    /// 바이트 → 문자열, 잘못된 바이트 = U+FFFD
    pub fn decode(self, raw: &[u8]) -> String {
        match self.encoding() {
            Some(e) => e.decode_without_bom_handling(raw).0.into_owned(),
            None => raw.iter().map(|&b| cp437_char(b)).collect(),
        }
    }

    /// 문자열 → 바이트, 못 바꾸는 글자 있으면 None
    pub fn encode(self, s: &str) -> Option<Vec<u8>> {
        match self.encoding() {
            Some(e) => {
                let (b, _, bad) = e.encode(s);
                (!bad).then(|| b.into_owned())
            }
            None => s
                .chars()
                .map(|c| {
                    if c.is_ascii() {
                        Some(c as u8)
                    } else {
                        CP437_HIGH.iter().position(|&h| h == c).map(|i| 0x80 + i as u8)
                    }
                })
                .collect(),
        }
    }

    /// 잘못된 바이트 없이 풀리는가
    fn decodes_cleanly(self, raw: &[u8]) -> bool {
        match self.encoding() {
            Some(e) => e.decode_without_bom_handling_and_without_replacement(raw).is_some(),
            None => true,
        }
    }
}

/// CP437 상위 128자
const CP437_HIGH: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å',
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ',
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»',
    '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐',
    '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧',
    '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀',
    'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩',
    '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{a0}',
];

fn cp437_char(b: u8) -> char {
    if b < 0x80 {
        b as char
    } else {
        CP437_HIGH[(b - 0x80) as usize]
    }
}

static FALLBACK: Mutex<Option<NameEnc>> = Mutex::new(None);

/// 판별이 애매할 때의 기본값 지정, 맥 = UI 언어로 앱이 지정
pub fn set_fallback(enc: NameEnc) {
    *FALLBACK.lock().unwrap_or_else(|e| e.into_inner()) = Some(enc);
}

/// 기본값, 지정값 → Windows OEM 코드 페이지 → CP949
pub fn fallback() -> NameEnc {
    if let Some(e) = *FALLBACK.lock().unwrap_or_else(|e| e.into_inner()) {
        return e;
    }
    system_codepage().and_then(NameEnc::from_codepage).unwrap_or(NameEnc::Cp949)
}

#[cfg(windows)]
fn system_codepage() -> Option<u32> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetOEMCP() -> u32;
    }
    Some(unsafe { GetOEMCP() })
}

#[cfg(not(windows))]
fn system_codepage() -> Option<u32> {
    None
}

/// chardetng 추측 → 지원 인코딩, 라틴 단일 바이트 = CP437(zip 의 OEM 관례)
fn from_guess(e: &'static Encoding) -> Option<NameEnc> {
    if e == encoding_rs::EUC_KR {
        Some(NameEnc::Cp949)
    } else if e == encoding_rs::SHIFT_JIS || e == encoding_rs::EUC_JP || e == encoding_rs::ISO_2022_JP {
        Some(NameEnc::ShiftJis)
    } else if e == encoding_rs::GBK || e == encoding_rs::GB18030 {
        Some(NameEnc::Gbk)
    } else if e == encoding_rs::BIG5 {
        Some(NameEnc::Big5)
    } else if e == encoding_rs::IBM866 || e == encoding_rs::WINDOWS_1251 || e == encoding_rs::KOI8_R {
        Some(NameEnc::Cp866)
    } else if e == encoding_rs::WINDOWS_874 {
        Some(NameEnc::Cp874)
    } else if e == encoding_rs::WINDOWS_1252 || e == encoding_rs::WINDOWS_1250 || e == encoding_rs::ISO_8859_2 {
        Some(NameEnc::Cp437)
    } else {
        None
    }
}

/// UTF-8 표시 없는 이름들 → 인코딩, 비ASCII 없으면 None(아무것으로 읽어도 같음)
pub fn detect<'a>(raws: impl IntoIterator<Item = &'a [u8]>) -> Option<NameEnc> {
    detect_with(raws, fallback())
}

/// detect 본체, sys = 애매할 때의 기본값
fn detect_with<'a>(raws: impl IntoIterator<Item = &'a [u8]>, sys: NameEnc) -> Option<NameEnc> {
    let raws: Vec<&[u8]> = raws.into_iter().filter(|r| !r.is_ascii()).collect();
    if raws.is_empty() {
        return None;
    }
    if raws.iter().all(|r| std::str::from_utf8(r).is_ok()) {
        return Some(NameEnc::Utf8);
    }
    let mut det = chardetng::EncodingDetector::new();
    for r in &raws {
        det.feed(r, false);
        det.feed(b"\n", false);
    }
    det.feed(b"", true);
    let (guess, confident) = det.guess_assess(None, false);
    let guess = from_guess(guess);
    let sys_clean = raws.iter().all(|r| sys.decodes_cleanly(r));
    if sys_clean && (!confident || guess == Some(sys)) {
        return Some(sys);
    }
    if confident {
        if let Some(g) = guess {
            return Some(g);
        }
    }
    Some(guess.filter(|g| raws.iter().all(|r| g.decodes_cleanly(r))).unwrap_or(sys))
}

/// 비밀번호 → 복호에 시도할 바이트 후보, UTF-8 → encs → 기본값 순, 중복 제거 (D3.30)
pub fn password_candidates(pw: &str, encs: &[NameEnc]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = vec![pw.as_bytes().to_vec()];
    for e in encs.iter().copied().chain([fallback()]) {
        if let Some(b) = e.encode(pw) {
            if !out.contains(&b) {
                out.push(b);
            }
        }
    }
    out
}

static OVERRIDES: Mutex<Option<HashMap<String, NameEnc>>> = Mutex::new(None);

fn key(archive: &str) -> String {
    let p = std::fs::canonicalize(archive)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| archive.to_string());
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        p
    }
}

/// 사용자가 고른 인코딩 저장, None = 자동으로 되돌림
pub fn set_override(archive: &str, enc: Option<NameEnc>) {
    let mut g = OVERRIDES.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    match enc {
        Some(e) => {
            map.insert(key(archive), e);
        }
        None => {
            map.remove(&key(archive));
        }
    }
}

pub fn override_for(archive: &str) -> Option<NameEnc> {
    let g = OVERRIDES.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().and_then(|m| m.get(&key(archive)).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(e: &'static Encoding, s: &str) -> Vec<u8> {
        e.encode(s).0.into_owned()
    }

    /// 사용자 문의 비밀번호, 한글 6자 모두 확장 완성형
    const PW: &str = "_&>괉*Game.괤@_Suite_뙗^1554_v21.1.1.쮆137_*퐰Patch_뭃%#";

    #[test]
    fn 비밀번호_후보는_utf8_다음_이름_인코딩이다() {
        let c = password_candidates(PW, &[NameEnc::Cp949]);
        assert_eq!(c[0], PW.as_bytes());
        assert_eq!(c[1], enc(encoding_rs::EUC_KR, PW));
        assert!(c.len() <= 3);
        // ASCII = 어느 인코딩이든 같은 바이트 → 후보 하나
        assert_eq!(password_candidates("abc&>*%#", &NameEnc::ALL), vec![b"abc&>*%#".to_vec()]);
        // 못 바꾸는 인코딩 = 후보에서 빠짐
        assert_eq!(NameEnc::Cp437.encode("한글"), None);
        assert_eq!(NameEnc::Cp949.encode("ภาษาไทย"), None);
        assert_eq!(NameEnc::Cp437.encode("Ä½"), Some(vec![0x8E, 0xAB]));
    }

    #[test]
    fn 언어별_이름을_판별한다() {
        let ko = [enc(encoding_rs::EUC_KR, "한글문서.txt"), enc(encoding_rs::EUC_KR, "사진/여름휴가.jpg")];
        assert_eq!(detect(ko.iter().map(|v| v.as_slice())), Some(NameEnc::Cp949));
        let ja = [
            enc(encoding_rs::SHIFT_JIS, "日本語のファイル.txt"),
            enc(encoding_rs::SHIFT_JIS, "写真/夏休み.jpg"),
        ];
        assert_eq!(detect(ja.iter().map(|v| v.as_slice())), Some(NameEnc::ShiftJis));
        let zh = [enc(encoding_rs::GBK, "中文文件名称.txt"), enc(encoding_rs::GBK, "照片/暑假旅行.jpg")];
        assert_eq!(detect(zh.iter().map(|v| v.as_slice())), Some(NameEnc::Gbk));
        let tw = [enc(encoding_rs::BIG5, "繁體中文檔案.txt"), enc(encoding_rs::BIG5, "照片/暑假旅行.jpg")];
        assert_eq!(detect(tw.iter().map(|v| v.as_slice())), Some(NameEnc::Big5));
        let utf8 = ["한글.txt".as_bytes(), "日本語.txt".as_bytes()];
        assert_eq!(detect(utf8), Some(NameEnc::Utf8));
        assert_eq!(detect([b"plain.txt".as_slice()]), None);
    }

    #[test]
    fn 다른_나라_pc_에서도_판별한다() {
        let ko = [enc(encoding_rs::EUC_KR, "한글문서.txt"), enc(encoding_rs::EUC_KR, "사진/여름휴가.jpg")];
        let ja = [
            enc(encoding_rs::SHIFT_JIS, "日本語のファイル.txt"),
            enc(encoding_rs::SHIFT_JIS, "写真/夏休み.jpg"),
        ];
        for sys in [NameEnc::Cp437, NameEnc::ShiftJis, NameEnc::Gbk] {
            assert_eq!(detect_with(ko.iter().map(|v| v.as_slice()), sys), Some(NameEnc::Cp949), "{sys:?} PC 의 한국어");
        }
        for sys in [NameEnc::Cp437, NameEnc::Cp949, NameEnc::Gbk] {
            assert_eq!(detect_with(ja.iter().map(|v| v.as_slice()), sys), Some(NameEnc::ShiftJis), "{sys:?} PC 의 일본어");
        }
        // 서유럽 OEM(CP437) 이름 = 라틴 추측 → CP437
        let fr = [vec![b'c', b'a', b'f', 0x82, b'.', b't', b'x', b't'], vec![b'r', 0x82, b's', b'u', b'm', 0x82, b'.', b'd', b'o', b'c']];
        assert_eq!(detect_with(fr.iter().map(|v| v.as_slice()), NameEnc::Cp437), Some(NameEnc::Cp437));
    }

    #[test]
    fn cp437_은_표로_푼다() {
        assert_eq!(NameEnc::Cp437.decode(&[b'c', b'a', b'f', 0x82]), "café");
        assert_eq!(NameEnc::Cp437.decode(&[0x80, 0xFF]), "Ç\u{a0}");
    }

    #[test]
    fn 사용자_선택은_아카이브별이다() {
        let a = std::env::temp_dir().join(format!("zm-names-{}.zip", std::process::id()));
        std::fs::write(&a, b"x").unwrap();
        let s = a.to_string_lossy().to_string();
        assert_eq!(override_for(&s), None);
        set_override(&s, Some(NameEnc::ShiftJis));
        assert_eq!(override_for(&s), Some(NameEnc::ShiftJis));
        assert_eq!(override_for("다른.zip"), None);
        set_override(&s, None);
        assert_eq!(override_for(&s), None);
        let _ = std::fs::remove_file(&a);
    }

    #[test]
    fn 식별자와_코드페이지가_왕복한다() {
        for e in NameEnc::ALL {
            assert_eq!(NameEnc::from_id(e.id()), Some(e));
            assert_eq!(NameEnc::from_codepage(e.codepage()), Some(e));
        }
    }
}
