# 1.2.2.0 업데이트 계획

상태: **승인 대기** (2026-12-19 작성). 승인 뒤 1단계부터 차례로, 단계가 끝나면 [x]. 코드 수정이 모두 끝나면 이 파일은 지운다.

## 결정 (승인 때 바꿀 수 있음)

- 낮은 우선순위 기본값 = 끔, 설정 값 하나(`low_priority`)를 환경설정과 압축 창이 같이 쓴다
- 적용 범위 = 압축, 해제, 검사, 편집 등 창에서 하는 작업 전부. 콘솔(zm)은 제외
- Windows 만. 맥은 한번 낮춘 nice 값을 일반 권한으로 되돌릴 수 없어 이번 판에서 제외(화면에도 안 보임)
- CBZ 는 파일 연결에서만 뺀다. 열기(READ_EXTS), 우클릭 메뉴, README 의 지원 형식은 그대로

## 1단계. 버전

- [ ] `app/Cargo.toml` 1.2.1 → 1.2.2, `Cargo.lock` (1.2.1 은 나간 판: `D:\Log\ZipMania-1.2.1.pdb` 있음)
- [ ] `History.txt` 에 1.2.2.0 블록, 「다음 판」에 있던 압축 모듈 항목(월드뷰용 extract_entry_from_file_to_file)을 그 안으로
- 7-Zip 새 버전: 최신 26.06 = 지금 윈도우 시험용과 같음, 올릴 것 없음(맥 7zz 는 26.02, 시험 대조용이라 그대로)

## 2단계. 오류 보고 317915 (RefCell already borrowed)

원인: `screens\main.rs` 의 `render_tree`/`render_rows` 가 상태를 `borrow_mut` 한 채 `icon_name` → `sysicon::shell_icon` → `SHGetFileInfoW` 를 부른다. 셸이 COM 호출을 기다리며 메시지를 돌리고, 그 틈에 온 `WM_ACTIVATE` 가 `Handler::activate`(642줄)에서 같은 상태를 다시 빌려 패닉.
확인 = 패닉 자리, `WM_ACTIVATE` 가 combase/thumbcache 안에서 온 것. 추정 = 빌림을 든 쪽(스택이 thumbcache 에서 잘림), 트리와 표 중 어느 쪽인지는 모름.
같은 구조: `Handler::sized`(627줄), `screens\compress.rs` 의 `render_rows`.

- [ ] `sysicon.rs` 의 셸 호출(`shell_icon`, `display_name`)을 자기 COM(STA)을 가진 별도 스레드에서 하고, 부른 쪽은 메시지를 돌리지 않고 결과를 기다린다. 부르는 화면 전부가 한 자리에서 고쳐지고, 그리는 중 재진입도 없어진다
- [ ] 시험: 이 스레드로 창에 메시지를 보내 둔 상태에서 `icon_png` 를 불러도 그 안에서 창 처리 함수가 돌지 않는다. 수정 전 코드에서 실패하는지도 본다(안 되면 재현 못 함으로 기록)
- 대안(안 씀): 화면마다 빌림을 놓고 아이콘을 먼저 얻기. 자리가 여럿이고 새 화면에서 또 빠뜨린다

## 3단계. CBZ 파일 연결 제거

- [ ] `file_assoc.rs` `DEFAULT_ASSOC_EXTS` 에서 cbz 제거(환경설정 목록과 안내줄은 이 상수를 읽어 따라온다)
- [ ] `file_assoc::sync` 가 목록 밖 확장자를 거른다. 지금은 `ZipMania.toml` 에 남은 cbz 를 그대로 다시 등록하므로, 상수만 빼면 기존 사용자에게는 연결이 남는다. 거르면 앱 시작이나 업데이트 설치 때 해제되고 원래 프로그램으로 돌아간다
- [ ] `ZipMania.iss`: HKLM 의 cbz 줄(ProgID 3줄, SupportedTypes, Capabilities)을 빼고, 1.2.1 이하가 쓴 키와 값은 설치 때 지운다
- [ ] `app/macos/Info.plist`: cbz 를 Default → Alternate(다음으로 열기에는 남음)
- [ ] 시험: 설정에 cbz 가 남아 있어도 등록 대상에서 빠진다, `.iss` 에 cbz 등록이 없다

## 4단계. 낮은 우선순위

방식: 작업이 도는 동안만 프로세스 우선순위를 「보통 미만」(BELOW_NORMAL)으로, 끝나면 원래 값으로. 프로세스 단위라 엔진 안 C 스레드까지 전부 적용되고 압축 모듈과 KPack 은 고치지 않는다.

- [ ] `settings.rs` `low_priority: bool`(기본 false)
- [ ] 새 `app/src/priority.rs`: 도는 작업 수를 세는 가드, 첫 작업에서 낮추고 마지막에서 원래 값 복원, 설정을 바꾸면 도는 중에도 바로 적용. 패닉해도 `Drop` 으로 복원
- [ ] `ops.rs`: 해제, 끌어 놓기 해제, 압축, 압축 후 검사, 테스트, 바이러스 검사, 편집에 가드. 결과를 알리기 전에 놓는다(완료 뒤 여는 폴더나 앱이 낮은 우선순위를 물려받지 않게)
- [ ] 환경설정 [압축] 페이지에 체크 하나
- [ ] 압축 창 두 곳: 설정 폼, 진행 화면(우클릭 즉시 압축은 폼 없이 진행 화면만 뜨므로, 느려졌을 때 그 자리에서 켜고 끈다)
- [ ] 문구 1개 × 23개 언어(한국어 「낮은 우선순위로 작업」) + `gen-strings`
- [ ] 시험: 작업 둘이 겹쳐도 마지막에만 복원, 원래 값이 보통이 아니어도 그 값으로 복원, 패닉 후 복원

## 5단계. KilhoUI 새 엔진 링크 (해야할일에서 옮김)

- [ ] KilhoUI 0bae40a, 8739ba1: 작업 스피너 같은 반복 애니메이션을 OS 합성기가 돌려 앱의 CPU 그리기가 줄어든다. 앱 코드는 할 일 없음
- [ ] 빌드 전에 `build\Release\kilhoui_static.lib`(12-18 04:16)가 8739ba1(커밋 04:19) 소스로 만든 것인지 소스 시각으로 확인

## 6단계. 확인과 마무리

- [ ] 데스크톱에서 시험: `zipmania-archive`, `zipmania-i18n`, `zipmania`
- [ ] 디버그 exe 로 화면: 환경설정, 압축 창 폼과 진행 화면, `--lang ko` 와 `--lang ar`, 작업 중 우선순위가 바뀌고 돌아오는지
- [ ] 릴리스 빌드(`Build.bat`, 데스크톱) → 멈추고 서명 요청
- [ ] 문서: `History.txt`, `DESIGN.md`(우선순위, 아이콘 스레드, cbz), `CLAUDE.md`(새 규칙)
- [ ] 수정 전후 커밋(푸시 안 함), 이 파일 삭제
- 셸 확장 DLL, zm.exe 는 바뀌지 않는다
