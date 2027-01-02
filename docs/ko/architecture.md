---
title: 아키텍처
layout: default
parent: 홈
nav_order: 4
---

# 아키텍처
{: .no_toc }

## 목차
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 개요 {#overview}

BlueCaster는 Windows에서 고음질 Bluetooth 코덱을 쓸 수 있게 해 줍니다. 기본적으로 Windows에 포함된 WinUSB 드라이버를 사용하므로 커널 드라이버를 따로 설치할 필요가 없습니다.

- **코덱**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ, SBC, 그리고 LE Audio를 통한 LC3.
- **Windows 자체 Bluetooth 스택**: A2DP에서 SBC, 기본 aptX, AAC(Windows 11만)만 지원합니다. 나머지는 BlueCaster가 추가합니다.
- **전송 계층**: 기본값은 **BTstack + WinUSB**. 이때 BlueCaster의 모든 코드는 사용자 모드에서 실행되므로 드라이버 서명이 필요 없습니다.
  - 어댑터용 BlueCaster 자체 커널 드라이버를 개발자 모드의 실험적 옵션으로 개발하고 있습니다. 이 드라이버는 WinUSB를 대체합니다. 자세한 내용은 [개발자 노트](../driver-method-dev)를 참고하세요.
- **언어**: BlueCaster는 2.0부터 Rust로 작성되어 있습니다.
  - 대체할 수 없는 C 라이브러리(BTstack과 코덱 인코더)는 소스에서 컴파일해 작은 FFI 크레이트로 호출합니다.
  - SBC 인코더를 포함한 나머지는 모두 Rust입니다.

## 프로세스 {#processes}

BlueCaster는 최대 세 개의 프로그램으로 실행됩니다.

| 프로그램 | 실행 시점 | 역할 |
|:---------|:----------|:-----|
| `bluecaster-core.exe` | BlueCaster가 실행 중인 동안 (창, 시작 메뉴 또는 **Windows 시작 시 실행**으로 시작) | Bluetooth, 오디오 캡처와 인코딩, 프로필과 설정, 트레이 아이콘과 그 메뉴, IPC 서버. `--cli`를 지정하면 같은 코어를 콘솔에서 실행 |
| `bluecaster.exe` | 창이 열려 있는 동안만 (마지막 창을 닫고 3분 후 종료) | 기본 창과 트레이 플라이아웃 (Rust, GPUI). 자체 상태를 갖지 않음 |
| `bluecaster-driver.exe` | 드라이버 변경이나 키 가져오기 때 잠깐, 관리자 권한(UAC)으로 | 어댑터에 WinUSB(또는 실험적인 BlueCaster 자체 드라이버)를 할당하거나, 이전 드라이버를 복원하거나, Windows의 Bluetooth가 어댑터용으로 저장한 링크 키를 읽고(`windows-keys`) 종료. BlueCaster 자체 가상 오디오 드라이버의 케이블도 관리([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), 실험적) |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
    subGraphTitleMargin:
      top: 4
      bottom: 16
---
flowchart TB
    ui["bluecaster.exe:<br>창과 트레이 플라이아웃<br>(GPUI)"]
    src["Windows 오디오:<br>시스템 루프백 / 가상 장치 /<br>한 응용 프로그램"]
    subgraph core["bluecaster-core.exe"]
        ctl["트레이 메뉴 / IPC 서버 /<br>CLI (--cli)"] --> svc["코어 서비스:<br>연결 상태 머신, 코덱 선택,<br>프로필, 다시 연결"]
        svc --> cap["WASAPI 캡처"]
        cap -- PCM --> enc["인코더 파이프라인"]
        enc --> bt["BTstack"]
    end
    ui <-->|"사용자별 named pipe"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB Bluetooth 어댑터<br>(WinUSB 드라이버)"]
    usb -. Bluetooth .-> hp["헤드폰 / 스피커"]
    svc -->|UAC| drv["bluecaster-driver.exe (관리자 권한):<br>어댑터 드라이버 할당 / 복원,<br>Windows 링크 키 읽기"]
    drv -->|SetupAPI| usb
```

- **코어는 Windows 서비스가 아닙니다.**
  - WASAPI 루프백은 로그인한 사용자 세션의 오디오를 캡처하므로, 코어는 그 사용자의 일반 프로세스로 실행됩니다.
  - 세션별 뮤텍스로 인스턴스를 하나만 허용합니다. 코어를 다시 시작하면 창이 열립니다.
  - 예외는 로그인 화면에서 Bluetooth 키보드와 마우스를 쓰기 위한 개발자 모드 프로토타입인 [BlueCaster 서비스](integration#the-service-pipe)입니다. 이때는 서비스가 코어를 실행하고, 사용자 세션의 세션 에이전트가 오디오를 캡처하고 재생합니다.
- **트레이는 코어에 속합니다.**
  - 트레이 아이콘의 오른쪽 클릭 메뉴(열기, 장치, 스트림 및 어댑터 작업, 종료)는 창을 띄우지 않고 바로 열립니다.
  - 왼쪽 클릭하면 설정에 따라 플라이아웃이나 기본 창이 열립니다.
- **창은 상태만 표시합니다.**
  - 창은 코어 상태의 스냅샷을 받은 뒤 변경 사항을 하나씩 받습니다.
  - 창을 닫거나 창이 비정상 종료되어도 오디오는 멈추지 않습니다.
  - 창을 닫으면 숨겨질 뿐이므로, 트레이에서 다시 열면 바로 표시됩니다.
- **Linux와 macOS는 Windows와 다른 점이 있습니다.**
  - Linux에서는 데스크톱에 시스템 트레이가 있을 때만 코어가 트레이 아이콘을 표시합니다. 아이콘을 클릭하면 창이 열립니다. 아이콘과 창은 아직 실제 Linux 데스크톱에서 테스트하지 않았습니다.
  - Wayland에서는 창을 맨 앞으로 가져올 수 있는지를 데스크톱이 결정합니다. 트레이 아이콘을 클릭하면 코어가 데스크톱의 허가(활성화 토큰)를 창에 전달합니다. 데스크톱이 토큰을 제공하지 않으면 창이 다른 창 뒤에 남아 있을 수 있습니다.
  - macOS에서는 트레이 아이콘 대신 메뉴 막대에 항목이 표시됩니다. 이 항목에서 BlueCaster를 종료하면 코어도 종료됩니다.
  - macOS에서는 창 프로세스가 코어의 알림을 표시하고 바로 가기 키를 등록합니다. macOS가 두 기능을 앱에만 허용하기 때문입니다. 로그인 시 실행, 알림, 바로 가기 키는 아직 Mac에서 테스트하지 않았습니다.
  - `bluecaster-core`를 `--cli` 없이 시작하면 계속 실행되며, 다른 프로그램이 소켓을 통해 코어를 제어합니다.
  - 소켓은 코어 하나만 가질 수 있습니다. 코어를 하나 더 시작하면 BlueCaster가 이미 실행 중이라고 표시됩니다.
  - `bluecaster-core --quit`, Ctrl+C, `SIGTERM`은 스트림을 중지하고 어댑터를 반환한 뒤 소켓을 삭제합니다.
- **명령줄도 같은 코어를 사용합니다.** `bluecaster-core.exe --cli`는 트레이와 IPC 없이 코어를 실행합니다. 에뮬레이터 테스트도 이 모드를 씁니다.

## 전송 계층: BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster는 Windows Bluetooth 스택을 전혀 거치지 않고 USB Bluetooth 어댑터와 직접 통신합니다.

- **WinUSB**: Microsoft가 서명한 범용 USB 드라이버입니다.
- **BTstack**: 소스 공개 Bluetooth 스택(비상업적 라이선스)입니다. BTstack이 HCI, L2CAP, AVDTP, A2DP를 사용자 모드에서 구현합니다.

**장점**:
- 드라이버 서명 비용 없음
- 테스트 서명 모드 불필요
- 보안 부팅 비활성화 불필요
- 모든 코드가 사용자 모드에서 실행됨 (디버깅이 쉬움)

**단점**:
- 전용 USB Bluetooth 어댑터 필요 (Windows 내장 Bluetooth와 별도)
- WinUSB가 점유하는 동안 Windows 자체 Bluetooth에서 어댑터를 사용할 수 없음([Windows와 공유](../shared-radio-dev)하는 경우는 예외. 실험적 기능, 개발자 모드 전용)
- 장치는 USB 어댑터로 검색(GAP inquiry)해 찾거나 주소를 직접 입력함

**작동 방식**:
1. 앱(**어댑터 > WinUSB 드라이버로 교체**, [드라이버 할당](#driver-assignment) 참고) 또는 Zadig로 USB Bluetooth 어댑터에 WinUSB를 할당
2. `hci-transport` 크레이트가 `nusb`로 WinUSB를 통해 어댑터를 열고, BTstack의 HCI 전송으로 연결

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB 어댑터
    participant Sink as 헤드폰
    App->>Ad: WinUSB로 열기, HCI reset / 초기화
    opt 펌웨어가 필요한 어댑터
        App->>Ad: 펌웨어 업로드
    end
    App->>Sink: ACL 연결
    Note over App,Sink: 첫 연결 시 SSP Just Works<br>(링크 키 저장)
    App->>Sink: L2CAP 채널, PSM 0x0019<br>(AVDTP 시그널링)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: 스트림 엔드포인트와 코덱
    App->>Sink: SET_CONFIGURATION<br>(선택한 코덱), OPEN, START
    loop 스트리밍 중
        App->>Sink: L2CAP를 통한 AVDTP 미디어 패킷
    end
```

### USB 복구 절차 {#usb-recovery-steps}

USB 전송 계층에는 v1에서 실제 어댑터 때문에 필요했던 복구 절차가 그대로 남아 있습니다. 그래서 다음 세션은 유휴 상태의 컨트롤러로 시작합니다.

- 어댑터를 열 때 이벤트 파이프와 ACL 파이프를 재설정
- 실패한 이벤트 읽기를 재시도
- HCI 명령에 시간 제한을 둠
- 어댑터를 닫을 때 HCI Reset을 보냄(아직 부트로더 상태인 컨트롤러는 제외)

### USB에서 동작하는 BlueCaster 자체 스택 {#bluecasters-own-stack-on-usb}

BlueCaster 자체 스택(`bt-stack-host`)도 같은 USB 전송 계층을 사용합니다. Windows 밖에서는 이 스택만 사용할 수 있습니다. Windows에서는 개발용으로 환경 변수 `BLUECASTER_STACK=rust`를 지정하면 이 스택이 선택됩니다.

- **Linux**: 전송 계층이 usbfs를 통해 커널의 Bluetooth 드라이버에서 어댑터를 넘겨받고, 닫을 때 어댑터를 그 드라이버에 돌려줍니다. 헤드셋 마이크는 등시성 전송을 사용합니다. BlueCaster에 포함된 `nusb` 사본에 등시성 전송 지원이 추가되어 있습니다.
- **macOS**: 전송 계층은 IOKit을 통해 어댑터에 접근합니다. 헤드셋 마이크는 Linux에서와 마찬가지로 등시성 전송을 사용합니다. 마이크는 아직 실제 어댑터로 테스트하지 않았습니다.
- **펌웨어**: `bt-stack`은 컨트롤러를 설정하기 전에 `bt-chips`의 칩 로더를 실행합니다. `realtek_common`이 대부분의 Realtek 칩(RTL8761B 등)을 담당합니다. 로더가 없는 Realtek 칩은 `bt-stack`이 거부합니다.
- **패킷 순서**: 이벤트와 ACL 데이터는 서로 다른 USB 엔드포인트로 들어오므로 순서가 바뀌어 도착할 수 있습니다. `bt-engine`은 새 링크를 알리는 이벤트가 도착할 때까지 그 링크의 데이터를 보류합니다.
- **LE Audio**: `bt-stack-host`는 LE Audio, Auracast 브로드캐스트, 보청기(ASHA) 재생도 지원합니다. LE Audio 싱크 도구도 사용할 수 있습니다. 이 부분은 아직 에뮬레이터에서만 실행해 보았습니다. `bt-engine`은 벌크 파이프로 수신한 ISO 데이터를 스트림 핸들로 구분합니다.

### 커널의 Bluetooth 드라이버를 통해 동작하는 BlueCaster 자체 스택 (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

이 경로에서는 커널의 Bluetooth 드라이버가 어댑터를 계속 맡고 펌웨어도 로드합니다. BlueCaster는 사용자 채널 모드의 원시 HCI 소켓으로 컨트롤러와 HCI 패킷을 주고받습니다. 사용자 채널 모드에서는 한 프로그램이 컨트롤러를 단독으로 사용합니다.

- **도우미**: 채널을 열려면 `CAP_NET_ADMIN`이 필요합니다. 이 권한은 `bluecaster-hci-open`에만 있습니다. 코어는 소켓 쌍의 한쪽 끝을 표준 입력으로 넘겨 도우미를 시작합니다. 도우미는 컨트롤러를 끄고, 채널을 열고, 권한을 내려놓고, 소켓을 코어에 넘긴 다음 종료합니다. 도우미의 인수와 코어에 보내는 응답은 `hci-open-proto`가 정의합니다.
- **펌웨어**: `bt-stack`이 칩 로더를 건너뛰므로 Realtek 칩도 작동합니다.
- **패킷**: 읽기와 쓰기 한 번에 패킷 하나가 통째로 오갑니다. 소켓은 데이터가 1023바이트를 넘는 ACL 패킷을 거부하므로, `bt-engine`이 패킷을 이 한도 안으로 유지합니다.
- **지원되지 않음**: 음성 링크. 커널이 패킷을 받기는 하지만 어댑터로 보내지 않습니다.
- **반환**: 소켓이 닫히면, 충돌 뒤라도 커널이 컨트롤러를 꺼진 상태로 시스템에 돌려줍니다. 정상 종료할 때는 BlueCaster가 먼저 컨트롤러를 재설정합니다. 충돌 뒤에는 컨트롤러를 다시 켤 때까지 연결된 헤드폰이 연결된 채로 남습니다.

`bluecaster-emu-test`의 테스트 그룹 `hci-socket`이 커널의 가상 USB 어댑터로 이 경로를 테스트합니다. 그룹 `usb`는 같은 가상 어댑터로 usbfs를 통한 음성 링크를 테스트합니다.

### 두 경로 중 선택하기 (Linux) {#choosing-between-the-two-paths-linux}

`bluecaster-core`의 `adapter_way`는 물리적 어댑터를 하나씩만 목록에 넣고, 각 어댑터를 어떻게 열지 정합니다. 커널 컨트롤러와 USB 장치는 인스턴스 ID로 짝짓습니다. USB로 연결되지 않은 내장 컨트롤러는 커널의 드라이버로만 사용할 수 있습니다.

- **자동**: USB 장치에 접근할 수 있고 칩에 펌웨어가 필요 없으면 BlueCaster가 어댑터를 직접 엽니다. 칩에 펌웨어가 필요하면 이미 펌웨어를 로드한 커널의 드라이버를 사용합니다. BlueCaster의 자체 로더는 아직 실제 하드웨어에서 테스트하지 않았습니다. 한쪽 경로만 작동하면 BlueCaster는 그 경로를 사용합니다.
- **직접 지정**: 설정 `adapter_way`(`direct` 또는 `system`)나 옵션 `--adapter-way`로 한쪽 경로를 고릅니다. `--hci-socket hci0`은 이 선택 과정을 건너뛰고 해당 컨트롤러를 커널의 드라이버로 엽니다.
- **두 경로 모두 사용할 수 없을 때**: 어댑터 목록에 이유가 표시되고, 스트림을 시작하면 같은 메시지와 함께 실패합니다.
- **다시 꽂기**: BlueCaster는 스택이 시작될 때마다 경로를 다시 선택합니다. 커널이 컨트롤러에 다른 번호를 붙일 수 있으므로 어댑터는 인스턴스 ID로 기억합니다.
- **펌웨어 다운로드 실패**: BlueCaster는 경로를 선택하기 전에 펌웨어 파일이 있는지 확인합니다. 그 뒤에 칩으로의 다운로드가 실패해도 다른 경로로 바꾸지 않습니다.

## 크레이트 구조 {#crate-structure}

코드는 Cargo 워크스페이스 하나(저장소 루트의 `Cargo.toml`)입니다.

- **라이브러리**: `crates/<layer>/<crate>`. 계층마다 폴더가 하나씩 있습니다.
- **프로그램**: `app/src/core`, `app/src/ui`, `app/src/driver`, `app/src/hci-open`.
- 외부에서 가져온 `aptx-adaptive` 크레이트는 `codec-aptx-adaptive`의 경로 종속성이며 워크스페이스에는 포함되지 않습니다.
- `unsafe` 코드는 `*-sys` 크레이트(`win-sys` 포함)와 `crates/vendored`의 타사 크레이트에만 허용됩니다. CI가 이 규칙을 검사합니다.

오디오는 audio → codecs → processing → profiles → stack → transport 순서로 계층을 지납니다. 현재 `cargo tree`로 다음 규칙을 확인할 수 있습니다.

- transport의 크레이트는 스택(`btstack-sys`, `bt-host`)에 의존하지 않습니다.
- processing의 크레이트도 스택에 의존하지 않습니다.
- `vendor-control`도 스택에 의존하지 않습니다. 연결된 장치와는 `link-api`의 트레이트를 통해서만 통신하며, 두 스택이 모두 이 트레이트를 구현합니다.
- `bluecaster-core`도 실행 중인 스택을 `bt-api`를 통해서만 호출합니다. 스택이 시작할 때 쓰는 구성은 `bt-config`에 있습니다. 스택의 이름을 직접 쓰는 곳은 `stack.rs`뿐입니다. Windows의 `bt-host` 또는 BlueCaster 자체 스택 `bt-stack-host`입니다. 키 파일은 `bt-store`에, HCI 캡처는 `bt-hci`에 있습니다.
- 스택은 인코더에 의존하지 않으며 코덱도 알지 못합니다. 스택은 스트림 엔드포인트와 각 구성을 `bt-api`를 통해 원시 코덱 정보로 받고, 장치의 기능도 같은 방식으로 위로 전달합니다.
- 스택은 운영 체제를 호출하는 크레이트에 직접적으로도 간접적으로도 의존하지 않습니다. 시작할 때 코어가 `bt-hci`의 `TransportSource` 트레이트로 스택에 전송 계층을 전달합니다.

실선 화살표는 크레이트에서 그 크레이트가 사용하는 크레이트로 향합니다.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(트레이트)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"구현"| api
    own["bt-stack-host<br>(자체 스택)"] -.->|"구현"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"구현"| hci
```

다른 의존 관계는 아직 이 순서를 따르지 않습니다. 예를 들어 `auracast`는 `stack`의 `bt-api`를 사용합니다.

운영 체제를 호출하는 코드는 해당 기능을 담당하는 계층에 둡니다.

- platform 계층
- audio 계층의 장치 크레이트(`audio-capture`, `audio-render`, `audio-devices`)
- 두 프로세스가 오디오용으로 공유하는 메모리를 담당하는 `pcm-link`
- 어댑터 연결을 담당하는 `hci-transport`
- 키보드와 마우스 입력을 Windows에 전달하는 `input-helper`
- `app/src`의 프로그램과, 창 프로그램의 일부인 `ui-host`

그 밖의 크레이트는 운영 체제의 기능이 필요하면 훅이나 트레이트를 통해 받습니다. 구현은 해당 기능을 담당하는 크레이트가 제공합니다. 시작할 때 `bluecaster-core.exe`가 `os-api`의 구현을 코어에 전달하고, 코어는 이를 사용해 대부분의 훅을 설정합니다(`os_hooks`).

`python tools/check_layers.py`가 이 규칙을 검사하며, CI에서도 실행됩니다. 모든 예외와 그 이유는 이 스크립트에 적혀 있습니다.

| 폴더 | 크레이트 | 역할 |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI 캡처(`wasapi` 크레이트): 시스템 루프백, 가상 장치, 한 응용 프로그램(프로세스 루프백), BlueCaster 자체 가상 케이블. Linux에서는 PipeWire 캡처(`pipewire` 크레이트): 기본 출력 장치, BlueCaster 자체 출력 장치, 한 응용 프로그램. macOS에서는 Core Audio 캡처(`cpal` 크레이트): 출력 장치, 입력 장치 또는 응용 프로그램 하나. 앱 목록, 테스트 톤, 멈춘 소스 다시 열기(`supervise`) |
| `crates/audio` | `audio-render` | 재생: 헤드셋 마이크와 A2DP 싱크 도구의 음악을 출력 장치에서 재생(WASAPI, Core Audio 또는 PipeWire), Linux의 BlueCaster 자체 마이크 장치, WAV 파일, 두 번째 출력의 테스트 신호 |
| `crates/audio` | `audio-devices` | 시스템의 오디오 장치: 장치 목록, 기본 장치, 출력 볼륨, 앱별 볼륨(볼륨 믹서, Windows와 Linux 전용) |
| `crates/audio` | `audio-driver-proto` | 앱과 BlueCaster 자체 가상 오디오 드라이버 사이의 메시지 |
| `crates/audio` | `pcm-link` | 두 프로세스 사이의 PCM: 공유 메모리의 lock-free 링 버퍼와 깨우기 이벤트 |
| `crates/audio` | `resample` | 오디오 API가 샘플링 속도를 변환해 주지 않는 시스템에서 스트리밍 오디오의 샘플링 속도를 변환. 대역 제한 방식이며 오디오 콜백 안에서도 안전하게 실행할 수 있음 |
| `crates/audio` | `test-signal` | 측정용 테스트 신호(톤, 스윕, 노이즈, 클릭)와 그 WAV 파일 |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | C 인코더를 빌드하여 제공. 라이브러리마다 크레이트 하나씩이므로 각 라이선스가 분리됨 |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | A2DP 싱크 도구의 LDAC 및 LHDC V5 디코더를 빌드하여 제공 |
| `crates/codecs` | `sbc-voice-sys` | BTstack에 포함된 코덱을 스택과 따로 빌드: SBC 디코더, mSBC 인코더와 디코더, CVSD 패킷 손실 은닉 |
| `crates/codecs` | `a2dp-caps` | A2DP 코덱의 식별 정보와 협상에 쓰는 타입(인코더 제외): 코덱 표(`CodecKind`), SBC와 AAC의 Codec Information 구조, `Negotiate` 트레이트와 이것이 읽는 `Offer`, 구성 타입, 개발자용 재정의 |
| `crates/codecs` | `codec-api` | 인코더 공통 규약: `Encoder` 트레이트와 그 구성·오류 타입, 코덱 디스크립터 트레이트 `Codec`. 특정 코덱 전용 내용은 없음 |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | 코덱 계열마다 하나씩인 크레이트: 해당 인코더. A2DP 계열은 자신의 Codec Information을 읽는 코드(항상 포함)와 코덱 디스크립터(`Codec`)도 가짐. SBC 인코더는 Bluedroid 인코더의 Rust 포팅(SBC XQ와 FastStream에도 사용), G.722는 Rust로 작성, 나머지 인코더는 안전한 래퍼 |
| `crates/codecs` | `codec` | 레지스트리: 각 코덱의 협상과 디스크립터를 제공하고(`codec::negotiation`, `codec::descriptor`), 인코더를 만들고, 장치가 제시하는 내용을 보관하고(`codec::caps::RemoteCaps`), 코덱을 선택함. 코덱 계열마다 있는 feature가 그 계열의 인코더를 빌드에 넣음. feature를 꺼도 BlueCaster는 장치가 제시한 내용에서 해당 코덱을 인식하지만 사용하지는 않음 |
| `crates/codecs` | `aptx-adaptive` | Rust로 작성된 aptX Adaptive 인코더 (AKS-Logic/aptx-adaptive-linux에서 가져옴, MIT) |
| `crates/codecs` | `le-game-codec` | 게임 모드: LE Audio 게이밍 동글의 게임용 코덱. 인코더와 디코더 |
| `crates/codecs` | `a2dp-sink` | A2DP 싱크 도구의 수신 쪽: 소스가 보낸 데이터의 패킷을 풀고 디코딩 |
| `crates/processing` | `pipeline` | PCM 링 버퍼, 형식 변환, 다운믹스, 인코딩, 미디어 페이로드, 전송 속도 조절, ABR |
| `crates/processing` | `media-queue` | 인코딩된 오디오를 인코딩 스레드에서 스택으로 전달: 미디어 패킷 링 버퍼, LE Audio SDU 큐, 링크 통계 |
| `crates/processing` | `le-stream` | 인코딩 스레드와 LE Audio 코드가 함께 사용하는 부분: 스트림 구성(채널, 코덱, 타이밍)과 둘 사이에서 인코딩된 오디오를 전달하는 큐 |
| `crates/processing` | `multi-output` | 하나의 캡처를 여러 출력으로 전송: 출력 간 동기화를 유지하는 지연, 양쪽 귀에 출력을 하나씩 쓰는 페어, 출력 간 비트레이트 배분 |
| `crates/processing` | `chain-api` | 오디오 처리 모듈의 공통 규약: 오디오를 출력별로 나누기 전의 공간 처리용 트레이트, 출력별 처리용 트레이트, 재생 중에 설정을 바꾸는 방법 |
| `crates/processing` | `spatial-matrix` | 매트릭스 믹서(개발자 모드), 첫 번째 공간 처리 모듈: 소스의 채널을 출력별로 믹스하고 출력마다 지연, 극성, 이퀄라이저, 크로스오버를 적용 |
| `crates/processing` | `dsp`, `speaker-layout` | 이퀄라이저, 노이즈 게이트, 리미터. 채널별 스피커 배치와 스테레오 다운믹스 |
| `crates/profiles` | `le-audio` | LE Audio: BTstack이나 Windows에 의존하지 않는 로직(할당 번호, LTV, PACS / ASCS PDU, 프리셋, CSIP / VCP / MCP / CCP 모델) |
| `crates/profiles` | `auracast` | Auracast 브로드캐스트: 브로드캐스트의 구성과 볼륨, 어댑터 두 개를 사용한 5.1 전송, 수신기에 브로드캐스트 재생을 지시하는 어시스턴트 |
| `crates/profiles` | `voice-link` | 헤드셋 마이크의 오디오: 업링크용 캡처 다운믹스, SCO 페이로드로 전송하는 음성 코덱 CVSD / mSBC / LC3-SWB. 선택한 출력 장치에서 마이크를 재생하는 일과 Linux에서 마이크를 앱에 입력 장치로 제공하는 일은 `audio-render`가 담당 |
| `crates/profiles` | `lan-audio` | PC 오디오 연결: 로컬 네트워크를 통해 한 PC에서 다른 PC로 PCM 전송. 페어링과 암호화 포함 |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | 키보드와 마우스: HID 보고서를 키와 마우스 이벤트로 디코딩. 사용자 세션의 도우미 프로세스가 이를 Windows에 전달. `hid-types`는 `bt-api`가 사용하는 입력 타입. `hid-bridge`는 게임 컨트롤러와 터치 패드를 Windows에 USB 장치로 표시 |
| `crates/profiles` | `link-api` | 스택 위의 코드가 연결된 장치와 통신하는 데 사용하는 API: RFCOMM, L2CAP, GATT, SDP 각각의 트레이트와 그 데이터 타입. `bt-api`에도 모두 포함됨 |
| `crates/profiles` | `vendor-control` | 헤드폰 제조사 고유의 제어 프로토콜(소음 제어, EQ, 멀티포인트, 배터리, 코덱 설정). RFCOMM, 클래식 L2CAP, GATT 사용 |
| `crates/stack` | `btstack-sys` | `cc`(MSVC)로 BTstack 빌드, 직접 작성한 FFI 선언과 안전한 래퍼, `btstack_config.h`. BTstack은 자체 run loop 스레드에서만 호출할 수 있으며, `!Send`인 `Stack` 토큰이 이를 강제함 |
| `crates/stack` | `bt-host` | BTstack을 전용 스레드에서 실행하고, 명령과 타입이 지정된 이벤트로 구동: GAP, A2DP Source, AVRCP, SDP, 패스스루용 RFCOMM 채널(`rfcomm.*`), 장치의 SDP 서비스, AFH, `bt-chips`의 칩 로더, 칩 프로브, 칩 스크립트 실행, LE Audio(`le/`) |
| `crates/stack` | `bt-config` | 스택 자체는 포함하지 않는, 스택의 시작 구성: `HostConfig`, 어댑터 이름, AFH 채널 정책, 미디어 플러시 시간 제한 |
| `crates/stack` | `bt-api` | 스택 위의 코드가 사용하는, 스택에 의존하지 않는 API. 역할별 호출(A2DP 스트림, 볼륨과 버튼, 음성 링크, LE Audio, 브로드캐스트, 보청기, 키보드와 마우스, 페어링, 장치 검색, RFCOMM, L2CAP, GATT, SDP)의 트레이트와 그 데이터 타입. 원시 코덱 정보로 된 A2DP 스트림 엔드포인트. `bt-host`(`BtHost`)와 `bt-stack-host`(`StackHost`)가 이 트레이트를 구현함 |
| `crates/stack` | `bt-store` | 페어링 파일: 링크 키, LE 본드, Windows에서 가져온 LE 키, 조정 세트, GATT 캐시, HID 디스크립터. 스택이 실행 중일 때는 스택이 사용하고, 중지되어 있을 때는 코어가 변경함 |
| `crates/stack` | `bt-stack-host` | `bt-api`를 구현하는 BlueCaster 자체 스택: 연결 정책, 링크 키, 이벤트, 로그 |
| `crates/stack` | `bt-stack` | `bt-engine`을 전용 스레드에서 실행하며 전송 계층, HCI 캡처, 타이머, 미디어 큐를 연결. 그 전에 `bt-chips`의 칩 로더를 먼저 실행. 칩 프로브와 칩 스크립트도 실행 |
| `crates/stack` | `bt-engine` | BlueCaster 자체 스택의 상태 머신. I/O, 스레드, 시계 없이 동작: HCI, ACL 링크, L2CAP, SDP, AVDTP 소스와 싱크, AVRCP, RFCOMM, HFP, HID 호스트, 그리고 GATT 클라이언트, 페어링, ISO 스트림을 포함한 LE |
| `crates/stack` | `bt-proto` | `bt-engine`이 쓰는 Bluetooth 패킷의 인코딩과 해석: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. 상태를 갖지 않음 |
| `crates/transport` | `bt-hci` | 스택과 HCI 전송 계층 사이의 약속: 패킷, USB 제어 요청, 스택으로 돌아가는 경로, HCI 캡처(`.pklg`) |
| `crates/transport` | `hci-transport` | USB를 통한 HCI("H2"): `nusb`(WinUSB, macOS의 IOKit, Linux의 usbfs) 또는 BlueCaster 자체 Windows 드라이버 사용. 가상 컨트롤러(`tools/bluecaster-emu`)로의 TCP를 통한 H4. Linux에서는 `bluecaster-hci-open`이 여는 원시 소켓을 통한 HCI. 시스템 자체 Bluetooth 스택과 어댑터를 공유하는 기능도 포함(`shared`, 실험적) |
| `crates/transport` | `bt-chips` | HCI 초기화 전 컨트롤러 준비: 칩 로더(`bringup`), 펌웨어 찾기, 칩 프로브와 칩 스크립트, 칩 감지 |
| `crates/transport` | `hci-socket-sys` | 커널의 Bluetooth 드라이버에서 컨트롤러를 넘겨받는 Linux 시스템 호출: 소켓 열기, 컨트롤러 끄기, 바인드. `bluecaster-hci-open`과 테스트 수신기 `bluecaster-sink`가 사용 |
| `crates/transport` | `hci-open-proto` | 코어가 `bluecaster-hci-open`에 넘기는 인수와 도우미의 응답 |
| `crates/transport` | `driver-proto` | 앱과 BlueCaster 자체 USB 드라이버가 주고받는 메시지 |
| `crates/transport` | `driver-logic` | BlueCaster 자체 USB 드라이버가 Windows를 호출하지 않고 내리는 판단. 드라이버 키트 없이 테스트할 수 있음. 드라이버만 사용 |
| `crates/transport` | `driver-info` | USB 어댑터와 드라이버에 대해 Windows가 가진 정보를 담은 데이터: 장치의 ID와 상태, 드라이버 패키지의 INF, Zadig 같은 도구가 생성한 패키지, 설치된 드라이버. `win-sys`가 읽고 `bt-chips`와 코어가 사용 |
| `crates/platform` | `win-sys` | Rust 라이브러리가 없는 Win32 API: MMCSS, 기본 오디오 장치(IPolicyConfig), WLAN API(AFH), 전원 알림, Run 키, 미디어 키, 파이프의 DACL, 권한 상승, WinUSB 드라이버 할당(SetupAPI), 그리고 Windows 자체 Bluetooth(무선 장치, 페어링된 장치, 링크 키) |
| `crates/platform` | `mac-sys` | 안전한 Rust 라이브러리가 없는 macOS API: 오디오 스레드의 스케줄링, 오디오 장치의 연결 방식과 볼륨, 기본 장치, 장치 변경 알림, 공유 클록, 잠자기와 깨우기, 전원 공급원, macOS 버전, 프로세스의 CPU 시간과 스레드, App Nap 사용 안 함 설정, Wi-Fi 채널, 메뉴 막대 항목, 강조 색상, 녹음 중인 앱, 앱이나 장치가 재생하는 소리를 녹음하는 Core Audio 탭(tap), 앱의 알림, 모든 앱에서 작동하는 바로 가기 키, 미디어 키 누르기. 다른 시스템에서는 비어 있음 |
| `crates/platform` | `linux-sys` | 안전한 Rust 라이브러리가 없는 Linux 서비스: 오디오 스레드의 우선순위를 높이고(D-Bus를 통한 RealtimeKit 또는 커널 직접 호출), D-Bus로 절전 모드와 깨우기, 시스템에 페어링된 장치, 미디어 플레이어, 데스크톱 알림, 트레이 아이콘, Wi-Fi 주파수(NetworkManager에서 읽음)를 처리. 다른 시스템에서는 비어 있음 |
| `crates/platform` | `os-api` | 코어가 운영 체제에서 필요로 하는 기능: 역할별 트레이트(암호화된 파일, USB 어댑터, Windows 자체 Bluetooth, Wi-Fi, 전원, 시스템 정보, 프로세스, 입력, 이름)와 그 데이터 타입 |
| `crates/platform` | `os-host` | `os-api`의 트레이트를 구현: Windows에서는 `win-sys`, macOS에서는 `mac-sys`, Linux에서는 `linux-sys`, 커널, D-Bus 사용 |
| `crates/platform` | `ipc` | 코어와 창이 공유하는 프로토콜 타입(serde, `ts-rs`로 TypeScript 타입 생성), 메시지 프레이밍, Linux와 macOS용 Unix 도메인 소켓 |
| `crates/platform` | `service-trust` | BlueCaster 서비스의 상태를 Windows에 조회하고, 파이프가 실제로 서비스의 것인지 확인 |
| `crates/platform` | `session-host` | 세션에 묶인 작업(장치 목록, 캡처, 재생)을 하나의 파사드 `SessionHost` 뒤에서 실행. 코어 프로세스 안에서 실행하거나, named pipe를 통해 세션 에이전트(`--session-agent`)에서 실행 |
| `crates/platform` | `extern-version` | `extern/`의 각 라이브러리가 `extern/versions.txt`에 적힌 커밋인지 빌드할 때 확인 |
| `crates/app` | `bluecaster-core` (디렉터리 `core`) | 상태 머신, 다시 연결, 절전 / 복귀, 프로필, 설정과 v1 마이그레이션, 볼륨 동기화, 출력 음소거, 업데이트 확인, Realtek 펌웨어 다운로드, 수신기 테스트 클라이언트, 통계 |
| `crates/app` | `ui-model` | 창 없이 동작하는 창의 로직: 창이 보는 코어 상태, 번역, 서식, 각 화면의 규칙. 모두 일반 `cargo test`로 테스트됨 |
| `crates/app` | `ui-host` | 창 프로세스의 UI 외 작업: 코어 연결, 앱 내 업데이트(`minisign-verify`로 서명 확인), 서비스 추가 기능, 단일 인스턴스 처리, 로그. Windows가 아닌 시스템에는 서비스 추가 기능이 없고, 업데이트는 알리기만 하며 설치하지 않음 |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | BlueCaster가 변경한 서드파티 크레이트. crates.io 버전 대신 사용 |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: 코어, 트레이(`tao` 이벤트 루프 위의 `tray-icon`, Linux에서는 D-Bus), IPC 서버, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: GPUI(`gpui-kit`)로 만든 화면, 컨트롤, 테마와 트레이 플라이아웃 창. macOS에서는 메뉴 막대 항목(`os/macos`)이 있고 플라이아웃은 없음. 시스템별로 다른 코드는 `os/windows`와 `os/portable`에 있음 |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: 관리자 권한으로 실행되는 도우미. `audio-cable` 명령은 오디오 드라이버 작업 영역의 `audio-cables` 크레이트(`drivers/bluecaster-audio/cables`)를 사용 |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | 코어를 위해 커널의 Bluetooth 드라이버에서 컨트롤러를 넘겨받는 Linux용 도우미. 어댑터를 공유할 때는 가상 컨트롤러용 커널 장치 노드도 엶 |

## 오디오 경로와 스레드 {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["시스템 오디오 출력<br>(루프백 / 가상 장치 / 한 응용 프로그램)"]
    out --> cap["capture 스레드:<br>WASAPI, 이벤트 기반 (보통 float32, 44.1–96 kHz)"]
    cap -->|"lock-free 링 (PCM)"| enc["encode 스레드:<br>변환, 다운믹스, 인코더, 미디어 페이로드 + RTP 헤더, ABR"]
    enc -->|"lock-free 링 (패킷)"| stack["bt-runloop 스레드: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB Bluetooth 어댑터 → 무선"]
    usb -.-> hp["헤드폰 / 스피커"]
```

| 스레드 | 우선순위 | 작업 |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | WASAPI를 읽음. 소리가 없는 구간은 무음으로 채움 |
| encode | MMCSS "Pro Audio" | PCM을 인코더 입력 형식으로 변환하고, 인코더 블록 단위로 인코딩하고(남은 부분은 다음 회차로), 프레임을 미디어 페이로드로 묶음. 패킷이 고르게 나가도록 약 10 ms 단위로 처리 |
| bt-runloop | -- | BTstack의 run loop. L2CAP가 보낼 수 있을 때마다 대기 중인 패킷을 전송. 패킷을 넣을 때마다 전송 대기열(64패킷)에서 100 ms(어댑터가 패킷을 버리지 않으면 350 ms) 넘게 기다린 패킷을 오래된 것부터 버림. 미디어 채널의 패킷만 flushable이며, 어댑터는 100 ms 안에 전달하지 못한 패킷을 버림 |
| USB | -- | WinUSB 전송: IN 파이프(이벤트, ACL 데이터)마다 읽기 세 개를 동시에 진행. 쓰기는 명령용 하나, ACL 데이터용 하나(최대 8개 전송을 동시에 진행) |
| core | Normal | 상태 머신, IPC(tokio. 연결별 RFCOMM 패스스루 대기열 포함), 설정, 통계(4 Hz), 업데이트 확인 |

- **할당 없음, 잠금 없음**: 스트림이 시작된 뒤에는 오디오 경로에서 메모리 할당도, 잠금도 일어나지 않습니다.
- **통계**: 원자적 카운터이며, 코어가 1초에 네 번 읽습니다.
- **BTstack 접근**: BTstack은 스레드 안전하지 않습니다. 그래서 다른 스레드는 명령을 보내기만 하고, 명령은 bt-runloop 스레드에서 실행됩니다.

### Linux의 스레드 우선순위 {#thread-priority-on-linux}

위 표는 Windows의 우선순위입니다. Linux에서는 각 오디오 스레드가 시작할 때 더 높은 우선순위를 요청합니다. `linux-sys`는 다음 방법을 순서대로 시도하고, 가장 먼저 성공한 방법을 사용합니다.

1. RealtimeKit을 통한 실시간 우선순위. RealtimeKit은 대부분의 데스크톱에 포함된 시스템 서비스입니다. SSH가 아니라 컴퓨터에 직접 로그인한 사용자만 이용할 수 있습니다.
2. 직접 설정하는 실시간 우선순위. root와, 한도(`ulimit -r`)가 허용하는 사용자가 이용할 수 있습니다.
3. RealtimeKit을 통한 nice 값 -11.
4. 직접 설정하는 같은 nice 값. 사용자의 한도(`ulimit -e`)가 허용해야 합니다.

모든 방법이 실패하면 스레드는 보통 우선순위를 유지합니다. 로그에는 각 결과가 한 번만 표시됩니다.

| 스레드 | 실시간 우선순위 |
|:--------|:-------------------|
| 인코딩, Bluetooth 스택, USB 전송, HCI 소켓 | 20 |
| 캡처(소리가 없는 구간만 채움), 테스트 톤, 다른 PC에서 받은 소리 | 15 |
| PC 오디오 연결의 네트워크 스레드 | 없음, nice 값만 사용 |

- **캡처한 소리**는 PipeWire의 스레드로 들어옵니다. 이 스레드의 우선순위는 PipeWire가 설정합니다.
- **폭주하는 스레드**: 실시간 스레드가 150 ms 동안 쉬지 않고 CPU를 사용하면 `linux-sys`가 BlueCaster의 모든 오디오 스레드를 보통 우선순위로 되돌립니다. 소리는 계속 재생되고, 시스템의 나머지 부분도 원활하게 반응합니다.

## 코어와 IPC {#core-and-ipc}

창은 사용자별 named pipe `\\.\pipe\bluecaster-<user SID>`로 코어와 통신합니다. 이 파이프의 DACL은 해당 사용자만 허용합니다. 메시지는 앞에 길이가 붙은 JSON 프레임입니다.

Linux와 macOS에서는 코어가 해당 사용자만 열 수 있는 Unix 도메인 소켓으로 같은 메시지를 주고받습니다. 경로는 [연동 (IPC)](integration#socket)을 참고하세요.

### 연결 순서 {#connection-sequence}

창은 다른 클라이언트와 같은 방식으로 연결합니다. 핸드셰이크, 이벤트, 요청은 [연동 (IPC)](integration#handshake)을 참고하세요.

- 코어가 `reject`로 응답하면 창에 두 프로그램의 버전이 다르다고 표시됩니다.
- 리비전이 빠지면 창은 새 스냅샷을 가져옵니다.

### 오류, 구독, 다른 클라이언트 {#errors-subscriptions-and-other-clients}

- **다른 프로그램**도 같은 파이프나 소켓을 사용합니다. [연동 (IPC)](integration)을 참고하세요.
- **오류**는 텍스트가 아니라 매개변수가 붙은 코드(예: `adapter.driver_missing`)입니다. 창이 코드를 번역하고, 메시지 옆에 해결 방법을 보여 줍니다.
- **자주 갱신되는 데이터**(연결 품질, 로그)는 화면이 구독하는 동안에만 보냅니다.

### 연결 상태 머신 {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: 시작
    Connecting --> Streaming: 스트림 시작됨
    Connecting --> Idle: 중지됨
    Connecting --> Error: 초기화 / 연결 /<br>코덱 실패
    Streaming --> Reconnecting: 연결 끊김
    Reconnecting --> Streaming: 다시 연결됨
    Reconnecting --> Error: 다시 연결 실패
    Reconnecting --> Idle: 중지
    Streaming --> Idle: 중지
    Error --> Connecting: 다시 시작
```

| 상황 | 시도 횟수 |
|:-----|:----------|
| 연결 실패 | 최대 3회 |
| 연결 끊김: 헤드폰이 범위를 벗어남 | 바로 3회, 이후 약 9분 동안 10회. 이후의 시도는 개발자 모드 설정으로 바꿀 수 있음 |
| 연결 끊김: 헤드폰을 껐다가 다시 연결함 | 최대 3회 |
| 스택을 다시 시작한 뒤의 연결 끊김(절전 후, 또는 어댑터가 작동을 멈춘 뒤) | 최대 10회 |

사용자가 헤드폰을 껐거나 다른 장치로 전환했으면 BlueCaster는 연결을 시도하지 않습니다. 휴대폰에 연결된 헤드폰을 빼앗을 수 있기 때문입니다. 대신 헤드폰이 다시 연결해 오기를 기다립니다.

PC가 절전 모드로 전환되면 코어는 끊어진 연결을 실패로 세지 않고 BTstack을 중지합니다. PC가 깨어나면 코어가 다시 연결합니다.

## 드라이버 할당 {#driver-assignment}

Windows 8 이상에는 Microsoft가 서명한 WinUSB 드라이버(`winusb.inf`)가 포함되어 있습니다. `bluecaster-driver.exe`는 장치 관리자의 "드라이버 업데이트 > 직접 선택 > WinUsb Device"와 같은 작업을 SetupAPI로 합니다.

1. 장치 인스턴스 ID로 어댑터를 엽니다.
2. WinUSB가 장치 인터페이스를 등록하도록 어댑터의 `Device Parameters`에 `DeviceInterfaceGUIDs` 값을 기록합니다.
3. `%SystemRoot%\INF\winusb.inf`의 "WinUsb Device" 모델을 선택하고 `DiInstallDevice`로 설치합니다.
   - 기본 제공 드라이버는 서명되어 있으므로 인증서를 설치하지 않습니다.
   - 반면 Zadig / libwdi는 생성한 INF에 자체 서명 인증서로 서명합니다.
4. **복원**: 장치를 제거하고(`DiUninstallDevice`) 다시 열거합니다.
   - 그러면 Windows가 다시 가장 순위가 높은 드라이버(보통 `BthUSB` 또는 제조사 드라이버)를 선택합니다.
   - 어댑터가 이전에 쓰던 드라이버는 설정 폴더(`adapters\driver\`)에 기록해 두고, 복원 후 결과와 비교합니다.
   - `restore --records <folder>`는 기록된 모든 어댑터를 관리자 권한 실행 한 번으로 복원합니다. 제거 프로그램은 사용자에게 확인한 뒤 이 기능을 씁니다.

**권한 상승**:
- 코어는 관리자 권한으로 실행되지 않습니다.
- 할당이나 복원이 필요하면 코어가 UAC 프롬프트로 도우미를 시작하고(`ShellExecuteEx` "runas") 도우미의 JSON 결과를 읽습니다.
- 어댑터와 드라이버 목록을 가져오는 데는 권한 상승이 필요 없습니다.

**BlueCaster 자체 드라이버**(실험적, 개발자 모드):
- `assign --method driver`는 어댑터에 WinUSB 대신 BlueCaster 자체 드라이버를 설치합니다. `--method`가 없으면 도우미는 WinUSB를 할당합니다.
- 드라이버 패키지는 `bluecaster-driver.exe`와 같은 위치의 `driver` 폴더에 있어야 합니다. 아직 이 패키지를 포함한 릴리스가 없으므로 할당은 `driver_package_missing` 오류로 실패합니다.
- **복원**은 두 드라이버 모두 같은 방식으로 작동합니다.
- 드라이버에 대한 설명과 현재 상태는 [개발자 노트](../driver-method-dev)에 있습니다.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (관리자 권한)
    participant Win as Windows (SetupAPI)
    Core->>Drv: UAC 프롬프트로 시작
    alt 할당
        Drv->>Win: Device Parameters에<br>DeviceInterfaceGUIDs 기록
        Drv->>Win: winusb.inf (WinUsb Device) 설치
    else 복원
        Drv->>Win: 장치를 제거하고 다시 열거
        Win->>Win: 가장 알맞은 드라이버를 다시 선택
    end
    Drv-->>Core: 결과 (JSON)
```

## 주요 모듈 {#key-modules}

### 코덱 선택 (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps`는 원격 장치가 제공하는 내용을 읽고, 어떤 코덱, 샘플링 속도, 음질로 스트리밍할지 정합니다.

```mermaid
flowchart TD
    mode{"프로필의 코덱"} -->|"자동"| pick["자동이 고른 코덱으로 스트리밍"]
    mode -->|"특정 코덱"| offers{"장치가 그 코덱을<br>제공하는가?"}
    offers -->|"예"| use["선택한 코덱으로 스트리밍"]
    offers -->|"아니요"| forced{"그래도 카드에서 선택했는가?<br>(codec_forced)"}
    forced -->|"예"| use
    forced -->|"아니요 (프로필 또는 --fallback)"| pick
    forced -->|"아니요 (명령줄)"| err["오류 표시"]
```

- **원격 장치의 기능**: 표준 SBC·AAC 요소와 벤더 코덱을 해석합니다.
  - aptX LL은 두 벤더 ID 모두로 인식합니다.
  - aptX Adaptive는 R1·R2 싱크에서 인식하며, 48 kHz 스테레오에서만 사용할 수 있습니다.
- **코덱 고르기**: 자동은 원격 장치가 제공하는 코덱 중 음질이 가장 높은 코덱을 고릅니다.
  - 원격 장치가 제공하지 않는데 카드에서 선택한 코덱(프로필의 `codec_forced`)은 대체 없이 그대로 요청합니다(`RemoteCaps::forcing`).
  - 원격 장치가 알리는 것보다 많은 옵션을 카드에서 제공하는 코덱(`unlisted_options`)은 `RemoteCaps::unlisted`로 구성합니다.
- **자동 선택 설정**(`auto_codec`, **코덱 > 지원하는 코덱 중 음질이 가장 높은 코덱 자동 선택**): 이 설정이 켜져 있으면 모든 A2DP 프로필을 자동과 자동의 기본 설정으로 스트리밍합니다.
  - schema 5부터 모든 장치에 공통인 설정 하나입니다.
  - 장치에 선택한 코덱은 설정을 끌 때를 위해 프로필에 그대로 남습니다.
- **코덱 순서**: 사용자가 장치의 카드를 끌어서 정한 순서를 따릅니다(프로필의 `codec_order`, `codec::AutoOrder`. 비어 있으면 음질이 높은 순).
  - 이 순서는 자동의 선택과 선택한 코덱의 대체 모두에 적용됩니다. 자동 선택이 켜져 있어도 마찬가지입니다.
  - FastStream, Opus 05, SSC는 자동의 선택이나 대체 대상이 되지 않습니다.
- **aptX 계열의 샘플링 속도**: 원격 장치가 알리는 속도 중 44.1 또는 48 kHz. 캡처는 WASAPI가 리샘플링합니다.
  - aptX Adaptive는 48 kHz를 씁니다. 96 kHz를 선택했고, 음질이 높음이며, 싱크가 96 kHz를 알리는 R2 싱크이면 96 kHz를 씁니다.
- **샘플링 속도가 자동일 때**(자동 선택에서도): 48 kHz를 요청합니다. 싱크가 48 kHz를 알리지 않으면 각 코덱의 선택 로직이 싱크가 알리는 속도 중 가장 알맞은 것을 고릅니다(issue #86: 알리는 속도 중 가장 높은 것도, Windows 믹스 속도도 아님).
- **음질**: 프로필의 음질을 코덱이 제공하는 단계에 맞춥니다(`Quality::for_codec`, issue #86).

  | 코덱 | 음질 |
  |:-----|:-----|
  | LDAC | 높음 / 중간(`sq`) / 낮음(`mq`) |
  | LHDC V5 | 높음 / 중상(`mhq`) / 중간(`sq`) / 낮음(`mq`) |
  | aptX Adaptive | 높음 / 저지연 |
  | 그 밖의 모든 코덱 | 높음(장치가 받는 가장 높은 비트레이트) |

  코덱에 더 이상 없는 음질(aptX Adaptive의 표준 / 모바일, AAC의 낮은 단계)은 높음으로 실행합니다.
- **기록한 기능**: 장치가 제공한 코덱마다 장치가 알리는 내용을 기록합니다(`KnownCodecs.caps`: 샘플링 속도, 비트 심도, 최대 비트레이트. `RemoteCaps::listed_*`). 그러면 코덱 설정에서 그 값만 보여 줍니다. SBC의 비트풀 범위는 전부터 기록하고 있었습니다.

<details markdown="1">
<summary>2.0.2 베타에서 업그레이드</summary>

2.0.2 베타에는 모든 장치에 공통인 코덱 순서 하나(settings.json의 `auto_order`)가 있었습니다. 이 설정은 지금은 무시됩니다.

</details>

### Bluetooth 호스트 (`bt-host`) {#bluetooth-host-bt-host}

**역할**:

- **스택**
  - USB(또는 TCP) HCI 전송으로 BTstack을 전용 스레드에서 실행
  - 스트림 엔드포인트 등록: 벤더 코덱(LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC), SBC(SBC XQ도 사용), AAC 등 모두 12개. BTstack의 한도(`MAX_NR_AVDTP_STREAM_ENDPOINTS`)는 A2DP 싱크 도구와 여러 헤드폰 동시 사용을 위해 이보다 높음
  - SDP 레코드 등록: A2DP Source, AVRCP Controller, AVRCP Target, 그리고 해당 설정이 켜져 있으면 배터리 잔량 전용 HFP Audio Gateway
- **연결**
  - SSP 페어링 관리 (Just Works, General Bonding, 링크 키 저장)
  - 연결 시간 초과 후 반쯤 열린 연결을 정리해 재시도가 되도록 함
  - 실패한 연결을 재시도하고(최대 3회) 원인을 구분: 응답 없음, 데이터 없는 연결, 원격 장치가 연결 종료, 인증
  - 장치가 더 이상 모르는 링크 키는 삭제하고 다시 페어링
  - 장치 검색을 위한 GAP inquiry
- **오디오 제어와 연결 품질**
  - AVRCP 절대 볼륨과 헤드폰 버튼
  - AFH 호스트 채널 분류 및 연결 품질 화면용 RSSI / AFH 읽기
- **펌웨어 로딩**
  - 대부분의 Realtek 칩과 펌웨어 폴더의 Broadcom `.hcd` 파일은 BTstack의 칩셋 드라이버가 로드
  - `bt-chips`의 로더는 Intel, MediaTek, Qualcomm(AR30xx 포함), Broadcom의 Windows 드라이버에 든 패치, 그리고 Realtek의 Windows 드라이버에만 펌웨어가 있는 Realtek 칩(`realtek_btnic`)을 담당. `bt-host`가 자체 스레드에서 이 로더를 실행
  - 어댑터가 시작되는 동안 어댑터 화면에 로드 진행 상황이 표시됨
- **개발자 모드**
  - 칩 프로브: 어댑터가 표준 읽기 명령에 어떻게 응답하는지 `logs\probe\`에 JSON 보고서로 남김
  - 칩 스크립트: 텍스트로 작성한 요청을 WinUSB 어댑터에서 실행
  - 연결된 장치가 알리는 SDP 서비스
- **HCI 캡처**(`.pklg`). 연결 도중에 캡처를 시작하면 연결 설정 과정도 포함

**사용하는 주요 BTstack API**:
- `a2dp_source_create_stream_endpoint()` — 코덱 엔드포인트 등록
- `a2dp_source_establish_stream()` — A2DP 싱크에 연결
- `a2dp_source_set_config_other()` — 벤더별 코덱 구성
- `a2dp_source_stream_send_media_payload_rtp()` — 인코딩된 오디오를 RTP 헤더와 함께 전송 (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — RTP 헤더 없이 원시 미디어 패킷 전송 (aptX, aptX LL, FastStream), 또는 BlueCaster 자체 RTP 헤더와 함께 전송 (aptX Adaptive)

### 오디오 캡처 (`audio-capture`) {#audio-capture-audio-capture}

Windows에서는 `audio-capture`가 Windows Audio Session API를 사용합니다.

- **소스**: 기본 출력 장치의 시스템 루프백, 선택한 (가상) 장치의 루프백, 또는 한 응용 프로그램과 그 하위 프로세스의 프로세스 루프백(Windows 10 빌드 19041 이상)
- **형식**: 장치의 공유 모드 믹스 형식(보통 float32)을 그대로 넘깁니다. 파이프라인이 인코더용으로 변환합니다.
- **응용 프로그램 모드**: 응용 프로그램이 시작되기를 기다리고, 다시 시작되면 캡처를 재개합니다.
- **macOS**(`src/macos/`): Core Audio(`cpal` 크레이트)로 캡처합니다. 출력 장치나 앱을 캡처하려면 macOS 14.6 이상이 필요합니다.
  - 응용 프로그램 모드는 앱 프로세스의 소리를 Core Audio 탭(tap)으로 녹음하며, 프로세스가 시작되고 끝날 때마다 이를 반영합니다. 앱 번들 안의 보조 프로그램도 그 앱에 포함됩니다.
  - 입력도 있는 출력 장치는 `mac-sys`의 탭으로 녹음합니다. `cpal`을 사용하면 마이크가 대신 녹음되기 때문입니다.
  - 두 가지 탭 모두 아직 Mac에서 테스트하지 않았습니다.
- **Linux**(`src/linux/`): PipeWire(`pipewire` 크레이트)로 캡처합니다.
  - 응용 프로그램 모드는 앱의 모든 PipeWire 스트림을 캡처에 연결합니다. 앱의 소리는 원래 출력 장치에서도 계속 재생됩니다.
  - 시스템 루프백은 기본 출력 장치를 녹음하고, 기본 장치가 바뀌면 새 장치를 따라갑니다.
  - 가상 장치는 BlueCaster 자체 가상 오디오 장치(스피커만)입니다. 이 장치는 캡처 스트림 자체이므로 캡처하는 동안에만 존재하고 드라이버가 필요 없습니다. 같은 용도의 [Windows 드라이버](../virtual-audio-driver-dev)는 개발 중입니다.
  - PipeWire가 소리를 요청된 샘플링 속도로 변환하고, 자체 실시간 스레드에서 float32로 넘깁니다.
- **앱 볼륨**(`audio-devices`): Windows 볼륨 믹서처럼 기본 출력에서 앱의 볼륨과 음소거를 설정합니다. Linux에서는 모든 출력에서 앱의 PipeWire 스트림 볼륨을 설정합니다.
  - 세션 볼륨은 루프백 캡처에도 반영됩니다.
  - System Loopback 스트림 중 코어가 그 출력을 음소거하고 있을 때도 마찬가지입니다(`bluecaster-core::mute_output`).

### 오디오 재생 (`audio-render`) {#audio-playback-audio-render}

- **Windows**: WASAPI 공유 모드로 재생합니다. 샘플 레이트는 Windows가 변환합니다.
- **macOS**(`src/macos/`): `cpal` 크레이트를 사용해 Core Audio로, 장치의 현재 레이트에 맞춰 재생합니다. 샘플 레이트는 BlueCaster가 변환합니다.
- **Linux**(`src/linux/`): `pipewire` 크레이트를 사용해 PipeWire로 재생합니다. 샘플 레이트는 PipeWire가 변환합니다.
  - 장치를 선택하지 않으면 기본 출력 장치를 따라 재생합니다.
  - 헤드셋 마이크의 소리는 전용 입력 장치인 **BlueCaster Microphone**으로 보냅니다. 이 장치는 재생 스트림 자체이므로 마이크가 켜져 있는 동안에만 존재하고 드라이버가 필요 없습니다.
  - 이 장치에서 녹음하는 앱이 없는 동안에도 BlueCaster는 마이크 소리를 계속 읽어서 버립니다. 그래서 녹음을 시작한 앱은 그 시점의 소리를 받습니다.
  - 재생은 소리가 나지 않는 장치를 사용한 PipeWire 세션에서만 테스트했습니다. 사운드 카드가 있는 데스크톱에서는 아직 테스트하지 않았습니다.

### 제조사 프로토콜 (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

일부 이어폰은 제조사 앱이 이어폰 자체의 RFCOMM 서비스로 모드를 켜야만 특정 코덱이나 비트레이트를 제공합니다. 각 제조사 모듈은 BlueCaster의 연결을 통해 같은 작업을 합니다.

모듈은 `vendor-control` 크레이트에 있으며, `bluecaster-core`가 이를 `vendor`로 다시 내보냅니다. 이 크레이트에는 코덱을 전환하지 않는 모듈도 있습니다. 이런 모듈은 AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL, Bowers & Wilkins의 소음 제어, EQ, 멀티포인트 또는 배터리 잔량을 다룹니다.

모듈은 다음과 같이 대상 이어폰을 알아봅니다.

- **Device ID 레코드가 있을 때**: 레코드에 있는 제조사 ID로 판단합니다.
- **레코드가 없을 때**: 해당 제조사 이어폰에만 있는 서비스를 알리면 그 제조사의 이어폰으로 봅니다.
- **레코드에 칩 제조사의 ID가 있을 때**: vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme, Xiaomi는 Device ID에 어떤 제조사가 적혀 있든 제조사 자체 서비스가 있으면 인정합니다(`Vendor::service_over_device_id`, `Vendor::claim`). OPPO는 Device ID가 있으면 항상 Device ID를 따릅니다.
- **알려진 ID가 없을 때**: SoundPEATS, QCY, Moondrop의 코덱 전환은 **개발자 > 스트림 > 제조사**에서 **항상**을 선택해야만 켜집니다. 이때 모듈은 무엇이든 쓰기 전에 장치의 응답을 확인합니다.
- **프로브**: Device ID와 서비스 어느 쪽으로도 제조사를 알 수 없으면, 소음 제어는 일부 제조사의 모듈에 차례로 확인을 맡깁니다(`probe.rs`). 각 모듈은 아무것도 바꾸지 않는 읽기 요청을 하나 보내고, 응답이 해당 제조사의 형식일 때만 계속합니다.
- **장치 이름은 사용하지 않습니다.** 사용자가 바꿀 수 있기 때문입니다.

코어는 연결할 때마다 Device ID(`vendor::device_id_text`. 칩 제조사의 ID이면 표시함)와, 장치가 알리는 서비스로 알아낸 제조사(`vendor::makers_by_service`)를 로그에 남깁니다. 개발자 모드에서는 **무선** 탭의 장치 카드에 Device ID가 표시됩니다(`RemoteChip.device_id`). 그래서 사용자가 아직 알려지지 않은 ID를 보고할 수 있습니다.

아래 표에서 Sony부터 그 아래의 모든 모듈은 다음과 같습니다.

- 개발자 모드에서만 동작하며, 실제 헤드폰에서는 아직 시험하지 않았습니다.
- 표 아래에서 설명하는 공통 코덱 전환 단계를 사용합니다.

이 모듈들과 Huawei 모듈은 프로필에서 코덱을 직접 선택했을 때만 동작하고, 자동에서는 동작하지 않습니다.

| 제조사 | 동작 시점 | 모듈이 하는 일 |
|:-------|:----------|:---------------|
| **Huawei / Honor** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때 | 이어폰의 "음질 우선" 모드를 켜고 다시 연결합니다. 그래도 LDAC이 나오지 않으면, 원래 이 모드가 꺼져 있던 이어폰에서는 다시 끕니다 |
| **OPPO** | LHDC V5로 스트리밍할 때(직접 선택했든 자동이든) | 이어폰에 Hi-Res를 한 번 요청하고, 이어폰이 새로 알리는 내용을 읽기 위해 한 번 다시 연결합니다. 이 결과는 `device.forget_codecs`로 지울 때까지 장치의 코덱 정보(`device_codecs.json`)와 함께 보관됩니다. Hi-Res로 달라지는 것이 없으면, 원래 꺼져 있던 이어폰에서는 다시 끕니다 |
| **vivo / iQOO** | 어댑터가 LE Audio로 스트리밍할 수 있을 때 [LE Audio 확인](#le-audio-check) 전에. Device ID에 다른 제조사가 적혀 있어도 vivo 자체 서비스가 있으면 vivo로 봅니다(TWS 5 Pro의 Device ID에는 칩 제조사 Bestechnic이 적혀 있음) | 게임 모드를 켭니다. 이 이어폰은 게임 모드에서만 LE Audio를 제공하기 때문입니다. 확인에서 LE Audio를 찾지 못하면, 원래 게임 모드가 꺼져 있던 이어폰에서는 다시 끕니다. 이어폰이 BlueCaster에서 LE Audio를 사용하면 게임 모드를 켜 둡니다 |
| **Sony** | 프로필이 LDAC을 요청했는데 헤드폰이 LDAC을 알리지 않을 때 | 연결 모드를 음질 우선으로 바꾸고 다시 연결합니다. 헤드폰이 변경을 적용하느라 다시 시작할 수 있으므로 최대 15초 동안 시도합니다. 그래도 LDAC이 나오지 않으면 이전 모드로 되돌립니다 |
| **Nothing / CMF** | 프로필이 LDAC이나 LHDC V5를 요청했는데 이어폰이 그 코덱을 알리지 않을 때 | 고해상도 코덱 설정을 그 코덱으로 바꾸고 다시 연결합니다. 이어폰이 변경을 적용하느라 다시 시작할 수 있으므로 최대 15초 동안 시도합니다. 그 코덱이 없다고 알려진 모델은 건드리지 않습니다. 그래도 코덱이 나오지 않으면 이전 값으로 되돌립니다 |
| **Soundcore** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때 | Sony 모듈처럼 이어폰의 LDAC 설정을 켜고 다시 연결합니다. 그래도 LDAC이 나오지 않으면 설정을 다시 끕니다. 서비스 UUID의 마지막 자리는 모델마다 다릅니다. 그래서 UUID의 앞부분만 비교하고, 이어폰의 SDP 레코드에 있는 UUID로 엽니다 |
| **EarFun** | 프로필이 LDAC, aptX, aptX HD, aptX Adaptive 중 하나를 요청했는데 이어폰이 그 코덱을 알리지 않을 때 | 직렬 포트 서비스로 이어폰의 코덱 설정을 읽고, 그 코덱(LDAC 또는 aptX 계열)을 제공하게 하는 값을 씁니다. 이어폰은 변경을 적용하느라 다시 시작합니다. Sony처럼 스트림이 다시 연결되며, 그래도 코덱이 나오지 않으면 이전 값으로 되돌립니다. 직렬 포트 서비스는 많은 장치에 있으므로, 읽기 요청에 EarFun 형식으로 응답하지 않는 장치에는 아무것도 쓰지 않습니다 |
| **Technics** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때 | 이어폰이 알리는 모델을 읽고, 알려진 Technics 모델일 때만 계속합니다. 제어 서비스는 칩 제조사의 것이고, 다른 제조사의 이어폰은 같은 명령을 다른 용도로 쓰기 때문입니다. 그런 다음 연결 모드를 LDAC이 포함된 모드로 바꿉니다. 멀티포인트 설정은 읽기만 합니다. 장치 세 대가 허용되어 있으면 아무것도 쓰지 않습니다 |
| **Edifier** | 프로필이 LDAC을 요청했는데 헤드폰이 LDAC을 알리지 않을 때 | Edifier 자체 서비스(또는 직렬 포트 서비스)로 LDAC 설정을 켭니다. Edifier의 두 가지 패킷 형식을 모두 지원합니다. 설정을 켜면 헤드폰이 LDAC만 받을 수 있으므로, LDAC이 나오지 않으면 설정을 다시 끕니다 |
| **Audio-Technica** | 프로필이 LDAC을 요청했는데 헤드폰이 LDAC을 알리지 않을 때 | Realtek 칩을 쓰는 모델에서 코덱 우선 설정을 LDAC으로 바꿉니다. 그래도 LDAC이 나오지 않으면 이전 설정으로 되돌립니다. 다른 칩을 쓰는 모델에서는 읽기만 합니다 |
| **UGREEN** | 프로필이 LDAC을 요청했는데 헤드폰이 LDAC을 알리지 않을 때 | 직렬 포트 서비스로 Hi-Res 설정을 켭니다. 단, 먼저 읽은 상태의 체크섬이 올바를 때만 켭니다. 설정을 되돌릴 때, 헤드폰이 듀얼 연결과 게임 모드를 껐다면 이 둘도 다시 켭니다 |
| **Cambridge Audio** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때 | 이어폰에서 사용하도록 설정된 코덱 목록을 읽은 뒤, Cambridge Audio 자체의 GAIA vendor id로 LDAC을 목록에 추가합니다. 원래 있던 코덱은 제거하지 않습니다. 이 이어폰은 LDAC을 켜면 멀티포인트가 꺼집니다. 모듈은 멀티포인트 설정을 쓰지 않습니다. LDAC이 나오지 않으면 LDAC만 다시 제거합니다 |
| **FiiO** | 프로필이 LDAC, aptX, aptX HD, AAC 중 하나를 요청했는데 수신기가 그 코덱을 알리지 않을 때 | FiiO Control은 선택하지 않은 코덱을 모두 끕니다. 그래서 모듈이 수신기의 코덱 목록에 그 코덱을 추가합니다. 원래 있던 코덱은 제거하지 않으며, 그래도 코덱이 나오지 않으면 이전 목록으로 되돌립니다. 모듈이 아는 장치 유형의 수신기만 변경하고, 나머지는 읽기만 합니다 |
| **SoundPEATS** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때. 알려진 ID가 없어 **항상**일 때만 | 직렬 포트 서비스로 LDAC 설정을 켭니다. 단, 이어폰이 알리는 펌웨어 문자열이 SoundPEATS 형식일 때만 켭니다. 멀티포인트가 켜져 있으면 아무것도 쓰지 않습니다 |
| **QCY** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때. 알려진 ID가 없어 **항상**일 때만. 어댑터의 LE 기능이 필요함(LE Audio 또는 보청기가 켜져 있어야 함) | 이어폰의 클래식 주소가 담긴 LE 광고 패킷으로 이어폰을 찾은 다음, GATT로 LDAC 설정을 켭니다 |
| **Moondrop** | 프로필이 LDAC을 요청했는데 이어폰이 LDAC을 알리지 않을 때. 알려진 ID가 없어 **항상**일 때만 | 제조사 앱의 코덱 설정을 사용해 LDAC을 켭니다. 단, 이어폰의 기능 목록에 Moondrop의 코덱 기능이 있을 때만 켭니다 |

**개발자 > 스트림 > 제조사**에서 각 모듈을 언제 쓸지(자동, 항상, 사용 안 함) 정할 수 있고, 제조사별 옵션도 설정할 수 있습니다.

새로운 모듈은 스트림에 전용 코드를 두지 않고 하나의 공통 단계에 연결됩니다. 모듈마다 `CodecSwitch`(설정으로 쓸 수 있게 되는 코덱, `ask`, `set_back`)가 있는 `Vendor` 항목을 둡니다. 스트림은 프로필에서 선택한 코덱을 다루는 첫 번째 제조사 모듈에 전환을 요청합니다. 설정을 바꿔도 나오지 않았거나 이미 설정되어 있던 코덱은 `device_codecs.json`의 `switch_asked`에 기록하므로, 연결할 때마다 헤드폰에 요청하지는 않습니다. `untested`로 표시된 모듈은 개발자 모드에서만 동작합니다.

#### 클래식 장치의 LE Audio 확인 (`le_gatt_check`) {#le-audio-check}

일부 이어폰은 LE Audio를 지원하면서도 이를 알리지 않습니다. 클래식 장치를 페어링할 때 BlueCaster가 LE 키도 받았다면, 첫 스트림을 시작하기 전에 LE Audio 지원 여부를 확인합니다.

- BlueCaster가 LE로 연결해 GATT 서비스를 읽습니다. PACS와 ASCS가 있는 장치에는 LE Audio 항목을 추가하고, 클래식 항목과 함께 하나의 장치로 저장합니다.
- 결과는 `device_codecs.json`에 기록되므로 확인은 페어링당 한 번만 합니다. 확인에 실패하면 다음 연결에서 다시 시도하며, 모두 합해 최대 3회입니다.

선택한 코덱을 쓸 수 없어 다른 코덱으로 대체될 때, 제조사 앱의 설정 때문에 그 코덱이 숨겨져 있을 수 있습니다. Device ID나 제조사 자체 서비스로 그런 제조사(`vendor::APP_HINTS`)임을 알아내면, 해당 스트림이 재생되는 동안 홈 화면에 확인할 앱이 표시됩니다. 다른 페이지에서는 코덱의 경고 표시에 앱 이름이 나옵니다. 이 안내는 제조사 프로토콜이 필요 없으며 모든 사용자에게 표시됩니다.

### 페어링 (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **링크 키**는 `link_keys.txt`에 저장됩니다.
- **Windows에서 가져오기**: 장치를 추가할 때 코어는, BlueCaster가 지금 쓰는 어댑터용으로 Windows의 Bluetooth 스택이 저장한 키를 가져올 수 있습니다.
  - 키는 `bluecaster-driver.exe windows-keys`가 읽습니다(UAC 프롬프트 한 번).
  - BlueCaster에 이미 있는 키는 그대로 유지됩니다.
  - 가져온 오디오 장치는 Windows에서 쓰던 이름으로 저장됩니다.
- **개발자 모드**에서는 장치의 링크 키와 그 장치가 알리는 SDP 서비스를 볼 수 있습니다.

#### 키 파일 암호화 {#key-file-encryption}

- `pairing\`의 키 파일(링크 키, LE 본딩 정보, 조정 세트, Windows에서 가져온 LE 키, 교체된 Windows 키)은 DPAPI로 Windows 사용자별로 암호화됩니다(`win-sys::dpapi`).
- 다른 사용자는 읽을 수 없고, 다른 PC에 복사해도 읽을 수 없습니다.
- 이전 버전의 평문 파일은 읽은 뒤 암호화해서 다시 씁니다.
- Linux와 macOS에서는 데스크톱의 키링이나 macOS 키체인에 저장된 키로 이 파일들을 암호화합니다(`os-host::secret_store`). 키링이 없는 Linux에서는 파일이 평문으로 남지만 해당 사용자만 읽을 수 있습니다.
- 복호화할 수 없는 파일은 `<name>.undecryptable`로 남겨 두고, 해당 장치는 다시 페어링합니다.
- BTstack의 LE TLV는 BlueCaster가 직접 보관합니다(`bt-store`의 `TlvFile`, 내용은 `btstack_tlv_windows`가 쓰던 것과 같음).
- 복원할 때 관리자 권한 도우미가 읽는 `keys_for_windows.json`은 평문으로 남습니다. 도우미가 다른 관리자로 실행될 수 있기 때문입니다. 이 파일은 도우미가 끝나면 삭제됩니다.

### 오디오 인코더 {#audio-encoders}

| 인코더 | 라이브러리 | 비트레이트 | 특징 |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (AOSP 인코더의 C 포팅) | 400/500/900/1000 kbps (낮음/중간/중상/높음), 싱크가 알리는 최대값 이하, ABR 160–400 kbps | 16/24비트, 5 ms 프레임, 2바이트 미디어 페이로드 헤더, RTP 헤더. 싱크가 알리면 저지연 지원 (20 ms 대신 10 ms마다 인코딩. ABR이 꺼져 있으면 아래 대기열 보호도 적용) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | 높음/중간/낮음 (HQ/SQ/MQ) 모드, ABR |
| aptX Adaptive | aptx-adaptive (AKS-Logic/aptx-adaptive-linux의 순수 Rust 인코더, MIT) | 높음 427 kbps, 저지연 265 kbps (R2 싱크: 270). ABR은 364/318 (R2: 270/204)까지 낮춤 | 48 kHz 스테레오(선택했고 R2 싱크가 96 kHz를 알리면 높음에서 96 kHz: 646/340/255 kbps), 24비트. 미디어 패킷당 코덱 패킷 하나, BlueCaster 자체 RTP 헤더. 높음에서 ABR. 자동은 LHDC V5와 LDAC 다음으로 선택 |
| Opus | libopus 1.6.1 | 256 kbps (스테레오, 모노는 절반) | Android의 A2DP Opus: 48 kHz, 20 ms 프레임(싱크가 10 ms만 지원하면 10 ms), 미디어 페이로드에 맞춘 상한이 있는 constrained VBR, 패킷당 프레임 하나, 1바이트 미디어 페이로드 헤더, RTP 헤더 |
| SSC | ssc-enc (오픈 소스 SSC 인코더, libopus 1.1의 CELT 기반) | 192 kbps (96 kHz: 584). ABR은 128/88 (96 kHz: 291/152)까지 낮춤. 무제한 플래그가 없는 싱크로는 최대 128 | Samsung Scalable / Seamless Codec: 44.1/48 kHz 16비트, 48 kHz 24비트, 96 kHz 24비트, 스테레오. 864샘플 프레임, 비트레이트를 알리는 4바이트 헤더. 패킷당 프레임 하나(291 kbps와 152 kbps에서는 둘), 미디어 페이로드 헤더 없음, RTP 헤더(타임스탬프는 패킷 수를 셈) |
| aptX HD | libopenaptx | 529/576 kbps | 24비트 입력, 고정 비트레이트, RTP 헤더 |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | 16비트 스테레오, RTP 헤더 없음 |
| aptX LL | libopenaptx | 352/384 kbps | 약 32 ms 지연, RTP 헤더 없음, 패킷 ≤ 약 7.5 ms |
| AAC | fdk-aac | 최대 256 kbps (싱크가 알리는 비트레이트 이하) | AAC-LC, LATM 전송 |
| SBC XQ | 같은 SBC 인코더 | 약 385/505/552 kbps | 듀얼 채널, 44.1 / 48 kHz에서 비트풀 47 / 43 (높음). 싱크의 SBC가 듀얼 채널과 비트풀 29 이상을 허용할 때만 사용(이때 비트풀은 PipeWire처럼 싱크의 최대값으로 제한). SBC의 스트림 엔드포인트, 미디어 페이로드 헤더, RTP 헤더를 공유 |
| SBC | Bluedroid 인코더의 Rust 포팅 | 최대 약 345 kbps | A2DP 필수 기본 코덱. C 인코더와 비트 단위로 일치 (모든 구성에서 테스트) |
| FastStream | 같은 SBC 인코더 | 198/216 kbps (44.1/48 kHz) | CSR 벤더 코덱, 음악 방향만 (음성 백채널 없음): SBC joint stereo bitpool 29, 프레임을 72바이트로 패딩, 패킷당 3개, 미디어 페이로드 헤더와 RTP 헤더 없음 (PipeWire와 동일). 자동에서는 선택되지 않음 |
| LC3 | liblc3 | 채널당 32–124 kbps | LE Audio: 16/24/32/48 kHz, 16비트, 7.5 또는 10 ms 프레임, 채널당 프레임 하나, RTP 헤더 없이 등시성 채널로 전송 |
| LC3 LL | 같은 LC3 인코더 | 채널당 64–124 kbps | 32/48 kHz 저지연 프리셋: 헤드셋이 GMAP을 지원하면 GMAP 프리셋, 아니면 BAP 프리셋 |
| 게임 모드 | le-game-codec | 스테레오 328 kbps 또는 이어폰 한쪽당 138 kbps | LE Audio, 48 kHz: 5 ms 스테레오 프레임 또는 이어폰 한쪽당 6.25 ms 프레임. 개발자 모드 전용이며 자동에서는 선택되지 않음 |

#### LHDC V5 대기열 보호 {#lhdc-v5-queue-guard}

저지연이 켜져 있고 ABR이 꺼져 있을 때 적용됩니다.

- **시작**: 인코더는 500 kbps로 시작하고, 처음 낮출 때까지 안정된 상태가 10초 이어질 때마다 한 단계 올립니다.
- **낮추기**: 전송 대기열의 패킷이 1초 평균 12개 이상인 동안 인코더는 비트레이트를 한 단계 낮춥니다(1000, 900, 500 kbps 순, 최소 2 s 간격).
- **올리기**: 낮춘 뒤에는 안정된 상태가 20초 이어지면 한 단계 올립니다.
- **대기 늘리기**: 올린 단계가 30 s를 버티지 못하면 대기 시간이 두 배가 되며, 최대 10분까지 늘어납니다. 올린 단계가 유지되면 대기 시간은 다시 20 s가 됩니다.

#### LHDC V5 ABR {#lhdc-v5-abr}

- **단계**: Android의 단계와 같은 160~400 kbps(96 kHz와 192 kHz에서는 256~400).
- **낮추기**: Android와 같습니다. 패킷을 4개 보낼 때마다 평균 전송 대기열이 0보다 크면 비트레이트를 가장 낮은 단계로 낮춥니다.
- **스트림 시작**: 스트림의 처음 3초 동안은 대기열 평균이 4패킷 이상일 때만 비트레이트를 낮춥니다.
- **올리기**: BlueCaster 고유의 방식입니다. Android는 단계마다 3000패킷(약 1분)을 기다립니다. BlueCaster는 대기열이 비어 있는 5초마다 한 단계씩 올립니다.
- **다시 시도**: 대기열이 밀렸던 단계는 SBC와 같은 대기 후 다시 시도합니다. 처음에는 10초이고, 그 단계에서 새로 밀릴 때마다 두 배가 되며, 최대 2분입니다.

#### 확장 ABR {#extended-abr}

개발자 모드, `abr_extended`.

- **LHDC V5**:
  - 400 kbps 위로 인코더의 비트레이트(480 / 500, 900, 1000 kbps)에 맞춘 단계가 더 생깁니다. 싱크의 최대값과 MTU로 제한됩니다.
  - ABR은 여전히 400 kbps에서 시작합니다.
  - 400 kbps 위에서는 대기열이 1초 평균 12패킷 이상이면 한 단계 낮추고, 다음 낮추기는 1초를 기다립니다.
  - 400 kbps 위에서는 올릴 때 대기열에 패킷이 3개까지 있어도 허용합니다.
  - 이 비트레이트에서는 그보다 짧은 밀림이 정상이므로 정체로 세지 않습니다.
  - 400 kbps 이하에서는 여전히 Android처럼 가장 낮은 단계로 낮춥니다.
- **LDAC**: libldac의 ABR을 유지하면서 자체 올리기를 더합니다.
  - 대기열이 비어 있는 1초마다 사다리(MQ, 396, 492 kbps, SQ, HQ)를 한 단계씩 올립니다.
  - 정체를 SBC와 같은 방식으로 기억합니다.

#### 인코더 인터페이스 {#encoder-interface}

- 모든 인코더는 `codec::Encoder` 트레이트를 구현합니다. 각 인코더는 PCM 형식과 한 번 호출할 때 소비하는 프레임 수를 밝히고, 코덱 프레임을 반환합니다. 코덱을 추가하는 방법은 [개발자 노트](../codec-dev)를 참고하세요.
- libopenaptx는 스테레오 샘플 4개 단위의 packed 24-bit little-endian PCM을 입력으로 받습니다.
  - aptX 래퍼는 16비트 또는 32비트 샘플을 이 형식으로 변환합니다.
  - 모노 입력은 양쪽 채널에 복제합니다.

## 벤더 코덱 정보 요소 {#vendor-codec-information-elements}

비표준 코덱은 AVDTP에서 Vendor Specific으로 등록됩니다.

| 코덱 | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) 또는 Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC와 SBC는 A2DP 사양에 정의된 표준 A2DP 코덱 ID를 사용합니다.

### 요소 크기와 구성 {#element-sizes-and-layout}

코덱 정보 요소 크기 (6바이트 vendor/codec ID 포함):

- **aptX**: 7바이트 (바이트 6 = 샘플링 속도 / 채널 모드)
- **aptX HD**: 11바이트 (바이트 6은 aptX와 동일, 예약 바이트 4개 추가). 스테레오 필수
- **aptX LL**: 8바이트, 싱크가 확장("new caps") 플래그를 설정하면 17바이트.
  - BlueCaster는 aptX LL 엔드포인트를 하나만 등록하고, 싱크가 쓴 vendor ID로 스트림을 구성합니다.
- **LHDC V5**: 11바이트 (Android `a2dp_vendor_lhdcv5_constants.h`). 스테레오만 지원.
  - 바이트 6: 샘플링 속도(0x20 44.1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - 바이트 7: 비트 심도(0x04 16-bit, 0x02 24-bit)와 싱크의 최소/최대 비트레이트 제한
  - 바이트 8: 코덱 하위 버전(0x01 = V5 ver.1)과 0x10 = 5 ms 프레임
  - 바이트 9-10: 선택 기능(low latency, lossless, JAS, AR, META)
  - LHDC V5 설정에서 저지연이 켜져 있고 싱크가 이를 알리면 BlueCaster는 저지연을 요청합니다(바이트 9, 0x40). 다른 기능은 제공하지 않습니다.
  - 싱크의 비트레이트 제한은 Android와 마찬가지로 구성에 그대로 반영되고 인코더에 적용됩니다.
  - 미디어 패킷에는 2바이트 페이로드 헤더가 포함됩니다: frame count << 2 (지연 비트 0)와 시퀀스 번호.
- **FastStream**: 8바이트 (PipeWire `a2dp_faststream_t`).
  - 바이트 6: 방향(0x01 sink = 음악, 0x02 source = 음성)
  - 바이트 7: 하위 니블은 sink 속도(0x2 44.1k, 0x1 48k), 상위 니블은 source 속도(0x2 16k)
  - BlueCaster는 음악 방향만 제공하고 구성합니다.
- **Opus**: 7바이트 (Android `a2dp_vendor_opus_constants.h`).
  - 바이트 6: 비트 2..0은 채널 모드(0x01 모노, 0x02 스테레오, 0x04 듀얼 모노), 비트 4..3은 프레임 길이(0x08 10 ms, 0x10 20 ms), 비트 7은 48 kHz
  - BlueCaster는 모노와 스테레오, 10 ms와 20 ms를 제공하고, 20 ms 스테레오로 구성합니다(모노는 모노 입력이고 싱크가 모노를 지원할 때만).
  - 미디어 패킷에는 1바이트 페이로드 헤더(하위 4비트에 frame count 1) 뒤에 Opus 패킷 하나가 담깁니다.
- **aptX Adaptive**: 40바이트.
  - BTstack의 기능 이벤트는 싱크의 코덱 정보를 30바이트로 자르지만, BlueCaster가 사용하는 값은 모두 그 안에 있습니다.
  - SET_CONFIGURATION: 48 kHz, source type 2(호스트 인코더: 재생 타이밍은 싱크가 직접 맞춤), 스테레오.
  - R1 싱크에는 싱크가 보낸 목표 지연 바이트를 그대로 돌려주되, LL0은 80 ms 이상으로 올리고 HQ 지연이 0이면 200 ms로 바꿉니다.
  - R2 싱크에는 소스 자체의 R2 블록을 보냅니다.

### RTP 헤더 {#rtp-header}

**RTP 사용 여부**:

| RTP 헤더 | 코덱 |
|:---------|:-----|
| 12바이트 RTP 헤더 | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| RTP 헤더 **없음**(Android 및 PipeWire와 마찬가지). L2CAP MTU 전체를 aptX 프레임에 사용 | aptX, aptX LL, FastStream |
| BlueCaster 자체의 12바이트 RTP 헤더(BTstack은 붙이지 않음) | aptX Adaptive |

**aptX Adaptive**는 미디어 패킷 하나에 코덱 패킷 하나를 BlueCaster 자체 RTP 헤더 뒤에 담아 보냅니다.

- 페이로드 타입 96
- 시퀀스 번호는 패킷마다 +1
- 타임스탬프 = 패킷의 채널당 샘플 수(시계 값이 아님)
- SSRC = 싱크의 지연 모드(HQ 0x000000A3, LL 0x000000A1)
- 페이로드는 16비트 워드 단위로 바이트 순서를 바꿉니다.
- HQ 패킷은 656바이트(12 ms), LL 패킷은 348바이트(10 ms)입니다.

## 설정과 파일 {#settings-and-files}

모든 데이터는 설정 폴더에 저장됩니다. 설정 폴더는 Windows에서는 `%APPDATA%\BlueCaster`, Linux에서는 `~/.config/bluecaster`(또는 `$XDG_CONFIG_HOME/bluecaster`), macOS에서는 `~/Library/Application Support/BlueCaster`입니다. `BLUECASTER_CONFIG_DIR` 환경 변수로 다른 폴더를 지정할 수 있습니다.

| 경로 | 내용 |
|:-----|:-----|
| `settings.json` | 앱 설정 (`schema_version` 포함). 알 수 없는 키는 유지됨 |
| `ui-state.json` | 다음 실행 때도 유지되는 창 상태: **나중에**로 미룬 업데이트, **지원되는 코덱만 표시** 선택, 닫은 알림 |
| `profiles.json` | 프로필 |
| `eq_presets.json` | 저장된 이퀄라이저 프리셋(모든 장치 공용) |
| `devices\devices.txt` | 알려진 장치 |
| `devices\le_audio_devices.txt` | LE Audio: 장치 목록의 LE Audio 항목 |
| `devices\play_record.json` | 각 장치가 문제없이 재생한 시간(코덱 및 어댑터 모델별). 장치 보고를 요청할지 판단하는 데 쓰며 PC에만 보관됨 |
| `devices\le_audio_sets.txt` | LE Audio: 저장된 장치의 조정 세트(구성원 주소만 저장하며, 한 쌍의 이어폰은 장치 하나로 취급) |
| `devices\device_codecs.json` | 각 클래식 장치가 마지막으로 연결했을 때 제공한 내용 (그리고 OPPO 이어폰에 Hi-Res를 요청했는지, LE Audio 지원을 확인했는지, 제조사 설정을 바꿔도 나오지 않은 코덱이 무엇인지) |
| `pairing\link_keys.txt` | 링크 키: v1이나 2.0.x에서 페어링한 헤드폰은 다시 페어링하지 않고 다시 연결됨 |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: LE 본딩 정보(GATT 서버가 유지하는 CCC 값 포함)와 조정 세트 |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Windows에서 가져온 LE 키(스택이 추가할 때까지)와 **원래 드라이버 복원**이 교체한 Windows의 키 |
| `adapters\adapter_caps.json` | 스택이 각 어댑터에 대해 알아낸 내용 (LE Audio 지원, 주소, HCI 버전, Windows에서의 이름, Linux와 macOS에서는 USB 일련 번호도 포함) |
| `adapters\driver\<instance id>.json` | BlueCaster가 드라이버를 변경한 각 어댑터의 이전 드라이버 |
| `firmware\` | 펌웨어 파일 (`*.bin`, `*.hcd`, `ibt-*`. Intel 파일은 linux-firmware의 배치처럼 `firmware\intel\`에도 둠). 이전 버전이 설정 폴더에 그냥 두었던 파일은 이곳으로 옮겨짐 |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | 코어, 창, 드라이버 도우미의 로그. 하루에 폴더 하나(UTC). 가려지지 않음 |
| `hci_<date>_<time>.pklg` | 직접 시작한 HCI 캡처(진단). 진단 패키지에는 오디오, 주소, 이름, 페어링 키, 키보드·마우스 입력이 가려진 캡처만 포함됨 |
| `logs\hci\*.pklg` | HCI 캡처: 스트림이 실패하거나 연결이 끊겼을 때 기록되는 플라이트 레코더의 캡처(최신 10개) |
| `logs\probe\` | 칩 프로브와 칩 스크립트 보고서 (최신 10개) |
| `logs\crash\` | 충돌 보고서: 충돌마다 텍스트 파일, Windows에서는 미니덤프(`*.dmp`)도 저장 (프로그램별 최신 5개) |
| `logs\bundles\*.zip` | 진단 패키지 (최신 3개) |
| `backup\v1\` | v2를 처음 시작할 때 한 번 만드는 v1 설정 사본 |
| `backup\v2\` | 3.0.0을 처음 시작할 때 한 번 만드는 2.0.x 설정과 페어링 사본 |
| `backup\profiles-before-codecs.json` | 코덱 화면이 한 장치의 여러 프로필을 하나로 합치기 전의 `profiles.json` (한 번만 기록됨) |

### 그 밖의 폴더 {#other-folders}

- **프로그램 폴더**: `%LOCALAPPDATA%\BlueCaster\`. 세 프로그램, 제거 프로그램, `licenses\`(`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`)가 들어 있습니다.
- **펌웨어 다운로드 캐시**: `%TEMP%\bluecaster-cache`.

### 이전 버전에서 업그레이드 {#upgrading-from-earlier-versions}

- v1과 2.0.x 때부터 있던 파일은 형식이 그대로입니다.
- 2.0.x는 `%APPDATA%\A2DPWB`를 썼습니다. 3.0.0은 처음 시작할 때 이 폴더의 이름을 바꾸고 파일을 위 폴더로 나누어 옮깁니다.

## 빌드 시스템 {#build-system}

- 프로그램은 **Cargo**로 빌드하며 CMake가 필요 없습니다.
  - 각 `-sys` 크레이트는 `build.rs`에서 `extern/`의 git 서브모듈에 있는 C 라이브러리를 MSVC로 컴파일합니다.
  - CMake로 빌드하는 것은 개발자 도구 `tools/a2dp_decode`뿐입니다.
- **타사 도구용 TypeScript 타입**: `cargo test -p ipc export_bindings`가 Rust 타입에서 IPC 프로토콜의 TypeScript 타입을 생성해 `crates/platform/ipc/bindings`에 둡니다.
- **언어 파일**(`app/lang/*.json`): 창과 코어의 트레이 메뉴가 함께 씁니다.
- **릴리스**: `installer/build-release.ps1`이 설치 프로그램(Inno Setup, `installer/BlueCaster.iss`), 포터블 zip, 심볼 zip, 업데이터 매니페스트를 만듭니다. macOS에서는 `packaging/macos/build-bundle.sh`가 앱 번들과 `.dmg`를 만듭니다. Linux에서는 `packaging/linux/build-deb.sh`가 Debian 패키지 두 개를 만듭니다. `bluecaster-core`에는 코어와 도우미 프로그램이, `bluecaster`에는 창이 들어 있습니다. 데스크톱 환경이 없는 컴퓨터에는 `bluecaster-core`만 있으면 됩니다. [빌드](building)를 참고하세요.

## 중요 고려 사항 {#important-considerations}

- **어댑터 호환성**: Realtek(가장 많이 테스트됨), CSR, Intel, Broadcom, MediaTek 등([검증된 하드웨어](hardware)).
  - Realtek 어댑터와 부트로더 모드의 Intel 어댑터는 시작 시 펌웨어 업로드가 필요합니다.
  - 일부 어댑터는 펌웨어 때문에 낼 수 있는 비트레이트가 제한됩니다.
  - USB Bluetooth 5.0 이상 어댑터는 일반적으로 LDAC에서 잘 작동합니다.
- **두 번째 어댑터 권장**: 내장 Bluetooth는 Windows용으로 유지하고, BlueCaster에는 전용 USB 어댑터를 사용하세요.
- **자동 코덱 선택 우선순위**(음질 순, issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05, SSC는 직접 선택한 경우에만 사용합니다.
