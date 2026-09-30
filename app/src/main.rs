//! ZipMania 앱 진입, 창은 Win32 + KilhoUI(wnd), 화면은 screens/ (D3.19)
//! 순서: 오류 보고 → /inst /uninst → zm 콘솔 → 단일 인스턴스 → 메인 창(셸 기능 실행이면 숨김) → argv 라우팅 → 메시지 루프

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod amsi;
mod assoc_icon;
mod assoc_picker;
mod cache;
mod cli;
mod cmdline;
mod console;
mod except;
mod file_assoc;
mod filedlg;
mod fsdir;
mod jobs;
mod maintenance;
mod models;
mod msix;
mod ops;
mod paths;
mod progress;
mod screens;
mod settings;
mod shell_reg;
mod shelldrag;
mod sysicon;
mod text;
mod ui;
mod update;
mod wingeom;
mod wnd;

fn main() {
    // --lang xx = 이번 실행만 그 언어, 오류 보고 언어에도 쓰이므로 가장 먼저, 경로로 오인되지 않게 argv 에서 제거 (U7)
    let mut argv: Vec<String> = std::env::args().collect();
    update::take_lang_switch(&mut argv);

    // 패닉, 네이티브 크래시 기록, 되도록 이르게 걸어야 그 뒤의 사고부터 남는다
    except::install();

    // 오류 보고 확인용 접근 위반, 릴리스에도 남긴다, 배포본에서 확인할 수 없으면 확인이 아니다
    if std::env::args().any(|a| a == "--crash-test") {
        unsafe { std::ptr::write_volatile(0x10 as *mut u8, 1u8) };
    }

    // /inst, /uninst 는 창 없이 처리하고 끝낸다
    if let Some(code) = maintenance::run(&argv) {
        std::process::exit(code);
    }
    // zm 경유 콘솔 명령도 같은 자리, 창이 뜨지 않음
    if let Some(code) = cmdline::run(&argv) {
        std::process::exit(code);
    }

    wnd::init_process();

    // 셸에서 기능 창(압축/풀기)만 띄우려는 실행이면 메인 창을 숨긴 채 둔다
    let cli_mode = cli::is_function_launch(&argv);
    let main_hwnd = screens::main::open_main(!cli_mode);
    // 실행마다 프로세스 하나, argv 는 곧바로 창으로(다른 인스턴스에 넘기지 않음) (D3.19)
    cli::handle_startup(argv);
    // 업데이트 확인(앱 시작마다 1회), 백그라운드 스레드
    update::spawn(Some(main_hwnd.0 as isize));
    // 셸 확장 등록 상태를 설정과 동기화(exe, DLL 경로 변경, 포터블 이동 대응), 설정을 읽지 못했으면 건드리지 않는다
    {
        let (s, trusted) = settings::load_checked();
        if trusted {
            shell_reg::sync_all(s.shell_integration, &paths::install_root(), &paths::shellext_dll_path(), false);
            let _ = file_assoc::sync(&s.file_assoc, &update::language());
        }
    }

    wnd::run();

    // 워커를 끊고 나가지 않는다, 신원 스냅샷과 취소는 한 호출(begin_shutdown), 5초 뒤엔 그냥 종료
    let running = jobs::JOBS.begin_shutdown();
    if !jobs::JOBS.wait_retired(std::time::Duration::from_secs(5)) {
        note_shutdown_timeout(&running, &zipmania_archive::outfile::live_temp_paths());
    }
    cache::cleanup();
}

/// 종료 대기 초과를 설정 파일 옆 ZipMania-종료기록.log 에 기록
/// 작업 종류, 세션, 대상 경로 + 살아 있는 임시 파일 경로, 그 목록으로 아무것도 지우지 않는다(D3.5)
fn note_shutdown_timeout(running: &[(String, jobs::JobInfo)], live: &[std::path::PathBuf]) {
    use std::fmt::Write as _;
    use std::io::Write as _;
    let Ok(settings) = settings::settings_path_headless() else {
        eprintln!("종료 기록: 설정 경로를 알 수 없어 남기지 못했습니다.");
        return;
    };
    let Some(dir) = settings.parent() else { return };

    // 메모장에서도 줄이 맞도록 CRLF 기록
    const NL: &str = "\r\n";
    let mut line = String::new();
    let _ = write!(line, "종료할 때 작업이 5초 안에 물러나지 않았습니다.{NL}");
    if running.is_empty() {
        let _ = write!(line, "  (진행 중이던 작업 정보를 얻지 못했습니다.){NL}");
    } else {
        let _ = write!(line, "  진행 중이던 작업:{NL}");
        for (id, info) in running {
            let _ = write!(line, "  - {id} ({}, 창 {}) 대상: {}{NL}", info.kind, info.owner, info.target);
        }
    }
    if live.is_empty() {
        let _ = write!(line, "  남은 `.zmtmp-` 임시 파일: 없음{NL}");
    } else {
        let _ = write!(line, "  남은 `.zmtmp-` 임시 파일(직접 지우셔도 됩니다):{NL}");
        for p in live {
            let _ = write!(line, "  - {}{NL}", p.display());
        }
    }

    let path = dir.join("ZipMania-종료기록.log");
    let wrote = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(e) = wrote {
        eprintln!("종료 기록을 남기지 못했습니다({}): {e}", path.display());
    }
}
