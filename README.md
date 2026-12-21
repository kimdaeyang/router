# VoiceTalk Router (`voicetalk-router`)

PC 카카오톡 보이스톡을 가상 오디오 장치(VB-Cable A + B)에 고정하고, **Focusrite Scarlett 2i2 (2-In / 2-Out 모노 분리 매핑)**의 작가 채널(Ch 1)과 방송 믹서 AUX N-1 채널(Ch 2) 사이를 버튼 한 번으로 무노이즈 전환하는 Windows 전용 Rust 데스크톱 애플리케이션입니다.

## 주요 기능
- **원버튼 전환 UI (`eframe/egui`)**: `방송 준비` ↔ `방송 종료` 단일 토글 버튼 + 톱니바퀴(⚙) 설정창(오디오카드·In/Out 채널·가상 장치 선택)
- **Windows WASAPI 4-스트림 실시간 엔진 (`crates/audio-engine`)**:
  - Event-driven WASAPI + MMCSS(`Pro Audio`) 스레드 우선순위
  - 실시간 오디오 루프 내 무할당·무락·무로깅(Lock-free `rtrb` SPSC 링버퍼 & 원자 텔레메트리)
  - 10~30ms 샘플 단위 램프(Break-before-make / Crossfade)로 전환 시 팝/클릭 노이즈 및 채널 누설 차단
  - Scarlett 2i2 하드웨어 클럭 ↔ 가상 케이블 OS 클럭 간 드리프트 보정(Adaptive PI Resampler)
  - `IMMNotificationClient` 기반 USB 핫플러그 감지 및 자동/수동 재연결

## 빌드 및 실행
```powershell
# 실행
cargo run -p voicetalk-router

# 테스트 및 정적 분석
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# 릴리즈 단일 바이너리 빌드
cargo build --release -p voicetalk-router
```

## 방송 전 체크리스트
물리 배선(Scarlett 2i2 `Direct Monitor OFF`, 48V 팬텀파워 주의), Windows 48kHz 통일 및 통신 덕킹 해제, VB-Cable A/B 설정 절차는 [`docs/rehearsal-checklist.md`](docs/rehearsal-checklist.md)를 참고하세요.
