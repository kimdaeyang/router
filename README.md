# VoiceTalk Router (`voicetalk-router`)

PC 카카오톡 보이스톡을 VB-Cable A/B에 고정하고, 같은 통화를 **작가용 USB 헤드셋**과 **방송 믹서에 연결된 Scarlett 2i2** 사이에서 전환하는 Windows 전용 Rust 데스크톱 애플리케이션입니다. Scarlett 한 대에서 작가와 믹서의 채널을 나눠 쓰는 기존 설정도 지원합니다.

## USB 헤드셋과 방송 믹서 설정

1. Windows 기본 재생 장치에는 평소 사용하는 USB 스피커를 지정합니다.
2. Router의 톱니바퀴 설정에서 **작가용 USB 헤드셋 사용**을 켜고 USB 헤드셋의 마이크와 재생 장치를 각각 선택합니다.
3. **방송 믹서**에서 Scarlett 2i2의 입력·출력 장치를 각각 선택합니다. **채널 매핑**에서 **믹서 N-1 입력**은 믹서의 N-1이 들어오는 단자에, **믹서로 출력**은 출연자 음성을 믹서로 보내는 단자에 맞춥니다.
4. Router 설정의 **카카오톡** 행에서 **입력**은 `CABLE-A Output`, **출력**은 `CABLE-B Input`을 선택하고 **적용 및 저장**을 누릅니다. 카카오톡 앱의 스피커는 `CABLE-A Input`, 마이크는 `CABLE-B Output`에 고정합니다.
5. 작가 헤드셋으로 통화를 시작한 다음 **방송 준비**로 믹서에 넘기고, **방송 종료**로 작가 헤드셋에 돌려보냅니다.

## 주요 기능
- **원버튼 전환 UI (`eframe/egui`)**: `방송 준비` ↔ `방송 종료` 단일 토글 버튼 + 톱니바퀴(⚙) 설정창(오디오카드·In/Out 채널·가상 장치 선택)
- **Windows WASAPI 실시간 엔진 (`crates/audio-engine`)**:
  - Event-driven WASAPI + MMCSS(`Pro Audio`) 스레드 우선순위
  - 실시간 오디오 루프 내 무할당·무락·무로깅(Lock-free `rtrb` SPSC 링버퍼 & 원자 텔레메트리)
  - 10~30ms 샘플 단위 램프(Break-before-make / Crossfade)로 전환 시 팝/클릭 노이즈 및 채널 누설 차단
  - Scarlett, USB 헤드셋, 가상 케이블 간 클럭 드리프트 보정(Adaptive PI Resampler)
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

## 문서
- [가상 오디오 드라이버 설치 및 설정 매뉴얼](docs/virtual-driver-manual.md) — 무료 `VB-Cable` + `Hi-Fi Cable` 설치, 48000 Hz 통일, 카카오톡/라우터 연결 방법
- [방송 전 리허설 체크리스트](docs/rehearsal-checklist.md) — 장치 연결과 통화 전환 점검
