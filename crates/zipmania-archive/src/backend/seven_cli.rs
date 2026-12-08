//! 시험 대조용 7z.exe(맥 7zz) 명령 백엔드 — 목록, 해제, 만들기, 검사, 배포에 없음 (D3.37)

use super::*;
use crate::formats::{CompressFormat, OverwriteMode};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// 명령줄 7-Zip 실행 파일 이름
pub(crate) const EXE_FILE: &str = if cfg!(windows) { "7z.exe" } else { "7zz" };

/// app/binaries 의 7-Zip 실행 파일
pub(crate) fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/binaries").join(EXE_FILE)
}

/// 대조용 백엔드
pub(crate) struct SevenCli;

pub(crate) fn sz() -> SevenCli {
    SevenCli
}

fn run(args: Vec<OsString>) -> Output {
    Command::new(exe()).args(args).stdin(Stdio::null()).output().expect("7-Zip 실행 파일")
}

fn pw_arg(pw: Option<&str>) -> OsString {
    // 암호 없음 = 빈 암호(입력 대기 방지)
    format!("-p{}", pw.unwrap_or("")).into()
}

/// dmg = 겉 형식만(주 파티션 자동 열기 끔)
fn only_outer(archive: &str) -> Option<OsString> {
    (crate::formats::ext_of(archive) == "dmg").then(|| "-tdmg".into())
}

fn fail(o: &Output) -> ZipManiaError {
    let msg = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let code = if msg.contains("Wrong password") { "wrong_password" } else { "corrupt" };
    ZipManiaError::new(code, msg)
}

/// l -slt 출력 → 항목, 이름 없는 단일 스트림 = 아카이브 이름에서 유도
fn parse_slt(out: &str, archive: &str) -> Vec<ArchiveEntry> {
    let body = out.split_once("\n----------").map_or("", |x| x.1);
    let mut v = Vec::new();
    for block in body.replace("\r\n", "\n").split("\n\n") {
        let kv: HashMap<&str, &str> = block.lines().filter_map(|l| l.split_once(" = ")).collect();
        if kv.is_empty() {
            continue;
        }
        let path = kv.get("Path").map_or_else(|| crate::formats::derived_entry_name(archive), |p| p.to_string());
        let is_dir = kv.get("Folder") == Some(&"+") || kv.get("Attributes").is_some_and(|a| a.starts_with('D'));
        let num = |k: &str| kv.get(k).and_then(|x| x.parse().ok()).unwrap_or(0);
        v.push(ArchiveEntry {
            path,
            size: num("Size"),
            packed_size: num("Packed Size"),
            modified: kv.get("Modified").map(|m| m.chars().take(19).collect()).unwrap_or_default(),
            is_dir,
            crc: kv.get("CRC").filter(|c| !c.is_empty()).map(|c| c.to_string()),
        });
    }
    v
}

impl ArchiveBackend for SevenCli {
    fn id(&self) -> &'static str {
        "7z-cli"
    }

    fn read_exts(&self) -> &'static [&'static str] {
        &[]
    }

    fn write_exts(&self) -> &'static [&'static str] {
        &[]
    }

    fn list(&self, archive: &str, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ZipManiaError> {
        let mut a: Vec<OsString> = vec!["l".into(), "-slt".into(), "-sccUTF-8".into(), pw_arg(password)];
        a.extend(only_outer(archive));
        a.push(archive.into());
        let o = run(a);
        if !o.status.success() {
            return Err(fail(&o));
        }
        Ok(parse_slt(&String::from_utf8_lossy(&o.stdout), archive))
    }

    fn extract(&self, opts: &ExtractOptions, _p: &mut ProgressFn<'_>, _c: Arc<AtomicBool>) -> ExtractResult {
        let mut a: Vec<OsString> = vec![
            if opts.keep_paths { "x" } else { "e" }.into(),
            pw_arg(opts.password.as_deref()),
            format!("-o{}", opts.dest).into(),
            match opts.overwrite {
                OverwriteMode::Overwrite => "-aoa",
                OverwriteMode::Skip => "-aos",
                OverwriteMode::Rename => "-aou",
            }
            .into(),
        ];
        a.extend(only_outer(&opts.archive));
        a.push(opts.archive.clone().into());
        a.extend(opts.selected.iter().map(OsString::from));
        let o = run(a);
        if o.status.success() { ExtractResult::finish(Vec::new()) } else { ExtractResult::Failed(fail(&o)) }
    }

    fn create(&self, opts: &CreateOptions, _p: &mut ProgressFn<'_>, _c: Arc<AtomicBool>) -> CreateResult {
        let ty = match opts.format {
            CompressFormat::Zip => "-tzip",
            CompressFormat::Tar => "-ttar",
            CompressFormat::SevenZip => "-t7z",
        };
        let mut a: Vec<OsString> = vec!["a".into(), "-y".into(), ty.into()];
        if opts.format.has_level() {
            a.push(format!("-mx{}", opts.level).into());
        }
        if let Some(pw) = &opts.password {
            a.push(format!("-p{pw}").into());
            if opts.encrypt_names {
                a.push("-mhe=on".into());
            }
        }
        if let Some(v) = opts.volume {
            a.push(format!("-v{v}b").into());
        }
        if let Some(t) = opts.threads {
            a.push(format!("-mmt={t}").into());
        }
        a.push(opts.output.clone().into());
        a.extend(opts.inputs.iter().map(OsString::from));
        let o = run(a);
        if o.status.success() { CreateResult::finish(Vec::new()) } else { CreateResult::Failed(fail(&o)) }
    }

    fn test(&self, archive: &str, password: Option<&str>) -> Result<(), ZipManiaError> {
        let o = run(vec!["t".into(), pw_arg(password), archive.into()]);
        if o.status.success() { Ok(()) } else { Err(fail(&o)) }
    }

    /// 전체 검사 통과 = 목록 항목 전부 ok
    fn test_report(&self, archive: &str, password: Option<&str>, _p: &mut ProgressFn<'_>, _c: Arc<AtomicBool>) -> Result<Vec<TestEntry>, ZipManiaError> {
        self.test(archive, password)?;
        let crc = |e: &ArchiveEntry| e.crc.as_deref().and_then(|c| u32::from_str_radix(c, 16).ok());
        Ok(self
            .list(archive, password)?
            .iter()
            .map(|e| TestEntry { path: e.path.clone(), is_dir: e.is_dir, expected_crc: crc(e), actual_crc: crc(e), ok: true })
            .collect())
    }

    fn read_entry_to_memory(&self, archive: &str, inner_path: &str, password: Option<&str>) -> Result<Vec<u8>, ZipManiaError> {
        let o = run(vec!["e".into(), "-so".into(), pw_arg(password), archive.into(), inner_path.into()]);
        if o.status.success() { Ok(o.stdout) } else { Err(fail(&o)) }
    }
}
