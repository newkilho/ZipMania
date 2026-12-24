//! 탐색기 통합 CLI 라우팅, ZipMania.exe --<스위치> "<경로>" → 압축/해제/열기 창
//! 실행마다 프로세스 하나, 취합 없음(셸 확장은 선택 전부를 한 명령줄에 실어 보낸다) (D3.19)

use std::collections::HashSet;
use std::path::Path;

use crate::models::{CompressLaunch, ExtractBatchItem, ExtractContext};
use crate::screens::{compress, extract, main as main_screen};

/// argv 가 기능 창 셸 실행인가(참 = 메인 창 숨김), --open 과 일반 실행 = false, --launch = 설정에 따름
pub fn is_function_launch(argv: &[String]) -> bool {
    if let Some(Ok(cmd)) = crate::cmdline::parse(argv) {
        return !matches!(cmd.verb, crate::cmdline::Verb::List | crate::cmdline::Verb::Test);
    }
    match parse(argv) {
        Some((v, paths)) if !paths.is_empty() => !matches!(resolve(v), Verb::Open),
        _ => false,
    }
}

/// 탐색기 메뉴 동작, 스위치 대응은 parse 참조
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    CompressZip,
    Compress,
    ExtractHere,
    ExtractSmart,
    ExtractNewFolder,
    Extract,
    Open,
    Launch,
    CompressEach,
    ExtractEachSmart,
    ExtractEachNewFolder,
}

impl Verb {
    fn from_switch(s: &str) -> Option<Verb> {
        match s {
            "--compress-zip" => Some(Verb::CompressZip),
            "--compress" => Some(Verb::Compress),
            "--extract-here" => Some(Verb::ExtractHere),
            "--extract-smart" => Some(Verb::ExtractSmart),
            "--extract-newfolder" => Some(Verb::ExtractNewFolder),
            "--extract" => Some(Verb::Extract),
            "--open" => Some(Verb::Open),
            "--launch" => Some(Verb::Launch),
            "--compress-each" => Some(Verb::CompressEach),
            "--extract-each-smart" => Some(Verb::ExtractEachSmart),
            "--extract-each-newfolder" => Some(Verb::ExtractEachNewFolder),
            _ => None,
        }
    }
}

/// argv → (동작, 경로들), 스위치 뒤 비-플래그 인자가 경로, 스위치 없는 경로만 = Open, 없으면 None
pub fn parse(argv: &[String]) -> Option<(Verb, Vec<String>)> {
    let mut verb = None;
    let mut paths = Vec::new();
    for a in argv.iter().skip(1) {
        if let Some(v) = Verb::from_switch(a) {
            verb = Some(v);
        } else if !a.starts_with("--") && (verb.is_some() || !a.starts_with('-')) {
            paths.push(a.clone());
        }
    }
    match verb {
        Some(v) => Some((v, paths)),
        None if !paths.is_empty() => Some((Verb::Open, paths)),
        None => None,
    }
}

/// 파일 연결 실행(Launch) → 설정 double_click 의 동작, 나머지는 그대로 (D3.41)
fn resolve(verb: Verb) -> Verb {
    match verb {
        Verb::Launch => launch_verb(&crate::settings::load().double_click),
        v => v,
    }
}

/// 설정 값 → 동작, 모르는 값 = 열기
fn launch_verb(double_click: &str) -> Verb {
    if double_click == "extract" { Verb::ExtractSmart } else { Verb::Open }
}

/// 앱을 시작시킨 argv(1회), 파싱 → 곧바로 창
pub fn handle_startup(argv: Vec<String>) {
    match crate::cmdline::parse(&argv) {
        Some(Ok(cmd)) => {
            crate::cmdline::launch_gui(cmd);
            return;
        }
        Some(Err(e)) => {
            crate::cmdline::gui_error(&e);
            return;
        }
        None => {}
    }
    match parse(&argv) {
        Some((verb, paths)) if !paths.is_empty() => dispatch(resolve(verb), paths),
        // 인자 없는 실행 → 메인 창만
        _ => main_screen::focus_main(),
    }
}

/// (동작, 경로들) → 실제 흐름
fn dispatch(verb: Verb, paths: Vec<String>) {
    match verb {
        Verb::CompressZip => {
            // 즉시 zip: 출력 경로 선계산 → 압축 창 자동 모드(폼 생략)
            let output = zip_output_path(&paths);
            compress::open(
                CompressLaunch { inputs: paths, format: Some("zip".into()), output, auto_start: true, ..Default::default() },
                None,
            );
        }
        Verb::Compress => {
            compress::open(CompressLaunch { inputs: paths, ..Default::default() }, None);
        }
        Verb::CompressEach => {
            // 각각 압축: 원본마다 자기 이름 zip(충돌 회피) → 배치
            let items = crate::fsdir::plan_each_compress(&paths, "zip");
            if items.is_empty() {
                return;
            }
            compress::open(
                CompressLaunch { inputs: paths, format: Some("zip".into()), batch: items, ..Default::default() },
                None,
            );
        }
        Verb::ExtractHere => {
            // 여기에 풀기: 각 아카이브를 자기 부모 폴더에, 다중 = 순차 배치
            let paths = zipmania_archive::volumes::dedupe_sets(&paths);
            if paths.len() > 1 {
                let items =
                    paths.iter().map(|a| ExtractBatchItem { archive: a.clone(), dest: parent_dir(a) }).collect();
                open_extract_batch(items);
            } else if let Some(a) = paths.into_iter().next() {
                let dest = parent_dir(&a);
                open_extract_single(a, Some(dest), true);
            }
        }
        Verb::ExtractNewFolder => {
            // {이름}에 풀기: 단일=<부모>/<이름>, 다중=모두 <부모>/<현재폴더명> 한 폴더에
            let paths = zipmania_archive::volumes::dedupe_sets(&paths);
            if paths.len() > 1 {
                let dest = current_folder_dest(&paths[0]);
                let items = paths.iter().map(|a| ExtractBatchItem { archive: a.clone(), dest: dest.clone() }).collect();
                open_extract_batch(items);
            } else if let Some(a) = paths.into_iter().next() {
                let dest = new_folder_dest(&a);
                open_extract_single(a, Some(dest), true);
            }
        }
        Verb::Extract => {
            if let Some(a) = paths.into_iter().next() {
                open_extract_single(a, None, false);
            }
        }
        Verb::ExtractSmart => {
            // 알아서 풀기: 다중(맥 Finder 열기) = 각자의 자리에 순차 배치
            let paths = zipmania_archive::volumes::dedupe_sets(&paths);
            if paths.len() > 1 {
                let items = paths
                    .iter()
                    .map(|a| ExtractBatchItem { archive: a.clone(), dest: smart_dest(a, archive_root_count(a)) })
                    .collect();
                open_extract_batch(items);
            } else if let Some(a) = paths.into_iter().next() {
                let dest = smart_dest(&a, archive_root_count(&a));
                open_extract_single(a, Some(dest), true);
            }
        }
        Verb::ExtractEachNewFolder | Verb::ExtractEachSmart => {
            let paths = zipmania_archive::volumes::dedupe_sets(&paths);
            let items =
                paths.iter().map(|a| ExtractBatchItem { archive: a.clone(), dest: new_folder_dest(a) }).collect();
            open_extract_batch(items);
        }
        Verb::Open | Verb::Launch => {
            // 경로마다 창 1개, 첫 아카이브는 메인 창, 나머지는 뷰어 창
            let mut first = true;
            for archive in paths {
                main_screen::open_from_shell(archive, first);
                first = false;
            }
        }
    }
}

fn open_extract_single(archive: String, dest: Option<String>, auto: bool) {
    extract::open(ExtractContext { archive, dest, auto_start: auto, ..Default::default() }, None);
}

fn open_extract_batch(items: Vec<ExtractBatchItem>) {
    let Some(first) = items.first() else { return };
    extract::open(
        ExtractContext { archive: first.archive.clone(), auto_start: true, batch: items, ..Default::default() },
        None,
    );
}

/// 알아서 풀기 대상, 최상위 항목 하나 = 아카이브가 있는 폴더, 여럿이거나 모름 = 이름 폴더
fn smart_dest(archive: &str, roots: Option<usize>) -> String {
    match roots {
        Some(1) => parent_dir(archive),
        _ => new_folder_dest(archive),
    }
}

/// 다중 선택 {현재폴더명}에 풀기 대상 = <부모>/<현재 폴더명>
fn current_folder_dest(archive: &str) -> String {
    let parent = parent_dir(archive);
    let folder = parent_folder_name(archive);
    if folder.is_empty() { parent } else { Path::new(&parent).join(folder).to_string_lossy().to_string() }
}

/// 경로가 든 폴더 이름, 없으면 빈 문자열
fn parent_folder_name(p: &str) -> String {
    Path::new(p).parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// 경로의 부모 폴더, 없으면 빈 문자열
fn parent_dir(p: &str) -> String {
    Path::new(p).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default()
}

/// <부모>/<확장자 하나 제거한 이름> (예: backup.tar.gz → backup.tar, 분할 EGG name.vol1.egg → name)
fn new_folder_dest(p: &str) -> String {
    let path = Path::new(p);
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let egg_set = path.file_name().and_then(|s| s.to_str()).and_then(zipmania_archive::volumes::egg_set_base);
    let stem = match egg_set {
        Some(base) => base.to_string(),
        None => path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "extracted".to_string()),
    };
    parent.join(stem).to_string_lossy().to_string()
}

/// 즉시 zip 출력 경로, 단일 = <이름>.zip, 다중 = 공통 부모 폴더명, 충돌 시 이름 (2).zip
fn zip_output_path(inputs: &[String]) -> Option<String> {
    let first = inputs.first()?;
    let p = Path::new(first);
    let parent = p.parent()?.to_path_buf();
    let base = if inputs.len() == 1 {
        crate::fsdir::compress_stem(first)
    } else {
        parent.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "archive".to_string())
    };
    let mut candidate = parent.join(format!("{base}.zip"));
    let mut n = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{base} ({n}).zip"));
        n += 1;
    }
    Some(candidate.to_string_lossy().to_string())
}

/// 아카이브 최상위 항목 수, 첫 경로 조각의 고유 개수, 열기 실패 = None
fn archive_root_count(archive: &str) -> Option<usize> {
    let router = crate::ops::router();
    let entries = router.for_archive(archive).list(archive, crate::ops::session_pw_get(archive).as_deref()).ok()?;
    let mut roots: HashSet<String> = HashSet::new();
    for e in &entries {
        let norm = e.path.replace('\\', "/");
        if let Some(first) = norm.split('/').find(|s| !s.is_empty()) {
            roots.insert(first.to_string());
        }
    }
    Some(roots.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        std::iter::once("zipmania.exe").chain(v.iter().copied()).map(String::from).collect()
    }

    #[test]
    fn 스위치와_경로() {
        let (v, p) = parse(&args(&["--extract-here", r"C:\a.zip", r"C:\b.zip"])).unwrap();
        assert_eq!(v, Verb::ExtractHere);
        assert_eq!(p.len(), 2);
        let (v, p) = parse(&args(&[r"C:\a.zip"])).unwrap();
        assert_eq!((v, p.len()), (Verb::Open, 1));
        assert!(parse(&args(&[])).is_none());
        assert!(is_function_launch(&args(&["--compress", r"C:\x"])));
        assert!(!is_function_launch(&args(&["--open", r"C:\x.zip"])));
        assert!(!is_function_launch(&args(&["--compress"])));
    }

    #[test]
    fn 파일_연결은_설정을_따른다() {
        let (v, p) = parse(&args(&["--launch", r"C:\a.zip"])).unwrap();
        assert_eq!((v, p.len()), (Verb::Launch, 1));
        assert_eq!(launch_verb("extract"), Verb::ExtractSmart);
        assert_eq!(launch_verb("open"), Verb::Open);
        assert_eq!(launch_verb("???"), Verb::Open);
        assert_eq!(launch_verb(&crate::settings::Settings::default().double_click), Verb::Open);
        // 우클릭 [열기]는 설정과 무관
        assert_eq!(resolve(Verb::Open), Verb::Open);
    }

    /// 폴더 11.22 → 11.22.zip, 파일은 확장자 하나 제거
    #[test]
    fn 폴더_이름의_점은_확장자가_아니다() {
        let d = std::env::temp_dir().join(format!("zipmania_cli_stem_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("11.22")).unwrap();
        std::fs::write(d.join("a.b.txt"), b"x").unwrap();
        let out = |n: &str| zip_output_path(&[d.join(n).to_string_lossy().to_string()]);
        let (folder, file) = (out("11.22"), out("a.b.txt"));
        let want = |n: &str| Some(d.join(n).to_string_lossy().to_string());
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(folder, want("11.22.zip"));
        assert_eq!(file, want("a.b.zip"));
    }

    #[test]
    fn 대상_폴더_계산() {
        #[cfg(windows)]
        {
            assert_eq!(new_folder_dest(r"D:\x\backup.tar.gz"), r"D:\x\backup.tar");
            assert_eq!(current_folder_dest(r"D:\x\a.zip"), r"D:\x\x");
            assert_eq!(smart_dest(r"D:\x\a.zip", Some(1)), r"D:\x");
            assert_eq!(smart_dest(r"D:\x\a.zip", Some(2)), r"D:\x\a");
            assert_eq!(smart_dest(r"D:\x\a.zip", None), r"D:\x\a");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(new_folder_dest("/x/backup.tar.gz"), "/x/backup.tar");
            assert_eq!(current_folder_dest("/x/a.zip"), "/x/x");
            assert_eq!(smart_dest("/x/a.zip", Some(1)), "/x");
            assert_eq!(smart_dest("/x/a.zip", Some(2)), "/x/a");
            assert_eq!(smart_dest("/x/a.zip", None), "/x/a");
        }
    }
}
