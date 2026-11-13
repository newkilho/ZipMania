//! 해제 산출물의 원본 수정 시각, 파일 = StagedFile::set_mtime, 폴더 = DirTimes (D3.24)
//! 형식별 시각 → SystemTime 변환, 백엔드 공용

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use time::{Date, Month, PrimitiveDateTime, Time};

/// FILETIME(100ns, 1601 기점) → SystemTime, 0 이하 = None
pub fn from_filetime(ft: i64) -> Option<SystemTime> {
    if ft <= 0 {
        return None;
    }
    let rel = ft - crate::times::FILETIME_EPOCH_DELTA;
    if rel >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_nanos(rel as u64 * 100))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_nanos(rel.unsigned_abs() * 100))
    }
}

/// Unix epoch 초 → SystemTime, 0 = None(기록 없음)
pub fn from_unix(sec: i64) -> Option<SystemTime> {
    if sec == 0 {
        return None;
    }
    if sec > 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(sec as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(sec.unsigned_abs()))
    }
}

/// 로컬 벽시계(DOS 시각) → SystemTime, 프로세스 시간대 기준, 잘못된 날짜 = None
pub fn from_local(year: i32, month: u8, day: u8, hour: u8, min: u8, sec: u8) -> Option<SystemTime> {
    let date = Date::from_calendar_date(year, Month::try_from(month).ok()?, day).ok()?;
    let time = Time::from_hms(hour, min, sec).ok()?;
    let t = PrimitiveDateTime::new(date, time).assume_offset(crate::times::local_offset());
    Some(SystemTime::from(t))
}

/// DOS 날짜/시각 16비트 쌍 → SystemTime, 0 = None
pub fn from_dos(date: u16, time: u16) -> Option<SystemTime> {
    if date == 0 {
        return None;
    }
    from_local(
        1980 + i32::from(date >> 9),
        ((date >> 5) & 0x0F) as u8,
        (date & 0x1F) as u8,
        (time >> 11) as u8,
        ((time >> 5) & 0x3F) as u8,
        ((time & 0x1F) * 2) as u8,
    )
}

/// 폴더 수정 시각 모음, 파일을 다 쓴 뒤 apply (파일 기록이 폴더 시각을 바꾸므로)
#[derive(Default)]
pub struct DirTimes(Vec<(PathBuf, SystemTime)>);

impl DirTimes {
    pub fn push(&mut self, dir: &Path, t: Option<SystemTime>) {
        if let Some(t) = t {
            self.0.push((dir.to_path_buf(), t));
        }
    }

    /// 깊은 폴더부터 설정, 실패 무시
    pub fn apply(mut self) {
        self.0.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (p, t) in self.0 {
            if let Ok(f) = open_dir(&p) {
                let _ = f.set_modified(t);
            }
        }
    }
}

#[cfg(windows)]
fn open_dir(p: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)
}

#[cfg(not(windows))]
fn open_dir(p: &Path) -> std::io::Result<File> {
    File::open(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_과_unix_가_같은_순간이다() {
        let unix: i64 = 1_784_872_957;
        let ft = (unix + 11_644_473_600) * 10_000_000;
        assert_eq!(from_filetime(ft), from_unix(unix));
        assert_eq!(from_filetime(0), None);
        assert_eq!(from_unix(0), None);
    }

    #[test]
    fn dos_시각은_로컬_벽시계다() {
        // 2024-03-05 13:45:30 로컬
        let date = ((2024 - 1980) << 9) | (3 << 5) | 5;
        let time = (13 << 11) | (45 << 5) | 15;
        let t = from_dos(date, time).unwrap();
        let odt = time::OffsetDateTime::from(t).to_offset(crate::times::local_offset());
        assert_eq!(
            (odt.year(), odt.month() as u8, odt.day(), odt.hour(), odt.minute(), odt.second()),
            (2024, 3, 5, 13, 45, 30)
        );
        assert_eq!(from_dos(0, 0), None);
        assert_eq!(from_local(2024, 2, 30, 0, 0, 0), None);
    }

    #[test]
    fn 폴더_시각은_파일보다_나중에_깊은_순으로() {
        let base = std::env::temp_dir().join(format!("zm-stamp-{}", std::process::id()));
        let inner = base.join("a").join("b");
        std::fs::create_dir_all(&inner).unwrap();
        let t_outer = from_unix(1_000_000_000).unwrap();
        let t_inner = from_unix(1_100_000_000).unwrap();
        let mut d = DirTimes::default();
        d.push(&base.join("a"), Some(t_outer));
        d.push(&inner, Some(t_inner));
        d.apply();
        let m = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(m(&inner), t_inner);
        // 안쪽 설정이 바깥 폴더 시각을 바꾸지 않음
        assert_eq!(m(&base.join("a")), t_outer);
        let _ = std::fs::remove_dir_all(&base);
    }
}
