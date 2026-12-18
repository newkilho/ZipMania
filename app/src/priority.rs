//! 낮은 우선순위로 작업(설정 low_priority), 작업이 도는 동안만 프로세스 우선순위 = 보통 미만, 끝나면 원래 값 (D3.40)
//! 프로세스 단위 = 엔진의 C 스레드까지 적용, Windows 만, 콘솔(zm) 제외

use std::sync::{Mutex, MutexGuard};

/// 도는 작업 수, 켜짐, 낮추기 전 값(None = 낮추지 않은 상태)
struct Core {
    jobs: usize,
    on: bool,
    saved: Option<u32>,
}

static CORE: Mutex<Core> = Mutex::new(Core { jobs: 0, on: false, saved: None });

impl Core {
    /// 지금 상태에 맞는 우선순위로, get/set = 프로세스 우선순위 읽기/쓰기
    fn apply(&mut self, get: impl Fn() -> u32, set: impl Fn(u32)) {
        let want = self.on && self.jobs > 0;
        match self.saved {
            None if want => {
                let now = get();
                // 이미 낮게 실행된 프로세스(start /low)는 그대로
                if !sys::is_low(now) {
                    self.saved = Some(now);
                    set(sys::LOW);
                }
            }
            Some(old) if !want => {
                self.saved = None;
                set(old);
            }
            _ => {}
        }
    }
}

fn core() -> MutexGuard<'static, Core> {
    CORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 작업 하나, 사라질 때 복원, 결과를 알리기 전에 놓을 것(완료 뒤 여는 앱이 낮은 값을 물려받음)
pub struct Guard(());

/// 작업 시작, 설정은 이때 파일에서
pub fn begin() -> Guard {
    let on = crate::settings::load().low_priority;
    let mut c = core();
    c.jobs += 1;
    c.on = on;
    c.apply(sys::get, sys::set);
    Guard(())
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut c = core();
        c.jobs -= 1;
        c.apply(sys::get, sys::set);
    }
}

/// 설정 변경, 도는 작업에 바로 적용
pub fn set_enabled(on: bool) {
    let mut c = core();
    c.on = on;
    c.apply(sys::get, sys::set);
}

#[cfg(windows)]
mod sys {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetPriorityClass, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
        PROCESS_CREATION_FLAGS,
    };

    pub const LOW: u32 = BELOW_NORMAL_PRIORITY_CLASS.0;

    /// 0 = 읽기 실패, 건드리지 않음
    pub fn is_low(class: u32) -> bool {
        class == 0 || class == LOW || class == IDLE_PRIORITY_CLASS.0
    }

    pub fn get() -> u32 {
        unsafe { GetPriorityClass(GetCurrentProcess()) }
    }

    pub fn set(class: u32) {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_CREATION_FLAGS(class)) };
    }
}

/// 비-Windows 스텁, 낮춘 nice 값은 일반 권한으로 복원 불가
#[cfg(not(windows))]
mod sys {
    pub const LOW: u32 = 0;

    pub fn is_low(_class: u32) -> bool {
        true
    }

    pub fn get() -> u32 {
        0
    }

    pub fn set(_class: u32) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::{sys, Core};
    use std::cell::Cell;

    const NORMAL: u32 = 0x20;
    const HIGH: u32 = 0x80;

    fn run(class: &Cell<u32>, c: &mut Core) {
        c.apply(|| class.get(), |v| class.set(v));
    }

    #[test]
    fn 겹친_작업은_마지막에만_복원한다() {
        let class = Cell::new(HIGH);
        let mut c = Core { jobs: 1, on: true, saved: None };
        run(&class, &mut c);
        assert_eq!(class.get(), sys::LOW);
        c.jobs = 2;
        run(&class, &mut c);
        c.jobs = 1;
        run(&class, &mut c);
        assert_eq!(class.get(), sys::LOW, "작업이 남았는데 복원했다");
        c.jobs = 0;
        run(&class, &mut c);
        assert_eq!(class.get(), HIGH, "원래 값이 아닌 것으로 복원했다");
    }

    #[test]
    fn 도는_중에_켜고_끈다() {
        let class = Cell::new(NORMAL);
        let mut c = Core { jobs: 1, on: false, saved: None };
        run(&class, &mut c);
        assert_eq!(class.get(), NORMAL, "꺼져 있는데 낮췄다");
        c.on = true;
        run(&class, &mut c);
        assert_eq!(class.get(), sys::LOW);
        c.on = false;
        run(&class, &mut c);
        assert_eq!(class.get(), NORMAL);
        // 작업이 없으면 켜도 그대로
        c.jobs = 0;
        c.on = true;
        run(&class, &mut c);
        assert_eq!(class.get(), NORMAL);
    }

    #[test]
    fn 이미_낮은_프로세스는_건드리지_않는다() {
        let class = Cell::new(0x40);
        let mut c = Core { jobs: 1, on: true, saved: None };
        run(&class, &mut c);
        assert_eq!(class.get(), 0x40);
        c.jobs = 0;
        run(&class, &mut c);
        assert_eq!(class.get(), 0x40);
    }

    /// 실제 프로세스 값, 패닉으로 빠져나가도 복원
    #[test]
    fn 패닉해도_복원한다() {
        let before = sys::get();
        let r = std::panic::catch_unwind(|| {
            let _g = super::begin();
            super::set_enabled(true);
            assert_eq!(sys::get(), sys::LOW, "낮아지지 않았다");
            panic!("시험");
        });
        assert!(r.is_err());
        super::set_enabled(false);
        assert_eq!(sys::get(), before);
    }
}
