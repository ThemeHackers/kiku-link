---
title: Compilação
layout: default
parent: Início
nav_order: 3
---

# Compilar a partir do código-fonte
{: .no_toc }

## Conteúdo
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Requisitos {#requirements}

- **Rust** via [rustup](https://rustup.rs/). A primeira compilação instala a versão usada pelo projeto (definida em `rust-toolchain.toml`).
- **Visual Studio 2022 ou posterior** (ou as Build Tools) com a carga de trabalho "Desenvolvimento para desktop com C++", porque o MSVC compila as bibliotecas em C (BTstack, os codecs)
- **Git** (para os submódulos)
- **PowerShell 7** (`pwsh`) para `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 ou posterior** para as verificações (`tools/check_lang.py`)
- **Para compilações ARM64**:
  - O componente do Visual Studio "MSVC v143 - VS 2022 C++ ARM64 build tools"
  - Em um PC x64, também o "C++ Clang Compiler for Windows". O `ring` do rustls monta o código assembly ARM64 com o clang; o `installer/build-release.ps1` encontra o clang do Visual Studio automaticamente.

## Compilação rápida {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Ou clique duas vezes em `build.bat` no Explorador de Arquivos. O `build.bat` executa o `build.ps1` e repassa as opções a ele (`build.bat -Test`). Sem opções, a janela do console fica aberta até você pressionar uma tecla.

O `build.ps1` compila os três programas em `target/release/`:

| Programa | Função |
|:--------|:-----|
| `bluecaster-core.exe` | O núcleo residente: Bluetooth, áudio, área de notificação. `bluecaster-core.exe --cli` transmite sem a janela |
| `bluecaster.exe` | A janela |
| `bluecaster-driver.exe` | O auxiliar com privilégios elevados que atribui o driver de um adaptador e restaura o anterior: o WinUSB por padrão, ou o driver próprio do BlueCaster com `--method driver`. Os [comandos `audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper) dele gerenciam os cabos de áudio virtuais próprios do BlueCaster, que ainda são experimentais |

{: .note }
Mantenha os três programas na mesma pasta.

`bluecaster-driver.exe assign <instance-id> --method driver` precisa do pacote do driver próprio do BlueCaster em uma pasta `driver` ao lado do programa. O `build.ps1` não compila esse pacote. A [nota para desenvolvedores](../driver-method-dev) descreve o driver, que ainda é experimental.

### Opções {#switches}

| Opção | Efeito |
|:-------|:-------|
| `-Debug` | Perfil de desenvolvimento, `target/debug/` |
| `-Test` | Também executa as verificações de [Testes](#tests), exceto `check_layers.py` |
| `-Decoder` | Também compila a ferramenta de decodificação |
| `-Emu` | Também executa o [teste com o emulador](#emu); `-Emu -Codecs sbc,ldac` testa só esses codecs |
| `-Release -Arch x64` ou `-Release -Arch arm64` | Executa só o script de lançamento; consulte [Pacotes de lançamento](#release-packages) |

**Sem o script** (o que o `build.ps1` executa):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Compilar no Linux {#linux}

No Linux, você pode compilar a janela (`bluecaster`), o programa de linha de comando (`bluecaster-core`) e o programa auxiliar dele (`bluecaster-hci-open`). A janela ainda não foi testada em uma área de trabalho Linux real. No Ubuntu 24.04 ou no Debian, instale os pacotes necessários e depois compile:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Os testes que capturam e reproduzem som também precisam dos pacotes `pipewire`, `pipewire-bin` e `wireplumber`. Os testes são executados em uma sessão própria do PipeWire, separada da sessão da sua área de trabalho:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Abra a janela com `target/release/bluecaster`. Fechar a janela não interrompe o áudio. Para sair do BlueCaster, execute `target/release/bluecaster-core --quit`.

Para usar o BlueCaster pela linha de comando, execute `target/release/bluecaster-core --cli`. O [guia de instalação](setup#linux) explica como configurar o acesso ao adaptador e escolher o que enviar.

Para que o BlueCaster apareça no menu de aplicativos, crie e instale os [pacotes Debian](setup#linux-package).

## Compilar no macOS {#macos}

O aplicativo requer o macOS 14.6 ou posterior. Instale as ferramentas de linha de comando do Xcode (`xcode-select --install`) e o Rust e depois compile:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Para empacotar o `BlueCaster.app` em um arquivo `.dmg`, instale o cargo-about e execute o script de empacotamento:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

O arquivo `.dmg` é salvo em `target/dist`. O `installer/README.md` explica a assinatura e o que os usuários veem ao abrir o aplicativo pela primeira vez.

## Se você já clonou sem `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Execute o comando novamente após um pull que atualize uma biblioteca.
- A compilação é interrompida quando uma biblioteca em `extern/` não está no commit indicado em `extern/versions.txt`. A mensagem de erro explica como compilar outra versão mesmo assim.

## Estrutura do projeto {#project-structure}

```
BlueCaster/
├── app/
│   ├── src/
│   │   ├── core/           bluecaster-core.exe: núcleo residente, área de notificação, servidor IPC, --cli
│   │   ├── ui/             bluecaster.exe: a janela principal e a janela da área de notificação (GPUI)
│   │   ├── driver/         bluecaster-driver.exe: atribuir / restaurar o driver do adaptador, cabos de áudio virtuais (privilégios elevados)
│   │   └── hci-open/       bluecaster-hci-open: assume um controlador Bluetooth do kernel (Linux)
│   ├── lang/               Localização (en.json é o original; tools/check_lang.py verifica os demais)
│   └── resources/          Ícone e manifesto
├── crates/                 Bibliotecas, uma pasta por camada
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (codificador aptX Adaptive), le-game-codec,
│   │                       sbc-voice-sys e os crates -sys dos codificadores
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, hid-bridge, input-helper, link-api, vendor-control
│   ├── stack/              bt-api, bt-config, bt-store, bt-host, btstack-sys, bt-stack-host, bt-stack, bt-engine, bt-proto
│   ├── transport/          bt-hci, bt-chips, hci-transport, driver-proto, driver-logic, driver-info, hci-open-proto, hci-socket-sys
│   ├── platform/           win-sys, mac-sys, linux-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (bluecaster-core), ui-model e ui-host (a lógica da janela)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (crates de terceiros com alterações)
├── Cargo.toml              Workspace do Cargo
├── drivers/                Drivers para Windows próprios do BlueCaster, em desenvolvimento, cada um em um workspace separado
│   ├── bluecaster-usb/     Driver USB para o adaptador Bluetooth
│   └── bluecaster-audio/   Cabo de áudio virtual
├── installer/              Script de lançamento, script do Inno Setup, notas do atualizador (installer/README.md)
├── packaging/              Linux: script do pacote Debian, arquivos de desktop e de serviço, regra do udev, scripts para o acesso ao adaptador; macOS: script para empacotar o aplicativo
├── compat/                 Cabeçalhos de compatibilidade MSVC para o código do AOSP
├── docs/                   Documentação (este site)
├── extern/                 Bibliotecas de terceiros em C (submódulos do git)
│   ├── btstack/            Pilha Bluetooth BTstack
│   ├── libldac/            Codificador LDAC do AOSP
│   ├── libopenaptx/        Codificador aptX / aptX HD / aptX LL
│   ├── fdk-aac/            Codificador AAC da Fraunhofer
│   ├── lhdcv5-enc/         Codificador LHDC V5
│   ├── opus/               libopus (codificador Opus)
│   ├── ssc-enc/            Codificador SSC (Samsung Scalable Codec)
│   └── libldacdec/         LDAC decoder
└── tools/
    ├── a2dp_decode/        bluecaster_decode: verifica / decodifica o fluxo de mídia de uma captura HCI (.pklg)
    ├── bluecaster-emu/     Adaptadores Bluetooth virtuais para testes sem hardware
    ├── bluecaster-emu-*/   Dispositivos Bluetooth emulados e o programa de testes (bluecaster-emu-test)
    ├── bluecaster-lea-probe/ Simula fones LE Audio e registra o que uma fonte configura e envia
    ├── bluecaster-sink/   Receptor A2DP de medição para um segundo PC com Linux
    ├── bt-virtual-controller/ Controladores Bluetooth virtuais, a biblioteca usada pelo bluecaster-emu
    ├── emu/                Cenários e scripts de máquina virtual para os testes com o emulador
    ├── nrf5340-hci/        Firmware que transforma um nRF5340 DK em um adaptador para Auracast
    ├── sign-update/        Assina o instalador para as atualizações no aplicativo
    ├── ui-shot/            Faz capturas das telas da janela
    ├── check_docs.py       Verifica os links da documentação e as traduções
    ├── check_lang.py       Verifica os arquivos de idioma
    ├── check_layers.py     Verifica as dependências entre as camadas de crates
    ├── check_lproj.py      Verifica os textos de permissão do aplicativo para macOS
    └── check_macos.sh      Verifica o código do macOS no Linux
```

## Testes {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

O `cargo test --workspace` também testa a janela. O `ui-model` contém as regras das telas, as traduções e a formatação, e não precisa de uma janela para ser executado.

No Linux ou no WSL, o `sh tools/check_macos.sh` verifica o código do macOS com o Clippy, sem precisar de um Mac. A CI executa esse script em cada pull request.

### Telas sem núcleo nem adaptador {#screens-without-a-core-or-an-adapter}

Inicie o `bluecaster.exe` com estas variáveis de ambiente:

| Variável | Efeito |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Caminho de um arquivo JSON com um instantâneo do estado do núcleo. O `app/src/ui/src/demo.rs` descreve o formato do arquivo |
| `BLUECASTER_UI_ROUTE` | Abre uma única tela |
| `BLUECASTER_UI_SIZE` | Define o tamanho da janela |

## Pacotes de lançamento {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

O script grava estes arquivos em `target/dist`:

- O instalador (`BlueCaster-<version>-win64-setup.exe`)
- O zip portátil
- O zip de símbolos (arquivos `.pdb`, para analisar despejos de memória)
- O manifesto do atualizador

**Requer** o Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

O `installer/README.md` explica a assinatura das atualizações no aplicativo e outros detalhes.

## Testes sem hardware {#emu}

O `bluecaster-emu-test` transmite áudio do BlueCaster para fones de ouvido emulados no mesmo PC. Você não precisa de adaptador Bluetooth nem de fones de ouvido.

- Funciona no Windows, no Linux e no macOS. Os comandos abaixo são para o Windows.
- A ferramenta de decodificação requer o **CMake** (incluído no Visual Studio).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # uma vez: a ferramenta de decodificação
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # todos os codecs
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # o mesmo, mas 8 casos por vez
target/release/bluecaster-emu-test sbc ldac               # somente estes casos
```

### Como funciona {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Adaptador virtual 1"] <-->|"conexão virtual"| c2["Adaptador virtual 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Fones emulados<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. O `bluecaster-emu` fornece dois adaptadores virtuais: um para o BlueCaster e outro para os fones emulados.
2. O `bluecaster-emu-test` inicia o `bluecaster-core.exe --cli` para cada caso. O BlueCaster reproduz um tom de teste (1 kHz à esquerda, 1,5 kHz à direita) em vez do som do sistema.
3. O `bluecaster_decode` verifica o que o BlueCaster enviou e o que os fones receberam.

Cada caso tem sua própria pasta de configurações, então os testes nunca mexem nas suas chaves de emparelhamento reais.

### Quando um codec é aprovado {#when-a-codec-passes}

Um codec é aprovado quando todas estas condições são atendidas:

- O BlueCaster e os fones concordaram em usar o codec solicitado.
- O `bluecaster_decode` não encontra nenhum problema em nenhum dos lados.
- Os fones receberam todos os pacotes, e pelo menos 90% da duração solicitada foi enviada.
- O áudio decodificado é idêntico nos dois lados e corresponde ao tom de teste. O áudio de LDAC, LHDC V5 e aptX Adaptive não é comparado, porque o `bluecaster_decode` não consegue decodificá-lo.

### Opções {#options}

| Opção | Descrição |
|:-------|:------------|
| `<case> ...` | Executa somente estes casos. `*` corresponde a qualquer texto, e `"link/*"` seleciona um grupo inteiro |
| `--list` | Mostra todos os casos por grupo |
| `--jobs <n>` | Número de casos executados ao mesmo tempo (padrão 1) |
| `--duration <s>` | Segundos de transmissão por caso (padrão 5) |
| `--bluecaster <file>` | O `bluecaster-core` a ser testado |
| `--decoder <file>` | A ferramenta de decodificação (padrão `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Pasta de saída (padrão `tools/emu/out`) |

`--help` mostra todas as opções. Outros grupos testam LE Audio, Auracast, o microfone do headset, aparelhos auditivos, teclados e mais. A [nota sobre o programa de testes](../emu-test-dev) descreve cada grupo e os programas necessários.

### Resultados {#results}

- `tools/emu/out/<case>/` contém as capturas Bluetooth, os registros, os relatórios do `bluecaster_decode` e os arquivos WAV decodificados.
- O código de saída é 0 quando nenhum caso falha.

{: .note }
A conexão virtual não usa rádio. Os testes não mostram como o BlueCaster se comporta com sinal ruim nem como fones de ouvido reais reproduzem o áudio.

### Receptor no Linux {#linux-receiver}

O `bluecaster-emu` também pode fornecer um adaptador virtual ao próprio Linux. O receptor de medição `tools/bluecaster-sink` usa esse adaptador como se fosse real, e assim você testa o receptor sem hardware. Consulte `tools/bluecaster-sink/README.md`.

## Dependências {#dependencies}

O Cargo baixa os crates do Rust. As versões dos crates são fixadas no `Cargo.lock`, e o `cargo deny check` verifica as licenças.

| Biblioteca | Método | Versão fixada | Licença |
|:--------|:-------|:---------------|:--------|
| BTstack | submódulo do git | v1.8.3-39-g9edb5d82e | Licença do BTstack (no estilo BSD-3-Clause, com uma cláusula não comercial) |
| Codec SBC do Bluedroid | codificador portado para Rust; o decodificador e o codec mSBC do microfone vêm da cópia incluída no BTstack | a mesma do BTstack | Apache-2.0 |
| rijndael | incluído no BTstack (`3rd-party/rijndael`) | a mesma do BTstack | Domínio público |
| liblc3 (lc3-google) | incluído no BTstack (`3rd-party/lc3-google`) | a mesma do BTstack | Apache-2.0 |
| micro-ecc | incluído no BTstack (`3rd-party/micro-ecc`) | a mesma do BTstack | BSD-2-Clause |
| libldac (AOSP) | submódulo do git | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | submódulo do git | 0.2.0 (não atualizar) | LGPL-2.1+ |
| fdk-aac | submódulo do git | v3.0.0 | FDK AAC License |
| Codificador LHDC V5 | submódulo do git | a fixada no submódulo | Apache-2.0 |
| Decodificador LHDC V5 | cópia em `crates/codecs/lhdcv5-dec-sys` | a copiada | Apache-2.0 |
| Decodificador LDAC (libldacdec) | submódulo do git | a fixada no submódulo | MIT |
| libopus | submódulo do git | v1.6.1 | BSD-3-Clause |
| Codificador SSC | submódulo do git | a fixada no submódulo | BSD-3-Clause |
| GPUI, crates do Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 e outras (`licenses/third-party/rust-crates.txt` na versão lançada) |

{: .warning }
Como o BTstack é vinculado ao programa, qualquer BlueCaster que você compilar só pode ser usado e redistribuído para fins pessoais e não comerciais, mesmo que o código-fonte do BlueCaster em si tenha licença dupla Apache-2.0 ou MIT.

Consulte o [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) para ver todos os detalhes das licenças.
