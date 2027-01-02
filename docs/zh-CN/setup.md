---
title: 安装与设置
layout: default
parent: 首页
nav_order: 1
---

# 安装与设置
{: .no_toc }

## 目录
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 前提条件 {#prerequisites}

- **Windows 10 / 11**（x64 或 ARM64）
- **供 BlueCaster 使用的 USB 蓝牙适配器。** 最好使用单独的适配器。USB 类型的内置适配器也可以，但这样 Windows 就没有自己的蓝牙可用了（请参阅[第 2 步](#winusb)）。

BlueCaster 会自动为适配器分配 WinUSB 驱动程序，因此不需要 [Zadig](#zadig)。

使用 Linux 或 Mac？请参阅 [Linux](#linux) 或 [macOS](#macos)。对这两个系统的支持都是实验性的。

## 安装 BlueCaster {#installing-bluecaster}

每个[发布版本](https://github.com/SeiyaFunaokaJP/BlueCaster/releases)提供两种形式，内含文件相同。

| | 安装程序 | 便携版 |
|:--|:--|:--|
| 文件（x64） | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| 文件（ARM64） | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| 启动方式 | “开始”菜单项 **BlueCaster** | 解压到任意位置，运行 `bluecaster.exe` |
| 更新 | **设置 > 更新 > 立即更新** | 应用只会提示有可用更新 |
| 程序位置 | `%LOCALAPPDATA%\BlueCaster\` | 解压到的位置 |

- 安装程序无需管理员权限，并会添加卸载程序。
- 便携版需要把 `bluecaster.exe`、`bluecaster-core.exe` 和 `bluecaster-driver.exe` 放在同一个文件夹中。
- 两种形式都将设置、配置文件、链接密钥和固件保存在 `%APPDATA%\BlueCaster` 中，因此可以在两者之间切换。

{: .warning }
卸载时会删除 `%APPDATA%\BlueCaster`，除非你关闭**删除用户数据**。

要从 v1 或 2.0.x（A2DP Windows Bridge）升级？直接运行安装程序覆盖旧版本即可。设置和配对都会沿用（[详情](upgrading#from-v1)）。

## 第 1 步：首次运行设置 {#first-run}

插入 USB 蓝牙适配器并启动 BlueCaster。**设置向导**分四步，带你完成首次连接。

- 还没有音频设备，或者没有使用 WinUSB 的适配器时，向导会自动打开。
- **稍后设置**会跳过剩余步骤。**设置 > 高级 > 运行设置向导**可再次打开向导。

### 1. 选择适配器 {#1-choose-the-adapter}

- 如果列表中没有你的适配器，请插入后单击**刷新**。
- 标为**不支持**的适配器无法选择。

### 2. 驱动程序和固件 {#2-driver-and-firmware}

**准备此适配器**会把适配器的驱动程序替换为 WinUSB（[第 2 步](#winusb)），并下载该适配器所需的 Realtek 固件（[固件](#firmware)）。Windows 会请求管理员权限。

{: .warning }
BlueCaster 使用该适配器期间，Windows 通过它配对的设备（例如键盘或鼠标）在 Windows 中无法使用。**准备此适配器**会先列出这些设备，单击**取消**可让它们继续工作。自带 USB 接收器的设备不受影响。

### 3. 查找音频设备 {#3-find-your-audio-devices}

1. 让音频设备进入配对模式。扫描会自动开始。
2. 单击设备旁边的**连接**，或输入地址后单击**使用**。
3. BlueCaster 会保存该设备并连接，编解码器设为“自动”（设备支持的最佳编解码器）。

- **添加设备**会断开当前设备，并扫描下一台设备。
- **导入 Windows 的配对**会导入 Windows 通过此适配器配对过的设备（[第 3 步](#headphones)）。
- 没有设备也可以单击**下一步**。之后可以在**音频设备**页面添加设备。

#### 虚拟音频线 {#virtual-cables}

BlueCaster 会根据已安装的音频线，为新设备选择输出源和麦克风所用的音频线（[详情](usage#microphone-cables)）。

| 音频线 | 推荐用于 | 在设置向导中 |
|:--|:--|:--|
| Hi-Fi Cable | 声音（增加的延迟最小） | **下载**会打开 VB-Audio 的网页 |
| VB-CABLE | 耳机的麦克风 | **安装**会下载并安装 VB-Audio 的安装包（1.3 MB） |

- 如果安装 VB-CABLE 时没有出现管理员权限提示，请重启 Windows。
- 之后安装音频线时，BlueCaster 会重新设置它自动配置过的设备。

{: .note }
两种音频线都是 VB-Audio 的捐赠软件（[vb-cable.com](https://vb-cable.com/)）。BlueCaster 不附带 VB-CABLE，捐款归 VB-Audio 所有。公司和其他组织每次安装都需要购买许可证（[许可](https://vb-audio.com/Services/licensing.htm)）。

### 4. 常规设置 {#4-general-settings}

“设置”中也有这些选项。首次设置会开启**随 Windows 启动**和**在托盘中启动**。

## 第 2 步：为适配器分配 WinUSB {#winusb}

BlueCaster 通过 WinUSB（Windows 自带的通用 USB 驱动程序）直接控制适配器。

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows 驱动程序<br>适配器供 Windows 使用"] -->|"准备此适配器"| usb["WinUSB<br>适配器供 BlueCaster 使用"]
    usb -->|"恢复原始驱动程序"| win
```

设置向导中的**准备此适配器**会自动完成这一步。如需手动操作，请在**适配器**页面上单击**替换为 WinUSB 驱动程序**。

如果驱动程序一行显示**请重新插拔或重启 Windows**，请拔下适配器后重新插入（内置适配器请重启 Windows）。在此之前，连接会失败，并显示 `failed to initialize WinUSB (error 50)`。

{: .warning }
适配器使用 WinUSB 期间，Windows 自带的蓝牙无法使用它。如果把内置适配器交给 BlueCaster，在恢复其驱动程序之前，**这台 PC 将完全无法使用 Windows 蓝牙**（鼠标、键盘和其他音频设备都无法使用）。

### 把适配器交还给 Windows {#giving-the-adapter-back-to-windows}

**适配器**页面上的**恢复原始驱动程序**会把适配器交还给 Windows 蓝牙。

- Windows 一次只使用一个蓝牙适配器。如果另一个适配器正在使用，请在设备管理器中禁用它，然后重新插拔此适配器。
- Windows 曾通过此适配器配对的耳机，无需重新配对即可在 Windows 中连接。BlueCaster 会把新密钥交给 Windows。
- LE 设备（LE Audio）需要在 Windows 中重新配对。开发者模式下也可以尝试转移 LE 密钥（[高级](advanced#developer-debug)）。

### 卸载时 {#when-you-uninstall}

| 选项 | 作用 | 默认 |
|:--|:--|:--|
| **恢复原来的蓝牙驱动程序** | 恢复 BlueCaster 分配过 WinUSB 的所有适配器 | 开启 |
| **删除用户数据** | 删除 `%APPDATA%\BlueCaster` 中的设置、编解码器、配对和固件 | 开启 |
| **移除 VB-CABLE**、**移除 Hi-Fi Cable** | 卸载该虚拟线缆 | 关闭，因为其他应用也可能在使用 |

- 对于用 Zadig 设置的适配器，**恢复原来的蓝牙驱动程序**默认关闭。开启后，由 Windows 为这些适配器选择驱动程序。
- 更新和静默卸载（`/S`）会保留 WinUSB 和用户数据。

### 改用 Zadig {#zadig}

使用 [Zadig](https://zadig.akeo.ie/) 安装的 WinUSB 驱动程序同样可用：

1. 在 Zadig 中选择 **Options > List All Devices**。
2. 选择你的 USB 蓝牙适配器。
3. 选择 **WinUSB**，然后单击 **Replace Driver**。

### 在设备管理器中手动操作 {#device-manager}

如果 BlueCaster 的列表中没有该适配器，或者**适配器**页面上的按钮执行失败，请使用设备管理器（右键单击**开始**）。这两项操作都需要管理员权限。

**替换为 WinUSB 驱动程序**

1. 在**蓝牙**下找到适配器。**查看 > 依连接排序设备**可以帮你把它与内置蓝牙区分开。
2. 右键单击适配器 > **更新驱动程序** > **浏览我的电脑以查找驱动程序** > **让我从计算机上的可用驱动程序列表中选取**。
3. 如果 Windows 询问设备类型，请选择**通用串行总线设备**。
4. 取消勾选**显示兼容硬件**，厂商和型号都选择 **WinUsb 设备**，单击**下一页**并确认。
5. 重启 BlueCaster，或重新打开**适配器**页面。

**恢复原来的驱动程序**

1. 在**通用串行总线设备**下右键单击该适配器 > **卸载设备**。如果驱动程序来自 Zadig，还要勾选**尝试删除此设备的驱动程序**。
2. 拔出适配器并重新插入。Windows 会安装自己的驱动程序。
3. 如果适配器随后带有黄色标记（例如代码 31），请选择**更新驱动程序** > **浏览我的电脑以查找驱动程序** > **让我从计算机上的可用驱动程序列表中选取** > **通用蓝牙适配器**。

## 第 3 步：查找耳机 {#headphones}

让耳机进入配对模式，然后在**音频设备**页面上单击**添加设备 > 扫描设备**。扫描持续 30 秒。在设置向导中，扫描会一直持续到有设备连接为止。

### 手动输入地址 {#entering-the-address-by-hand}

如果扫描找不到耳机，请在**手动：**下输入耳机的蓝牙地址并单击**使用**。常见格式都可以，例如 `AA:BB:CC:DD:EE:FF` 或 `AABBCCDDEEFF`。

要查看已与 Windows 配对的耳机的地址，请打开**设置 > 蓝牙和其他设备**，单击该设备，然后单击**属性**。

### 导入 Windows 的配对 {#importing-pairings-from-windows}

Windows 通过此适配器配对过的耳机可以保留这些配对。

- 设置向导中的**导入 Windows 的配对**会列出这些设备。导入的设备无需进入配对模式即可连接。
- **仍然添加**会把这类设备作为新设备重新配对。

其他内容请参阅[使用方法](usage)。

---

## 固件（Realtek 适配器） {#firmware}

基于 Realtek 的适配器（如 TP-Link UB500）需要 Realtek 的固件。CSR 适配器不需要固件。其他芯片请参阅[推荐适配器](#adapters)。

{: .note }
没有固件时，Realtek 适配器仍能打开，看起来一切正常，但连接或串流会失败。适配器会一直保留已加载的固件，直到断电为止。因此删除文件后，要等重启或重新插拔适配器才会生效。

### 在应用中（下载引导） {#in-the-app-guided-download}

**适配器**页面和设置向导会显示固件状态。显示**未找到固件**时，还会列出缺少的文件名。**无需 Realtek 文件**表示芯片设为**非 Realtek**。

**下载固件**会从 linux-firmware（kernel.org）下载文件，校验后保存到固件文件夹。这些文件不属于 BlueCaster，只在你要求时才会下载。

### 手动下载 {#manual-download}

1. **打开下载页面**会打开 [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt)。下载与芯片对应的固件和配置 `.bin` 文件（如 `rtl8761bu_fw.bin` 和 `rtl8761bu_config.bin`）。
2. **打开固件文件夹**会打开 `%APPDATA%\BlueCaster\firmware`。把这两个文件放进去。

{: .note }
这些 Realtek 专有文件来自 linux-firmware 项目。再分发条款请参阅 [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE)。

### 装有 Realtek Windows 驱动程序时的 RTL8761B {#rtl8761b-with-realteks-windows-driver}

如果已安装 Realtek 的 Windows 驱动程序，RTL8761B 适配器（如 TP-Link UB500）无需下载固件。BlueCaster 会使用该驱动程序的固件。

如需改为加载固件文件夹中的文件，请在该适配器的固件区域中选择**使用自定义固件**。选择**使用驱动程序的固件**即可切换回来。

### 其他厂商 {#other-vendors}

其他厂商的适配器会用标签显示固件的来源：

| 标签 | 厂商 | 说明 |
|:--|:--|:--|
| **来自 MediaTek 的驱动程序** | MediaTek | 请保留厂商的 Windows 驱动程序 |
| **来自 Qualcomm 的驱动程序** | Qualcomm | 请保留厂商的 Windows 驱动程序 |
| **来自 Wi-Fi 驱动程序** | Marvell | 请保持 Wi-Fi 开启 |
| **来自固件文件夹** | Intel | 请参阅 [Intel 详情](#intel-details) |
| **可选** | Broadcom | 请参阅 [Broadcom 详情](#broadcom-details) |
| **不需要** | CSR、Barrot、Actions、Realtek RTL8761C | |

加载后，标签显示**已加载**或**未加载**。

### 蓝牙芯片设置 {#bluetooth-chip-setting}

**适配器**页面上的**蓝牙芯片**列表决定 BlueCaster 是否上传 Realtek 固件：

| 选项 | 含义 |
|:-------|:--------|
| **自动**（默认） | 为已知的 Realtek 适配器选择对应的芯片。其他适配器不上传 Realtek 固件 |
| **非 Realtek** | 从不上传 Realtek 固件 |
| **RTL8761BU**、**RTL8822CU**…… | 用于“自动”无法识别的 Realtek 适配器，例如 OEM 产品 |
| **Custom** | 上传固件文件夹中的 `custom_fw.bin` 和 `custom_config.bin`，代替芯片自身的文件。仅适用于“自动”能识别的 Realtek 适配器 |

{: .warning }
不要为非 Realtek 适配器选择 Realtek 芯片或 **Custom**，否则适配器可能无法启动。

---

## 推荐适配器 {#adapters}

对于 LDAC 等高比特率编解码器，USB 蓝牙 5.0+ 适配器效果最好。用户试过的适配器和耳机，请参阅[已验证的硬件](hardware)。

| 芯片组 | 产品示例 | 固件 | 说明 |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500、RTL8761BU | 来自 Realtek 的驱动程序，或[下载](#firmware) | 测试最充分 |
| Realtek | RTL8852BD（`0BDA:B853`）、RTL8852BT | 来自 Realtek 的 Windows 驱动程序，或日志中列出的文件 | 尚未在实际硬件上测试 |
| Realtek | RTL8922A（`0BDA:D922`） | 来自 Realtek 的 Windows 驱动程序，或日志中列出的文件 | 可用，包括 LE Audio |
| Realtek | RTL8761C 适配器（ASUS USB-BT540、USB-BT600、Edimax `7392:F611`） | 无需固件 | 开箱即用 |
| Realtek | RTL8922D | – | 不支持（[帮助添加支持](chip-support)） |
| CSR | CSR8510 适配器 | 无需固件 | 开箱即用 |
| Barrot | 蓝牙 5.3 / 5.4 / 6.0 适配器（`33FA:0001`、`33FA:0010`、`33FA:0012`） | 无需固件 | 目前有两份用户报告 |
| Barrot | 蓝牙 6.0 适配器（`33FA:0013`、`33FA:0014`） | 无需固件 | 尚未在实际硬件上测试 |
| Marvell | Microsoft Surface Pro / Surface Book（88W8897） | 来自 Wi-Fi 驱动程序：请保持 Wi-Fi 开启 | 尚未在实际硬件上测试 |
| Actions | ATS2851 适配器（`10D7:B012`） | 无需固件 | 尚未在实际硬件上测试 |
| Broadcom | ASUS BT400（BCM20702）及其他 BCM20702 / BCM20703 / BCM43142 | 可选补丁（[详情](#broadcom-details)） | 不用补丁也能工作 |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc`（[详情](#intel-details)） | 从 Intel 驱动程序读取文件的功能尚未在实际硬件上测试 |
| MediaTek | MT7925、MT7927、MT7922、MT7921、MT7920、MT7902（AMD RZ717、RZ738、RZ616、RZ608） | 来自 MediaTek 驱动程序的 `BT_RAM_CODE_MT*_hdr.bin`，或 linux-firmware 的 `mediatek/` | MT7927、MT7920 和 MT7902 尚未在实际硬件上测试 |
| MediaTek | MT7663 | 来自 MediaTek 驱动程序的补丁文件，或日志中列出的文件 | 尚未在实际硬件上测试 |
| Qualcomm | WCN785x（FastConnect 7800） | 来自 Qualcomm 的驱动程序，或 linux-firmware 的 `qca/` | 可用，包括麦克风。目前有一份用户报告 |
| Qualcomm | QCA61x4、QCA9377、WCN6855（FastConnect 6900） | 来自 Qualcomm 的驱动程序，或 linux-firmware 的 `qca/` | 尚未在实际硬件上测试 |
| Qualcomm Atheros | AR3012 及其他 AR30xx（较旧的笔记本电脑） | 来自 Qualcomm Atheros 的驱动程序，或日志中列出的文件 | 尚未在实际硬件上测试 |
| MediaTek、Qualcomm | MT7935、MT7630、MT7650、QCA6290 | – | 不支持（[帮助添加支持](chip-support)） |

从 linux-firmware 获取的文件或日志中列出的文件，请放入固件文件夹。

### 在多个适配器之间选择 {#choosing-between-several-adapters}

如果你在**设置向导**中从多个适配器里选择了一个，BlueCaster 就会使用该适配器；否则会使用找到的第一个 WinUSB 适配器。要使用另一个适配器，请在**适配器**页面上该适配器的卡片中单击**使用此适配器**。

### Broadcom 详情 {#broadcom-details}

- 如果装有 Broadcom 的 Windows 驱动程序，BlueCaster 会上传该驱动程序中的补丁。固件文件夹中的 PatchRAM `.hcd` 文件优先。
- 如果补丁上传失败，BlueCaster 会请你重新插拔适配器，之后不再上传补丁。
- 驱动程序的补丁尚未在实际硬件上测试。

### Intel 详情 {#intel-details}

- 冷启动后，适配器需要日志中列出的 `ibt-*.sfi` 和 `ibt-*.ddc` 文件。
- 如果装有 Intel 的 Windows 驱动程序，BlueCaster 会从中读取这些文件。否则，请将 linux-firmware `intel/` 中的文件放入固件文件夹。
- 7260 / 3160 / 7265 / 3165 / 3168 无需文件。

---

## Linux（实验性） {#linux}

目前还没有发布 Linux 版本，但你可以[从源代码构建](building#linux) BlueCaster。BlueCaster 尚未在 Linux 上用真实的 USB 适配器测试过，窗口也尚未在真实的 Linux 桌面上测试过。本指南使用 BlueCaster 的命令行程序 `bluecaster-core`。

在 Linux 上无需安装驱动程序。BlueCaster 可以通过两种方式使用适配器，并会自动选择其中一种：

| | 通过系统的驱动程序 | 直接使用 |
|:--|:--|:--|
| 适配器 | Linux 支持的所有蓝牙适配器，包括内置适配器 | 仅部分 USB 适配器 |
| 耳机麦克风 | 不支持 | 支持，尚未在硬件上测试 |
| 准备工作 | 安装一个小型辅助程序 | 安装一条 udev 规则 |
| 始终使用此方式的选项 | `--adapter-way system` | `--adapter-way direct` |

请先使用系统的驱动程序，它支持的适配器最多。如果两种方式都已准备好，BlueCaster 会根据适配器的芯片进行选择：

- **芯片不需要固件**：BlueCaster 直接使用适配器。
- **芯片需要固件**：BlueCaster 使用系统的驱动程序，因为它已经加载了固件。要在这类适配器上使用耳机麦克风，请将**适配器 > 适配器访问方式**设为**直接**，或加上 `--adapter-way direct`。

两种方式都尚未在真实的适配器上测试过 LE Audio。

{: .warning }
BlueCaster 使用适配器期间，系统自带的蓝牙无法使用该适配器。通过该适配器连接的键盘、鼠标和其他设备会断开连接。

### 安装 Debian 软件包 {#linux-package}

在 Debian 和 Ubuntu 上，安装两个软件包就能装好 BlueCaster，并同时准备好两种方式，因此可以跳过下面的手动步骤。

- **`bluecaster`**：BlueCaster 的窗口。
- **`bluecaster-core`**：播放声音的程序，并负责设置适配器。要使用窗口，必须安装此软件包。

目前还没有可供下载的软件包，但你可以自行构建：

1. 安装[构建所需的软件](building#linux)和 cargo-about：

   ```bash
   cargo install cargo-about --locked
   ```

2. 先构建 BlueCaster，再构建软件包：

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. 安装软件包：

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. 如果适配器之前已经插入，请拔下后重新插入。

现在可以从应用菜单打开 BlueCaster。要使用命令行，可在任意文件夹中运行 `bluecaster-core`。

- **没有桌面环境**：只安装 `bluecaster-core` 软件包。BlueCaster 会在后台或命令行中运行。
- **更新**：构建并安装新的软件包。之后无需运行任何脚本。
- **卸载**：运行 `sudo apt remove bluecaster bluecaster-core`。你的设置和配对信息会保留。
- **以前手动设置过**：请使用 `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules` 删除旧文件。

### 登录时启动 BlueCaster {#linux-autostart}

如果安装了软件包，BlueCaster 可以从你登录时起在后台运行。请选择以下方法之一：

- **使用 BlueCaster 窗口**：开启**设置 > 常规 > 登录时启动**。如果同时开启**在托盘中启动**，则只显示托盘图标。桌面没有系统托盘时，会改为打开窗口。

- **使用 systemd**：BlueCaster 崩溃后也会自动重启。

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  要关闭此功能，请运行 `systemctl --user disable --now bluecaster.service`。

- **使用桌面环境的自动启动功能**：如果没有安装窗口程序，且系统没有 systemd，请使用此方法。

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  要关闭此功能，请从该文件夹中删除 `BlueCaster.desktop`。

BlueCaster 在后台运行时，其他程序可以通过它的[套接字](integration#socket)控制 BlueCaster。要退出 BlueCaster，请运行 `bluecaster-core --quit`。

### 通过系统的驱动程序使用 {#linux-system-driver}

1. 构建 BlueCaster 及其辅助程序：

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. 安装辅助程序。脚本需要 `setcap`（在 Debian 和 Ubuntu 上是 `libcap2-bin` 软件包，在 Fedora 上是 `libcap`）。

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. 用耳机的蓝牙地址启动 BlueCaster：

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   如果你还安装了 udev 规则，并且适配器的芯片不需要固件，请加上 `--adapter-way system`。

   如果耳机已在系统的蓝牙设置中配对，可以省略 `-d`，BlueCaster 会连接第一个已配对的音频设备。运行 `target/release/bluecaster-core -l` 可列出已配对的设备及其地址。耳机仍需与 BlueCaster 单独配对，因此首次连接时请让耳机进入配对模式。

- **权限**：辅助程序替 BlueCaster 打开适配器，因此运行 BlueCaster 时无需 `sudo`。这台计算机上的所有用户都可以使用辅助程序。
- **更新**：更新 BlueCaster 后，请重新运行安装脚本。
- **适配器正在使用中**：如果 BlueCaster 提示适配器正在使用中，请在系统设置中关闭蓝牙，然后重试。
- **蓝牙已关闭**：如果 BlueCaster 提示蓝牙已关闭，请关闭飞行模式，或在系统设置中打开蓝牙，然后重试。
- **把适配器交还给系统**：退出 BlueCaster。如果蓝牙仍处于关闭状态，请在系统设置中打开蓝牙。

### 直接使用适配器 {#linux-direct}

1. 安装源代码文件夹中的 udev 规则：

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. 拔下适配器后重新插入。

- **把适配器交还给系统**：退出 BlueCaster。如果系统的蓝牙仍然无法使用适配器，请拔下适配器后重新插入。
- **固件**：BlueCaster 先在自己的固件文件夹中查找，然后在 `/lib/firmware` 中查找。`/lib/firmware` 中的压缩文件（`.zst`、`.xz`）也可以使用。
- **Realtek 适配器**：用于 TP-Link UB500 等适配器的固件加载程序是新编写的，尚未在实际硬件上测试。请参阅 [Linux 上的 Realtek 芯片](chip-support#realtek-chips-on-linux)。

### 选择适配器 {#linux-choose-adapter}

如果计算机有多个适配器，请用 `-u` 选择一个。要选择 BlueCaster 使用适配器的方式，请加上 `--adapter-way`，或在窗口中更改**适配器 > 适配器访问方式**。这两个命令行选项既可与 `--cli` 一起使用，也可在 BlueCaster [在后台运行](integration#socket)时使用。

| 选项 | 作用 |
|:--|:--|
| `-u 0bda:8771` | 使用具有此供应商 ID 和产品 ID 的 USB 适配器 |
| `-u hci0` | 使用系统称为 `hci0` 的适配器。`ls /sys/class/bluetooth` 会列出名称 |
| `--adapter-way auto` | 自动选择使用适配器的方式（默认） |
| `--adapter-way direct` | 始终直接使用适配器 |
| `--adapter-way system` | 始终使用系统的驱动程序 |

如果拔下了适配器，请将它插回同一个 USB 端口。这样即使适配器的 `hci` 名称变了，BlueCaster 也能重新找到它。

### 选择要发送的声音 {#linux-sound}

BlueCaster 需要 [PipeWire](https://pipewire.org) 和 WirePlumber 会话管理器才能捕获声音。Ubuntu、Fedora 和 Debian（使用 GNOME）当前的桌面版默认使用 PipeWire。如果系统使用 PulseAudio，请先切换到 PipeWire。

| 选项 | 发送的声音 | 扬声器 |
|:-------|:------|:--------------|
| 无 | 默认输出设备的声音 | 继续播放 |
| `-m virtual` | 应用向 **BlueCaster** 输出设备播放的所有声音 | 无声 |
| `-m virtual --audio-device <name>` | PipeWire 节点名称为 `<name>` 的输出设备的声音 | 无声，除非选择的是扬声器自身的设备 |
| `-m app --app <name>` | 单个应用的声音，例如 `firefox` | 继续播放 |

- **如果只想在耳机中听到声音**，请使用 `-m virtual`。BlueCaster 会添加一个名为 **BlueCaster** 的输出设备，并在串流期间把它设为默认设备。串流结束后，BlueCaster 会恢复之前的默认输出设备。
- **不带选项时**，扬声器也会继续播放。即使把扬声器静音，耳机仍会继续播放。
- 如果在串流期间更改默认输出设备，BlueCaster 会切换到新设备。
- **音量**：BlueCaster [在后台运行](integration#socket)时，扬声器的音量滑块也会调节耳机的音量，按耳机上的音量键时滑块也会随之移动。串流结束后，扬声器会恢复之前的音量。使用 `--cli` 时，两者的音量互不影响。
- **使用 `-m virtual` 时的音量**：**BlueCaster** 输出设备的音量滑块会改变发送到耳机的音频的音量。耳机自身的音量保持不变。
- **只发送一个应用的声音**：`<name>` 是应用的可执行文件名，例如 `firefox`。如果应用尚未运行，BlueCaster 会等待它启动。
- **如果电脑繁忙时声音断断续续**，请在 BlueCaster 的日志中查找 `normal priority`。如果找到这段文字，请安装 `rtkit` 软件包，然后重启 BlueCaster。

### 使用耳机的麦克风 {#linux-microphone}

要使用耳机的麦克风，BlueCaster 需要[直接使用适配器](#linux-direct)。

耳机连接期间，系统中会有一个名为 **BlueCaster Microphone** 的输入设备。请在应用或系统的声音设置中选择该设备作为麦克风。应用开始录音时，耳机的麦克风会自动开启，录音结束后自动关闭。不需要虚拟线缆。

在 BlueCaster 的窗口中，新耳机默认就使用此设置。在命令行中，请加上 `--headset-mic auto`：

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| 选项 | 麦克风声音的去向 |
|:-------|:------|
| 无 | **BlueCaster Microphone** 输入设备 |
| `--mic-output <name>` | 使用该名称的输出设备 |
| `--mic-output <file>.wav` | WAV 文件 |

- 如果希望麦克风在耳机连接期间始终开启，请使用不带 `auto` 的 `--headset-mic`。
- BlueCaster 在 Linux 上的麦克风功能尚未用真实的耳机测试过。

### 解锁密钥环 {#linux-keyring}

BlueCaster 会加密已保存的配对信息。加密所用的密钥保存在桌面的密钥环中，例如 GNOME Keyring 或 KWallet。

- **如果桌面要求解锁密钥环**，请输入密钥环的密码。它通常与你的登录密码相同。
- **如果一分钟内没有解锁密钥环**，BlueCaster 将无法读取已保存的配对信息，也无法保存新的配对信息。要再次显示解锁提示，请重新启动 BlueCaster。
- **如果系统没有密钥环**，BlueCaster 会将配对信息以未加密的形式保存在 `~/.config/bluecaster/pairing` 中。只有你的用户帐户可以读取这些文件。

### 媒体按键、通知和睡眠 {#linux-desktop}

- **媒体按键**：耳机上的播放、暂停、停止和切歌键可以控制正在播放的媒体播放器，或你上次使用的播放器。播放器需要支持桌面的媒体控制。
- **曲目信息**：LE Audio 耳机还可以读取当前曲目的标题、时长和播放位置。
- **通知**：BlueCaster [在后台运行](integration#socket)时，桌面会在耳机连接或电量不足时显示通知。
- **睡眠**：计算机从睡眠中唤醒后，BlueCaster 会重新连接耳机。此功能需要 systemd 或 elogind。
- **系统托盘**：如果桌面带有系统托盘，BlueCaster 会在其中显示图标。你可以通过图标的菜单连接或断开设备，以及退出 BlueCaster。在 GNOME 上，显示托盘图标需要安装扩展。

这些功能尚未在真实的耳机或桌面环境中测试。

## macOS（实验性） {#macos}

macOS 版 BlueCaster 刚推出，尚未用真实的蓝牙适配器或耳机测试过。目前还没有发布 macOS 版本，但你可以[从源代码构建](building#macos)这个应用。

你需要：

- **macOS 14.6 或更高版本**
- **供 BlueCaster 使用的 USB 蓝牙适配器**

在 macOS 上无需安装驱动程序。

### 首次打开 BlueCaster {#macos-first-start}

BlueCaster 没有使用 Apple 证书签名，因此 macOS 会阻止打开下载的副本（例如测试版）。要允许打开，请执行以下操作：

1. 打开 `.dmg` 文件，将 BlueCaster 拖到**应用程序**文件夹。
2. 打开 BlueCaster，然后关闭 macOS 显示的提示。
3. 前往**系统设置 > 隐私与安全性**，点按**仍要打开**。

在 macOS 14 上，也可以按住 Control 键点按应用，然后选择**打开**。

### 权限 {#macos-permissions}

macOS 可能会请求以下权限：

| 权限 | BlueCaster 的用途 |
|:--|:--|
| 系统录音 | 将 Mac 的声音发送到耳机 |
| 麦克风 | 发送麦克风或其他音频输入的声音 |
| 本地网络 | 与网络中的其他电脑共享声音 |
| 钥匙串 | 保护已保存的配对信息 |
| 通知 | 在设备连接或电量低时提醒你 |

- **如果耳机没有声音**，请在**系统设置 > 隐私与安全性**中检查是否已允许 BlueCaster 录制系统音频。
- **更新后**，macOS 会再次请求访问钥匙串。请点按**始终允许**。macOS 也可能会再次请求系统录音和麦克风权限。

### 使用耳机的麦克风 {#macos-microphone}

BlueCaster 无法在 macOS 中添加自己的麦克风。要在应用中使用耳机的麦克风，需要一个同时具有输出和输入的虚拟音频设备，例如 VB-CABLE。

1. 安装虚拟音频设备。
2. 在 BlueCaster 中打开**音频设备**，然后选择你的耳机。
3. 在**输入源**中选择**自动**，再从列表中选择该虚拟音频设备。
4. 在应用中选择同一个虚拟音频设备作为麦克风。

- 应用开始录音时，耳机的麦克风会自动开启，录音结束后自动关闭。
- 耳机连接期间，虚拟音频设备会成为 Mac 的默认输入。耳机断开后，BlueCaster 会恢复之前的默认输入。
- 请勿将同一个虚拟音频设备选为 Mac 的声音输出或 BlueCaster 的**输出源**，否则应用可能会把正在播放的声音一起录进去。
- 如果只是用耳机听 Mac 的声音，则不需要虚拟音频设备。
- 耳机的麦克风尚未在 Mac 上测试过。

### 适配器正在使用中时 {#macos-adapter}

插入 USB 蓝牙适配器时，macOS 可能会把它用于系统自带的蓝牙。这时 BlueCaster 会提示适配器正在使用中。请在**系统设置 > 蓝牙**中关闭蓝牙，然后重试。

{: .warning }
关闭蓝牙后，所有蓝牙设备都会与 Mac 断开连接，包括键盘和鼠标。

### 与 Windows 版的区别 {#macos-differences}

- **菜单栏**：BlueCaster 在菜单栏中显示图标，而不是托盘图标。菜单中显示连接状态和电池电量。你还可以从菜单连接或断开设备、切换噪声控制模式，以及打开或退出 BlueCaster。
- **关闭窗口**：声音会继续播放，BlueCaster 也会留在程序坞中。要停止 BlueCaster，请选择**退出 BlueCaster** 或按 Cmd+Q。
- **更新**：BlueCaster 会提示有新版本，但无法在应用内安装。请从发布页面下载新版本。如果没有 macOS 版本，请[自行构建](building#macos)。最后，用新版本替换原有应用。
- **耳机按键**：如需用耳机的播放/暂停键和切歌键控制播放，请在开发者模式下打开 **开发者 > 功能 > 用音频设备的按钮控制播放**。此功能尚未在 Mac 上测试过。
