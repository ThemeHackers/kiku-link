---
title: 설치
layout: default
parent: 홈
nav_order: 1
---

# 설치
{: .no_toc }

## 목차
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 준비 사항 {#prerequisites}

- **Windows 10 / 11** (x64 또는 ARM64)
- **BlueCaster용 USB Bluetooth 어댑터.** 별도의 동글을 권장합니다. USB 방식의 내장 어댑터도 쓸 수 있지만, 그동안 Windows에서는 Bluetooth를 쓸 수 없습니다([2단계](#winusb) 참고).

BlueCaster가 WinUSB 드라이버를 직접 할당하므로 [Zadig](#zadig)는 필요하지 않습니다.

Linux나 Mac을 사용하시나요? [Linux](#linux) 또는 [macOS](#macos)를 참고하세요. 두 시스템 모두 실험적으로 지원합니다.

## BlueCaster 설치 {#installing-bluecaster}

각 [릴리스](https://github.com/SeiyaFunaokaJP/BlueCaster/releases)는 같은 파일을 두 가지 형식으로 제공합니다.

| | 설치 프로그램 | 포터블 |
|:--|:--|:--|
| 파일 (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| 파일 (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| 시작 방법 | 시작 메뉴 항목 **BlueCaster** | 원하는 위치에 압축을 풀고 `bluecaster.exe` 실행 |
| 업데이트 | **설정 > 업데이트 > 지금 업데이트** | 앱이 알려 주기만 함 |
| 프로그램 위치 | `%LOCALAPPDATA%\BlueCaster\` | 압축을 푼 위치 |

- 설치 프로그램은 관리자 권한이 필요 없으며, 제거 프로그램도 함께 설치합니다.
- 포터블 버전은 `bluecaster.exe`, `bluecaster-core.exe`, `bluecaster-driver.exe`를 같은 폴더에 두어야 합니다.
- 두 형식 모두 설정, 프로필, 링크 키, 펌웨어를 `%APPDATA%\BlueCaster`에 저장하므로 서로 바꿔 쓸 수 있습니다.

{: .warning }
제거할 때 **사용자 데이터 삭제**를 끄지 않으면 `%APPDATA%\BlueCaster`도 삭제됩니다.

v1이나 2.0.x(A2DP Windows Bridge)에서 업그레이드하시나요? 이전 버전이 설치된 상태에서 설치 프로그램을 실행하세요. 설정과 페어링이 그대로 이어집니다([자세히](upgrading#from-v1)).

## 1단계: 첫 실행 설정 {#first-run}

USB Bluetooth 어댑터를 꽂고 BlueCaster를 시작하세요. **설정 마법사**가 4단계로 첫 연결까지 안내합니다.

- 마법사는 오디오 장치가 아직 없거나, WinUSB가 설치된 어댑터가 없을 때 열립니다.
- **나중에 설정**을 누르면 나머지 단계를 건너뜁니다. **설정 > 고급 > 설정 마법사 실행**으로 마법사를 다시 열 수 있습니다.

### 1. 어댑터 선택 {#1-choose-the-adapter}

- 원하는 어댑터가 없으면 꽂은 다음 **새로 고침**을 누르세요.
- **지원되지 않음**으로 표시된 어댑터는 선택할 수 없습니다.

### 2. 드라이버 및 펌웨어 {#2-driver-and-firmware}

**이 어댑터 설정**을 누르면 어댑터의 드라이버를 WinUSB로 바꾸고([2단계](#winusb)), 필요한 Realtek 펌웨어를 다운로드합니다([펌웨어](#firmware)). Windows가 관리자 권한을 요청합니다.

{: .warning }
Windows에서 이 어댑터로 페어링한 장치(키보드, 마우스 등)는 BlueCaster가 어댑터를 쓰는 동안 Windows에서 작동하지 않습니다. **이 어댑터 설정**을 누르면 그 목록을 먼저 보여 주며, **취소**를 누르면 그대로 쓸 수 있습니다. 전용 USB 수신기를 쓰는 장치는 영향을 받지 않습니다.

### 3. 오디오 장치 찾기 {#3-find-your-audio-devices}

1. 오디오 장치를 페어링 모드로 전환합니다. 검색이 자동으로 시작됩니다.
2. 장치 옆의 **연결**을 누릅니다. 또는 주소를 입력하고 **사용**을 누릅니다.
3. BlueCaster가 코덱을 자동(장치가 지원하는 최적의 코덱)으로 설정해 장치를 저장하고 연결합니다.

- **장치 추가**를 누르면 현재 장치의 연결을 끊고 다른 장치를 검색합니다.
- **Windows 페어링 가져오기**를 누르면 Windows에서 이 어댑터로 페어링한 장치를 가져옵니다([3단계](#headphones)).
- 장치가 없어도 **다음**을 누를 수 있습니다. 장치는 나중에 **오디오 장치**에서 추가할 수 있습니다.

#### 가상 케이블 {#virtual-cables}

새 장치의 출력 소스와 마이크용 케이블은 설치된 케이블에 따라 BlueCaster가 고릅니다([자세히](usage#microphone-cables)).

| 케이블 | 권장 용도 | 설정 마법사에서 |
|:--|:--|:--|
| Hi-Fi Cable | 소리(지연이 가장 적음) | **다운로드**를 누르면 VB-Audio 페이지가 열림 |
| VB-CABLE | 헤드폰 마이크 | **설치**를 누르면 VB-Audio의 패키지(1.3 MB)를 다운로드해 설치함 |

- VB-CABLE의 관리자 권한 요청이 나타나지 않으면 Windows를 다시 시작하세요.
- 나중에 케이블을 설치하면 BlueCaster가 자동으로 설정한 장치를 다시 설정합니다.

{: .note }
두 케이블 모두 VB-Audio의 도네이션웨어입니다([vb-cable.com](https://vb-cable.com/)). BlueCaster에는 VB-CABLE이 들어 있지 않으며, 기부금은 VB-Audio에 전달됩니다. 회사 등 조직에서 쓸 때는 설치마다 라이선스가 필요합니다([라이선스](https://vb-audio.com/Services/licensing.htm)).

### 4. 일반 설정 {#4-general-settings}

같은 옵션이 설정 화면에도 있습니다. 첫 설정에서는 **Windows 시작 시 실행**과 **트레이에서 시작**이 켜집니다.

## 2단계: 어댑터에 WinUSB 할당 {#winusb}

BlueCaster는 Windows에 포함된 범용 USB 드라이버인 WinUSB로 어댑터를 직접 제어합니다.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows 드라이버<br>Windows에서 어댑터 사용 가능"] -->|"이 어댑터 설정"| usb["WinUSB<br>BlueCaster에서 어댑터 사용 가능"]
    usb -->|"원래 드라이버 복원"| win
```

설정 마법사의 **이 어댑터 설정**이 이 작업을 대신합니다. 직접 하려면 **어댑터** 화면에서 **WinUSB 드라이버로 교체**를 클릭하세요.

드라이버 줄에 **다시 꽂거나 Windows 다시 시작**이 표시되면 어댑터를 뽑았다가 다시 꽂으세요(내장 어댑터라면 Windows를 다시 시작하세요). 그 전까지는 `failed to initialize WinUSB (error 50)`으로 연결에 실패합니다.

{: .warning }
WinUSB가 할당되어 있는 동안에는 Windows의 Bluetooth에서 이 어댑터를 쓸 수 없습니다. 내장 어댑터를 BlueCaster에 맡기면 드라이버를 복원할 때까지 **PC에서 Windows Bluetooth를 전혀 쓸 수 없습니다**(마우스, 키보드, 다른 오디오 장치).

### 어댑터를 Windows에 돌려주기 {#giving-the-adapter-back-to-windows}

**어댑터** 화면의 **원래 드라이버 복원**을 누르면 어댑터를 Windows Bluetooth에 돌려줍니다.

- Windows는 한 번에 Bluetooth 어댑터 하나만 사용합니다. 다른 어댑터가 켜져 있으면 장치 관리자에서 사용 안 함으로 설정하고 이 어댑터를 다시 꽂으세요.
- Windows에서 이 어댑터로 페어링했던 헤드폰은 다시 페어링하지 않아도 Windows에서 연결됩니다. BlueCaster가 새 키를 Windows에 넘겨줍니다.
- LE 장치(LE Audio)는 Windows에서 다시 페어링해야 합니다. 개발자 모드에서는 LE 키 넘겨주기도 시험해 볼 수 있습니다([고급](advanced#developer-debug)).

### 제거할 때 {#when-you-uninstall}

| 항목 | 하는 일 | 기본값 |
|:--|:--|:--|
| **원래 블루투스 드라이버 복원** | BlueCaster가 WinUSB를 할당한 모든 어댑터를 복원합니다 | 켜짐 |
| **사용자 데이터 삭제** | `%APPDATA%\BlueCaster`의 설정, 코덱, 페어링, 펌웨어를 삭제합니다 | 켜짐 |
| **VB-CABLE 제거**, **Hi-Fi Cable 제거** | 가상 케이블을 제거합니다 | 꺼짐(다른 앱에서 쓸 수 있으므로) |

- Zadig로 설정한 어댑터에는 **원래 블루투스 드라이버 복원**이 꺼진 상태로 표시됩니다. 켜면 Windows가 드라이버를 고릅니다.
- 업데이트와 자동 제거(`/S`)에서는 WinUSB와 사용자 데이터가 그대로 유지됩니다.

### Zadig 사용하기 {#zadig}

[Zadig](https://zadig.akeo.ie/)로 설치한 WinUSB 드라이버도 똑같이 작동합니다.

1. Zadig에서 **Options > List All Devices**를 선택합니다.
2. USB Bluetooth 어댑터를 선택합니다.
3. **WinUSB**를 선택하고 **Replace Driver**를 클릭합니다.

### 장치 관리자에서 직접 하기 {#device-manager}

BlueCaster 목록에 어댑터가 없거나 **어댑터** 화면의 버튼이 실패하면 장치 관리자(**시작**을 마우스 오른쪽 버튼으로 클릭)를 사용하세요. 두 작업 모두 관리자 권한이 필요합니다.

**WinUSB 드라이버로 교체**

1. **Bluetooth** 아래에서 어댑터를 찾습니다. **보기 > 연결별 장치**를 선택하면 내장 Bluetooth와 구별하기 쉽습니다.
2. 어댑터를 마우스 오른쪽 버튼으로 클릭 > **드라이버 업데이트** > **내 컴퓨터에서 드라이버 찾아보기** > **컴퓨터의 사용 가능한 드라이버 목록에서 직접 선택**
3. 장치 유형을 물으면 **범용 직렬 버스 장치**를 선택합니다.
4. **호환 가능한 하드웨어 표시**의 선택을 해제하고, 제조업체와 모델 모두 **WinUsb 장치**를 선택한 다음 **다음**을 누르고 확인합니다.
5. BlueCaster를 다시 시작하거나 **어댑터** 화면을 다시 엽니다.

**원래 드라이버로 복원**

1. **범용 직렬 버스 장치** 아래의 어댑터를 마우스 오른쪽 버튼으로 클릭 > **디바이스 제거**. Zadig로 설치한 드라이버라면 **이 장치의 드라이버를 제거하려고 했습니다**도 선택하세요.
2. 어댑터를 뽑았다가 다시 꽂습니다. Windows가 자체 드라이버를 설치합니다.
3. 어댑터에 노란색 표시가 붙으면(예: 코드 31) **드라이버 업데이트** > **내 컴퓨터에서 드라이버 찾아보기** > **컴퓨터의 사용 가능한 드라이버 목록에서 직접 선택** > **일반 Bluetooth 어댑터**를 선택합니다.

## 3단계: 헤드폰 찾기 {#headphones}

헤드폰을 페어링 모드로 전환한 다음 **오디오 장치** 화면에서 **장치 추가 > 장치 검색**을 누르세요. 검색은 30초 동안 진행됩니다. 설정 마법사에서는 장치가 연결될 때까지 검색이 계속됩니다.

### 주소 직접 입력 {#entering-the-address-by-hand}

검색으로 헤드폰을 찾지 못하면 **직접 입력:**에 Bluetooth 주소를 입력하고 **사용**을 클릭하세요. `AA:BB:CC:DD:EE:FF`나 `AABBCCDDEEFF` 같은 일반적인 형식은 모두 쓸 수 있습니다.

Windows와 페어링한 헤드폰의 주소는 **설정 > Bluetooth 및 장치**에서 장치를 클릭한 다음 **속성**에서 확인할 수 있습니다.

### Windows 페어링 가져오기 {#importing-pairings-from-windows}

Windows에서 이 어댑터로 페어링한 헤드폰은 그 페어링을 그대로 쓸 수 있습니다.

- 설정 마법사의 **Windows 페어링 가져오기**에 이런 장치가 나열됩니다. 가져온 장치는 페어링 모드 없이 연결됩니다.
- **그래도 추가**를 누르면 이런 장치를 새 장치로 다시 페어링합니다.

그 밖의 내용은 [사용법](usage)을 참고하세요.

---

## 펌웨어 (Realtek 어댑터) {#firmware}

Realtek 기반 어댑터(예: TP-Link UB500)에는 Realtek의 펌웨어가 필요합니다. CSR 어댑터는 펌웨어가 필요 없습니다. 다른 칩은 [권장 어댑터](#adapters)를 참고하세요.

{: .note }
펌웨어가 없어도 Realtek 어댑터는 열리고 정상처럼 보이지만, 연결이나 스트리밍은 실패합니다. 어댑터는 전원이 꺼질 때까지 로드된 펌웨어를 유지하므로, 파일을 지워도 다시 시작하거나 다시 꽂기 전까지는 효과가 없습니다.

### 앱에서 (안내형 다운로드) {#in-the-app-guided-download}

**어댑터** 화면과 설정 마법사에 펌웨어 상태가 표시됩니다. **펌웨어를 찾을 수 없음**이면 없는 파일의 이름도 표시됩니다. **Realtek 파일이 필요 없습니다**는 칩이 **Realtek 아님**으로 설정되어 있다는 뜻입니다.

**펌웨어 다운로드**를 누르면 linux-firmware(kernel.org)에서 파일을 다운로드하고 검사한 다음 펌웨어 폴더에 저장합니다. 이 파일들은 BlueCaster에 포함되어 있지 않으며, 요청할 때만 다운로드됩니다.

### 수동 다운로드 {#manual-download}

1. **다운로드 페이지 열기**를 누르면 [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt)가 열립니다. 칩에 맞는 펌웨어 및 config `.bin` 파일(예: `rtl8761bu_fw.bin`과 `rtl8761bu_config.bin`)을 다운로드합니다.
2. **펌웨어 폴더 열기**를 누르면 `%APPDATA%\BlueCaster\firmware`가 열립니다. 두 파일을 그 폴더에 넣습니다.

{: .note }
이 Realtek 독점 파일은 linux-firmware 프로젝트에서 배포합니다. 재배포 조건은 [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE)를 참고하세요.

### Realtek Windows 드라이버가 있는 RTL8761B {#rtl8761b-with-realteks-windows-driver}

Realtek Windows 드라이버가 설치되어 있으면 RTL8761B 어댑터(예: TP-Link UB500)는 다운로드할 필요가 없습니다. BlueCaster가 드라이버의 펌웨어를 사용합니다.

펌웨어 폴더의 파일을 대신 불러오려면 어댑터의 펌웨어 영역에서 **사용자 지정 펌웨어 사용**을 선택하세요. **드라이버 펌웨어 사용**을 선택하면 다시 돌아갑니다.

### 다른 제조사 {#other-vendors}

다른 제조사의 어댑터에는 펌웨어를 어디서 가져오는지 태그로 표시됩니다.

| 태그 | 제조사 | 참고 |
|:--|:--|:--|
| **MediaTek 드라이버에서** | MediaTek | 제조사의 Windows 드라이버를 제거하지 마세요 |
| **Qualcomm 드라이버에서** | Qualcomm | 제조사의 Windows 드라이버를 제거하지 마세요 |
| **Wi-Fi 드라이버에서** | Marvell | Wi-Fi를 켜 두세요 |
| **펌웨어 폴더에서** | Intel | [Intel 자세히](#intel-details) 참고 |
| **선택 사항** | Broadcom | [Broadcom 자세히](#broadcom-details) 참고 |
| **필요 없음** | CSR, Barrot, Actions, Realtek RTL8761C | |

펌웨어를 로드한 뒤에는 태그가 **로드됨** 또는 **로드 안 됨**으로 바뀝니다.

### Bluetooth 칩 설정 {#bluetooth-chip-setting}

**어댑터** 화면의 **Bluetooth 칩** 목록에서 BlueCaster가 Realtek 펌웨어를 업로드할지 정합니다.

| 선택 | 의미 |
|:-----|:-----|
| **자동** (기본값) | 알려진 Realtek 어댑터에는 해당 칩을 선택합니다. 그 밖의 어댑터에는 Realtek 펌웨어를 업로드하지 않습니다 |
| **Realtek 아님** | Realtek 펌웨어를 업로드하지 않습니다 |
| **RTL8761BU**, **RTL8822CU**, ... | 자동이 인식하지 못하는 Realtek 어댑터(OEM 제품 등)에 사용합니다 |
| **Custom** | 칩 자체 파일 대신 펌웨어 폴더의 `custom_fw.bin`과 `custom_config.bin`을 업로드합니다. 자동으로 인식되는 Realtek 어댑터에서만 사용할 수 있습니다 |

{: .warning }
Realtek이 아닌 어댑터에는 Realtek 칩이나 **Custom**을 선택하지 마세요. 어댑터가 시작되지 않을 수 있습니다.

---

## 권장 어댑터 {#adapters}

LDAC 같은 고비트레이트 코덱에는 USB Bluetooth 5.0 이상 어댑터가 가장 좋습니다. 사용자가 시험한 어댑터와 헤드폰은 [검증된 하드웨어](hardware)에 있습니다.

| 칩셋 | 제품 예 | 펌웨어 | 참고 |
|:-----|:--------|:-------|:-----|
| Realtek | TP-Link UB500, RTL8761BU | Realtek 드라이버에서 읽거나 [다운로드](#firmware) | 가장 많이 테스트됨 |
| Realtek | RTL8852BD(`0BDA:B853`), RTL8852BT | Realtek의 Windows 드라이버에서 읽거나, 로그에 표시된 파일 | 아직 실제 하드웨어에서 테스트하지 않음 |
| Realtek | RTL8922A (`0BDA:D922`) | Realtek의 Windows 드라이버에서 읽거나, 로그에 표시된 파일 | LE Audio를 포함해 작동 |
| Realtek | RTL8761C 동글(ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | 필요 없음 | 바로 작동 |
| Realtek | RTL8922D | – | 미지원([지원 추가 돕기](chip-support)) |
| CSR | CSR8510 동글 | 필요 없음 | 바로 작동 |
| Barrot | Bluetooth 5.3 / 5.4 / 6.0 동글(`33FA:0001`, `33FA:0010`, `33FA:0012`) | 필요 없음 | 지금까지 사용자 보고 2건 |
| Barrot | Bluetooth 6.0 동글(`33FA:0013`, `33FA:0014`) | 필요 없음 | 아직 실제 하드웨어에서 테스트하지 않음 |
| Marvell | Microsoft Surface Pro / Surface Book(88W8897) | Wi-Fi 드라이버에서 읽음: Wi-Fi를 켜 두세요 | 아직 실제 하드웨어에서 테스트하지 않음 |
| Actions | ATS2851 동글(`10D7:B012`) | 필요 없음 | 아직 실제 하드웨어에서 테스트하지 않음 |
| Broadcom | ASUS BT400(BCM20702), 그 밖의 BCM20702 / BCM20703 / BCM43142 | 선택 사항인 패치([자세히](#broadcom-details)) | 패치 없이도 작동 |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc`([자세히](#intel-details)) | Intel 드라이버에서 파일을 읽는 기능은 아직 실제 하드웨어에서 테스트하지 않음 |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902(AMD RZ717, RZ738, RZ616, RZ608) | MediaTek 드라이버의 `BT_RAM_CODE_MT*_hdr.bin`, 또는 linux-firmware `mediatek/` | MT7927, MT7920, MT7902는 아직 실제 하드웨어에서 테스트하지 않음 |
| MediaTek | MT7663 | MediaTek 드라이버의 패치 파일, 또는 로그에 표시된 파일 | 아직 실제 하드웨어에서 테스트하지 않음 |
| Qualcomm | WCN785x(FastConnect 7800) | Qualcomm 드라이버에서 읽거나, linux-firmware `qca/` | 마이크를 포함해 작동. 지금까지 사용자 보고 1건 |
| Qualcomm | QCA61x4, QCA9377, WCN6855(FastConnect 6900) | Qualcomm 드라이버에서 읽거나, linux-firmware `qca/` | 아직 실제 하드웨어에서 테스트하지 않음 |
| Qualcomm Atheros | AR3012 등 AR30xx(구형 노트북) | Qualcomm Atheros 드라이버에서 읽거나, 로그에 표시된 파일 | 아직 실제 하드웨어에서 테스트하지 않음 |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | 미지원([지원 추가 돕기](chip-support)) |

linux-firmware에서 가져온 파일이나 로그에 표시된 파일은 펌웨어 폴더에 넣으세요.

### 여러 어댑터 중에서 고르기 {#choosing-between-several-adapters}

**설정 마법사**에서 여러 어댑터 중 하나를 선택했다면 BlueCaster는 그 어댑터를 사용합니다. 선택하지 않았다면 WinUSB가 설치된 어댑터 중 처음 찾은 어댑터를 사용합니다. 다른 어댑터를 쓰려면 **어댑터** 화면에서 그 어댑터 카드의 **이 어댑터 사용**을 누르세요.

### Broadcom 자세히 {#broadcom-details}

- Broadcom의 Windows 드라이버가 설치되어 있으면 BlueCaster가 그 드라이버의 패치를 업로드합니다. 펌웨어 폴더에 PatchRAM `.hcd`가 있으면 이 파일이 우선합니다.
- 패치 적용에 실패하면 BlueCaster가 어댑터를 다시 꽂으라고 안내하고, 그 뒤로는 패치를 건너뜁니다.
- 드라이버의 패치는 아직 실제 하드웨어에서 테스트하지 않았습니다.

### Intel 자세히 {#intel-details}

- 콜드 부팅 뒤에는 로그에 표시된 `ibt-*.sfi`와 `ibt-*.ddc` 파일이 필요합니다.
- Intel의 Windows 드라이버가 설치되어 있으면 BlueCaster가 드라이버에서 이 파일을 읽습니다. 설치되어 있지 않으면 linux-firmware `intel/`의 파일을 펌웨어 폴더에 넣으세요.
- 7260 / 3160 / 7265 / 3165 / 3168은 파일이 필요 없습니다.

---

## Linux (실험적) {#linux}

Linux용 릴리스는 아직 없지만 BlueCaster를 [소스에서 빌드](building#linux)할 수 있습니다. Linux에서는 아직 실제 USB 어댑터로 BlueCaster를 테스트하지 않았고, 실제 Linux 데스크톱에서 창을 테스트하지도 않았습니다. 이 가이드에서는 BlueCaster의 명령줄 프로그램인 `bluecaster-core`를 사용합니다.

Linux에서는 드라이버를 설치할 필요가 없습니다. BlueCaster는 두 가지 방법으로 어댑터를 사용할 수 있으며, 그중 하나를 자동으로 고릅니다.

| | 시스템 드라이버를 통해 | 직접 |
|:--|:--|:--|
| 어댑터 | 내장 어댑터를 포함해 Linux가 지원하는 모든 Bluetooth 어댑터 | 일부 USB 어댑터만 |
| 헤드셋 마이크 | 지원되지 않음 | 지원됨(실제 하드웨어에서는 아직 테스트되지 않음) |
| 설정 | 작은 도우미 프로그램 설치 | udev 규칙 설치 |
| 항상 이 방법을 쓰는 옵션 | `--adapter-way system` | `--adapter-way direct` |

먼저 가장 많은 어댑터에서 작동하는 시스템 드라이버를 사용하세요. 두 방법을 모두 준비하면 BlueCaster가 어댑터의 칩에 따라 방법을 고릅니다.

- **펌웨어가 필요 없는 칩:** BlueCaster가 어댑터를 직접 사용합니다.
- **펌웨어가 필요한 칩:** 시스템 드라이버가 이미 펌웨어를 로드했으므로 BlueCaster는 시스템 드라이버를 사용합니다. 이런 어댑터로 헤드셋 마이크를 사용하려면 **어댑터 > 어댑터 액세스**를 **직접**으로 설정하거나 `--adapter-way direct`를 추가하세요.

두 방법 모두 실제 어댑터에서 LE Audio를 아직 테스트하지 않았습니다.

{: .warning }
BlueCaster가 어댑터를 사용하는 동안에는 시스템의 Bluetooth가 그 어댑터를 쓸 수 없습니다. 그 어댑터로 연결된 키보드, 마우스 등의 장치는 연결이 끊어집니다.

### Debian 패키지 설치 {#linux-package}

Debian과 Ubuntu에서는 패키지 두 개로 BlueCaster를 설치하고 두 방법을 한 번에 설정할 수 있으므로 아래의 수동 단계를 건너뛰어도 됩니다.

- **`bluecaster`:** BlueCaster 창입니다.
- **`bluecaster-core`:** 소리를 재생하는 프로그램으로, 어댑터 설정도 함께 처리합니다. 창을 사용하려면 이 패키지가 필요합니다.

아직 다운로드할 수 있는 패키지는 없지만 직접 빌드할 수 있습니다.

1. [빌드 요구 사항](building#linux)과 cargo-about을 설치합니다.

   ```bash
   cargo install cargo-about --locked
   ```

2. BlueCaster를 빌드한 다음 패키지를 빌드합니다.

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. 패키지를 설치합니다.

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. 어댑터가 이미 꽂혀 있었다면 뽑았다가 다시 꽂습니다.

이제 앱 메뉴에서 BlueCaster를 열 수 있습니다. 명령줄에서 사용하려면 어느 폴더에서나 `bluecaster-core`를 실행하세요.

- **데스크톱 환경이 없는 경우:** `bluecaster-core` 패키지만 설치하세요. BlueCaster가 백그라운드나 명령줄에서 실행됩니다.
- **업데이트:** 새 패키지를 빌드해서 설치하세요. 그 뒤에 스크립트를 실행할 필요는 없습니다.
- **제거:** `sudo apt remove bluecaster bluecaster-core`를 실행하세요. 설정과 페어링은 그대로 남습니다.
- **이전에 수동으로 설정한 경우:** `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`로 이전 파일을 삭제하세요.

### 로그인할 때 BlueCaster 시작 {#linux-autostart}

패키지를 설치했다면 로그인할 때부터 BlueCaster를 백그라운드에서 실행할 수 있습니다. 다음 방법 중 하나를 선택하세요.

- **BlueCaster 창 사용:** **설정 > 일반 > 로그인 시 실행**을 켜세요. **트레이에서 시작**도 켜면 트레이 아이콘만 표시됩니다. 시스템 트레이가 없는 데스크톱에서는 대신 창이 열립니다.

- **systemd 사용:** 충돌이 발생해도 BlueCaster가 자동으로 다시 시작됩니다.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  끄려면 `systemctl --user disable --now bluecaster.service`를 실행하세요.

- **데스크톱의 자동 시작 사용:** 창을 설치하지 않았고 시스템에 systemd도 없으면 이 방법을 사용하세요.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  끄려면 이 폴더에서 `BlueCaster.desktop`을 삭제하세요.

BlueCaster가 백그라운드에서 실행되는 동안 다른 프로그램이 [소켓](integration#socket)을 통해 BlueCaster를 제어할 수 있습니다. BlueCaster를 종료하려면 `bluecaster-core --quit`을 실행하세요.

### 시스템 드라이버 사용 {#linux-system-driver}

1. BlueCaster와 도우미를 빌드합니다.

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. 도우미를 설치합니다. 스크립트에는 `setcap`이 필요합니다(Debian과 Ubuntu에서는 `libcap2-bin` 패키지, Fedora에서는 `libcap`).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. 헤드폰의 Bluetooth 주소를 지정해 BlueCaster를 시작합니다.

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   udev 규칙도 설치했고 어댑터의 칩에 펌웨어가 필요 없다면 `--adapter-way system`을 추가하세요.

   헤드폰이 시스템의 Bluetooth 설정에서 이미 페어링되어 있으면 `-d`를 생략해도 됩니다. 이때 BlueCaster는 페어링된 첫 번째 오디오 장치에 연결합니다. `target/release/bluecaster-core -l`을 실행하면 페어링된 장치와 주소가 표시됩니다. BlueCaster와는 따로 페어링해야 하므로 처음에는 헤드폰을 페어링 모드로 전환하세요.

- **권한:** 도우미가 BlueCaster 대신 어댑터를 열어 주므로 `sudo` 없이 BlueCaster를 실행할 수 있습니다. 이 컴퓨터의 모든 사용자가 도우미를 쓸 수 있습니다.
- **업데이트:** BlueCaster를 업데이트한 뒤에는 설치 스크립트를 다시 실행하세요.
- **어댑터가 사용 중일 때:** BlueCaster가 어댑터가 사용 중이라고 알리면 시스템 설정에서 Bluetooth를 끄고 다시 시도하세요.
- **Bluetooth가 꺼져 있을 때:** Bluetooth가 꺼져 있다고 BlueCaster가 알리면 비행기 모드를 끄거나 시스템 설정에서 Bluetooth를 켜고 다시 시도하세요.
- **어댑터를 시스템에 돌려주기:** BlueCaster를 종료하세요. Bluetooth가 꺼진 채로 있으면 시스템 설정에서 Bluetooth를 켜세요.

### 어댑터 직접 사용 {#linux-direct}

1. 소스 폴더에 있는 udev 규칙을 설치합니다.

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. 어댑터를 뽑았다가 다시 꽂습니다.

- **어댑터를 시스템에 돌려주기:** BlueCaster를 종료하세요. 그래도 시스템의 Bluetooth가 어댑터를 쓰지 못하면 어댑터를 뽑았다가 다시 꽂으세요.
- **펌웨어:** BlueCaster는 자체 펌웨어 폴더를 먼저 찾고, 그다음 `/lib/firmware`를 찾습니다. `/lib/firmware`에 있는 압축 파일(`.zst`, `.xz`)도 사용할 수 있습니다.
- **Realtek 어댑터:** TP-Link UB500 같은 어댑터용 펌웨어 로더는 새로 만든 것이며, 아직 실제 하드웨어에서 테스트하지 않았습니다. [Linux의 Realtek 칩](chip-support#realtek-chips-on-linux)을 참고하세요.

### 어댑터 선택 {#linux-choose-adapter}

컴퓨터에 어댑터가 여러 개 있으면 `-u`로 하나를 고르세요. BlueCaster가 어댑터를 사용하는 방법을 고르려면 `--adapter-way`를 추가하거나 창에서 **어댑터 > 어댑터 액세스**를 변경하세요. 두 명령줄 옵션 모두 `--cli`와 함께 쓸 때도, BlueCaster를 [백그라운드에서 실행](integration#socket)할 때도 작동합니다.

| 옵션 | 동작 |
|:--|:--|
| `-u 0bda:8771` | 이 공급업체 ID와 제품 ID를 가진 USB 어댑터를 사용 |
| `-u hci0` | 시스템에서 `hci0`이라고 부르는 어댑터를 사용. 이름은 `ls /sys/class/bluetooth`로 확인 |
| `--adapter-way auto` | 어댑터 사용 방법을 자동으로 선택(기본값) |
| `--adapter-way direct` | 항상 어댑터를 직접 사용 |
| `--adapter-way system` | 항상 시스템 드라이버를 사용 |

어댑터를 뽑았다면 같은 USB 포트에 다시 꽂으세요. 그러면 `hci` 이름이 바뀌었어도 BlueCaster가 어댑터를 다시 찾습니다.

### 보낼 소리 선택 {#linux-sound}

BlueCaster가 소리를 캡처하려면 WirePlumber 세션 관리자를 쓰는 [PipeWire](https://pipewire.org)가 필요합니다. Ubuntu, Fedora, Debian(GNOME)의 최신 데스크톱 에디션은 기본적으로 PipeWire를 사용합니다. PulseAudio를 쓰는 시스템에서는 먼저 PipeWire로 전환하세요.

| 옵션 | 보내는 소리 | 스피커 |
|:-----|:------------|:-------|
| 없음 | 기본 출력 장치의 소리 | 계속 재생됨 |
| `-m virtual` | 앱이 **BlueCaster** 출력 장치로 재생하는 모든 소리 | 소리 없음 |
| `-m virtual --audio-device <name>` | PipeWire 노드 이름이 `<name>`인 출력 장치의 소리 | 소리 없음. 스피커 자체의 장치를 선택한 경우는 예외 |
| `-m app --app <name>` | 앱 하나의 소리(예: `firefox`) | 계속 재생됨 |

- **소리를 헤드폰으로만 들으려면** `-m virtual`을 사용하세요. BlueCaster가 **BlueCaster**라는 출력 장치를 추가하고, 스트리밍하는 동안 기본 장치로 설정합니다. 스트리밍이 끝나면 BlueCaster가 이전 기본 출력 장치를 복원합니다.
- **옵션이 없으면** 스피커에서도 소리가 계속 납니다. 스피커를 음소거해도 헤드폰에서는 소리가 계속 납니다.
- 스트리밍 중에 기본 출력 장치를 바꾸면 BlueCaster가 새 장치로 전환합니다.
- **볼륨:** BlueCaster가 [백그라운드에서 실행 중](integration#socket)이면 스피커의 볼륨 슬라이더로 헤드폰 볼륨도 조절되고, 헤드폰의 볼륨 버튼을 누르면 슬라이더도 움직입니다. 스트리밍이 끝나면 스피커는 이전 볼륨으로 돌아갑니다. `--cli`에서는 두 볼륨이 서로 연동되지 않습니다.
- **`-m virtual`의 볼륨:** **BlueCaster** 출력 장치의 볼륨 슬라이더는 헤드폰으로 보내는 소리의 크기를 바꿉니다. 헤드폰 자체의 볼륨은 그대로입니다.
- **앱 하나의 소리만 보내기:** `<name>`은 `firefox`와 같은 앱의 프로그램 파일 이름입니다. 앱이 아직 실행 중이 아니면 BlueCaster는 앱이 시작될 때까지 기다립니다.
- **컴퓨터 사용량이 많을 때 소리가 끊기면** BlueCaster 로그에서 `normal priority`를 찾아보세요. 이 문구가 있으면 `rtkit` 패키지를 설치하고 BlueCaster를 다시 시작하세요.

### 헤드폰 마이크 사용 {#linux-microphone}

헤드폰 마이크를 사용하려면 BlueCaster가 [어댑터를 직접 사용](#linux-direct)해야 합니다.

헤드폰이 연결되어 있는 동안 시스템에 **BlueCaster Microphone**이라는 입력 장치가 나타납니다. 앱이나 시스템의 소리 설정에서 이 장치를 마이크로 선택하세요. 앱이 녹음을 시작하면 헤드폰 마이크가 켜지고, 녹음이 끝나면 다시 꺼집니다. 가상 케이블은 필요 없습니다.

BlueCaster 창에서는 새 헤드폰에 이미 이 설정이 적용되어 있습니다. 명령줄에서는 `--headset-mic auto`를 추가하세요.

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| 옵션 | 마이크 소리를 보내는 곳 |
|:-------|:------|
| 없음 | **BlueCaster Microphone** 입력 장치 |
| `--mic-output <name>` | 이 이름의 출력 장치 |
| `--mic-output <file>.wav` | WAV 파일 |

- 헤드폰이 연결되어 있는 동안 마이크를 계속 켜 두려면 `auto` 없이 `--headset-mic`을 사용하세요.
- Linux에서 BlueCaster의 마이크 기능은 아직 실제 헤드폰으로 테스트하지 않았습니다.

### 키링 잠금 해제 {#linux-keyring}

BlueCaster는 저장된 페어링 정보를 암호화합니다. 암호화 키는 GNOME Keyring이나 KWallet 같은 데스크톱의 키링에 저장됩니다.

- **키링의 잠금을 해제하라는 메시지가 표시되면** 키링 암호를 입력하세요. 로그인할 때 쓰는 암호와 같은 경우가 많습니다.
- **1분 안에 키링의 잠금을 해제하지 않으면** BlueCaster가 저장된 페어링 정보를 읽거나 새 페어링 정보를 저장할 수 없습니다. 메시지를 다시 표시하려면 BlueCaster를 다시 시작하세요.
- **시스템에 키링이 없으면** 페어링 정보가 암호화되지 않은 채 `~/.config/bluecaster/pairing`에 저장됩니다. 이 파일은 본인의 사용자 계정으로만 읽을 수 있습니다.

### 미디어 버튼, 알림, 절전 모드 {#linux-desktop}

- **미디어 버튼:** 헤드폰의 재생, 일시 정지, 정지, 곡 이동 버튼으로 재생 중인 미디어 플레이어나 마지막으로 사용한 플레이어를 제어합니다. 플레이어가 데스크톱의 미디어 컨트롤을 지원해야 합니다.
- **곡 정보:** LE Audio 헤드폰은 현재 곡의 제목, 길이, 재생 위치도 읽을 수 있습니다.
- **알림:** BlueCaster가 [백그라운드에서 실행 중](integration#socket)이면 헤드폰이 연결되거나 헤드폰 배터리가 부족할 때 데스크톱에 알림이 표시됩니다.
- **절전 모드:** 컴퓨터가 절전 모드에서 깨어나면 BlueCaster가 헤드폰에 다시 연결합니다. 이 기능에는 systemd나 elogind가 필요합니다.
- **시스템 트레이:** 데스크톱에 시스템 트레이가 있으면 BlueCaster 아이콘이 표시됩니다. 아이콘 메뉴에서 장치를 연결하거나 연결을 끊을 수 있고, BlueCaster를 종료할 수도 있습니다. GNOME에서 트레이 아이콘을 표시하려면 확장 프로그램이 필요합니다.

이 기능들은 아직 실제 헤드폰이나 실제 데스크톱에서 테스트하지 않았습니다.

## macOS (실험적) {#macos}

macOS용 BlueCaster는 새로 추가되었으며, 아직 실제 Bluetooth 어댑터나 헤드폰으로 테스트하지 않았습니다. macOS용 릴리스는 아직 없지만 앱을 [소스에서 빌드](building#macos)할 수 있습니다.

필요한 것:

- **macOS 14.6 이상**
- **BlueCaster용 USB Bluetooth 어댑터**

macOS에서는 드라이버를 설치할 필요가 없습니다.

### BlueCaster 처음 열기 {#macos-first-start}

BlueCaster는 Apple 인증서로 서명되지 않았으므로, 테스트 빌드처럼 다운로드한 앱은 macOS가 차단합니다. 앱을 허용하려면 다음과 같이 하세요.

1. `.dmg` 파일을 열고 BlueCaster를 **응용 프로그램** 폴더로 드래그합니다.
2. BlueCaster를 열고 macOS가 표시하는 메시지를 닫습니다.
3. **시스템 설정 > 개인정보 보호 및 보안**에서 **그래도 열기**를 클릭합니다.

macOS 14에서는 Control 키를 누른 채 앱을 클릭하고 **열기**를 선택해도 됩니다.

### 권한 {#macos-permissions}

macOS에서 다음 권한을 요청할 수 있습니다.

| 권한 | BlueCaster에서의 용도 |
|:--|:--|
| 시스템 오디오 녹음 | Mac의 소리를 헤드폰으로 보내기 |
| 마이크 | 마이크나 다른 오디오 입력의 소리 보내기 |
| 로컬 네트워크 | 네트워크의 다른 컴퓨터와 소리 공유하기 |
| 키체인 | 저장된 페어링 정보 보호하기 |
| 알림 | 장치가 연결되거나 배터리가 부족할 때 알려 주기 |

- **헤드폰에서 소리가 나지 않으면** **시스템 설정 > 개인정보 보호 및 보안**에서 BlueCaster의 시스템 오디오 녹음이 허용되어 있는지 확인하세요.
- **업데이트한 후에는** macOS가 키체인 접근 권한을 다시 요청합니다. **항상 허용**을 클릭하세요. 시스템 오디오와 마이크 권한도 다시 요청할 수 있습니다.

### 헤드폰 마이크 사용 {#macos-microphone}

BlueCaster는 macOS에 자체 마이크를 추가할 수 없습니다. 앱에서 헤드폰 마이크를 사용하려면 VB-CABLE처럼 출력과 입력이 모두 있는 가상 오디오 장치가 필요합니다.

1. 가상 오디오 장치를 설치합니다.
2. BlueCaster에서 **오디오 장치**를 열고 헤드폰을 선택합니다.
3. **입력 소스**에서 **자동**을 선택한 다음 목록에서 가상 오디오 장치를 선택합니다.
4. 앱에서 같은 가상 오디오 장치를 마이크로 선택합니다.

- 앱이 녹음을 시작하면 헤드폰 마이크가 켜지고, 녹음이 끝나면 다시 꺼집니다.
- 헤드폰이 연결되어 있는 동안에는 가상 오디오 장치가 Mac의 기본 입력이 됩니다. 연결이 끊기면 BlueCaster가 이전 기본 입력으로 되돌립니다.
- 같은 가상 오디오 장치를 Mac의 사운드 출력이나 BlueCaster의 **출력 소스**로 선택하지 마세요. 재생 중인 소리가 앱에 함께 녹음될 수 있습니다.
- Mac의 소리를 헤드폰으로 듣기만 할 때는 가상 오디오 장치가 필요 없습니다.
- 헤드폰 마이크는 아직 Mac에서 테스트하지 않았습니다.

### 어댑터가 사용 중일 때 {#macos-adapter}

USB Bluetooth 어댑터를 연결하면 macOS가 자체 Bluetooth에 그 어댑터를 사용할 수 있습니다. 그러면 BlueCaster에 어댑터가 사용 중이라고 표시됩니다. **시스템 설정 > Bluetooth**에서 Bluetooth를 끈 후 다시 시도하세요.

{: .warning }
Bluetooth를 끄면 키보드와 마우스를 포함한 모든 Bluetooth 장치가 Mac에서 연결 해제됩니다.

### Windows와 다른 점 {#macos-differences}

- **메뉴 막대:** 트레이 아이콘 대신 메뉴 막대에 아이콘이 표시됩니다. 메뉴에는 연결 상태와 배터리 잔량이 표시됩니다. 메뉴에서 장치를 연결하거나 연결을 끊고, 소음 제어를 변경하고, BlueCaster를 열거나 종료할 수도 있습니다.
- **창을 닫을 때:** 소리는 계속 재생되고 BlueCaster는 Dock에 남아 있습니다. BlueCaster를 종료하려면 **BlueCaster 종료**를 선택하거나 Cmd+Q를 누르세요.
- **업데이트:** BlueCaster가 새 버전을 알려 주지만 설치하지는 못합니다. 릴리스 페이지에서 새 버전을 다운로드하세요. macOS용이 없으면 [직접 빌드](building#macos)하세요. 그런 다음 기존 앱을 새 버전으로 교체하세요.
- **헤드폰 버튼:** 헤드폰의 재생/일시 정지 버튼과 곡 이동 버튼으로 재생을 제어하려면 개발자 모드에서 **개발자 > 기능 > 오디오 장치 버튼으로 재생 제어**를 켜세요. 이 기능은 아직 Mac에서 테스트하지 않았습니다.
