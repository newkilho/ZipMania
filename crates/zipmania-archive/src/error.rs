//! 오류 타입, ZipManiaError = UI 직렬화용(기계용 code + 한국어 message) (D6.5)

use serde::Serialize;

/// UI 반환용 직렬화 오류, code = 프런트 분기용, message = 그대로 노출
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipManiaError {
    pub code: String,
    pub message: String,
}

impl ZipManiaError {
    /// 코드 + 메시지 → 오류 생성
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        ZipManiaError {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

// 자주 쓰는 분류 결과

fn wrong_password() -> ZipManiaError {
    ZipManiaError::new("wrong_password", "암호가 올바르지 않습니다.")
}
fn password_required() -> ZipManiaError {
    ZipManiaError::new("password_required", "이 아카이브는 암호가 필요합니다.")
}
fn unsupported() -> ZipManiaError {
    ZipManiaError::new(
        "unsupported",
        "지원하지 않는 형식이거나 아카이브 파일이 아닙니다.",
    )
}

/// 열기 실패 분류
/// crypto_requested(헤더암호) → 암호 유무로 wrong_password, password_required, 아니면 미지원
pub fn classify_open_failure(
    crypto_requested: bool,
    password_provided: bool,
) -> ZipManiaError {
    if crypto_requested {
        if password_provided {
            wrong_password()
        } else {
            password_required()
        }
    } else {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 헤더암호_무암호_open실패면_password_required() {
        // crypto 요청됨(헤더암호) + 암호 미제공
        let e = classify_open_failure(true, false);
        assert_eq!(e.code, "password_required");
    }

    #[test]
    fn 헤더암호_틀린암호_open실패면_wrong_password() {
        let e = classify_open_failure(true, true);
        assert_eq!(e.code, "wrong_password");
    }

    #[test]
    fn 암호요청없는_open실패는_unsupported() {
        let e = classify_open_failure(false, false);
        assert_eq!(e.code, "unsupported");
    }
}
