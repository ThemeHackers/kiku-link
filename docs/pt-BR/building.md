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
- **Python 3.11 ou posterior** para as verificações (`tools/check_lang.py`) e o [teste com o emulador](#emu)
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
| `bluecaster-driver.exe` | O auxiliar com privilégios elevados que atribui / restaura o driver WinUSB |

{: .note }
Mantenha os três programas na mesma pasta.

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

No Linux, você pode compilar o programa de linha de comando, `bluecaster-core`, e o programa auxiliar dele, `bluecaster-hci-open`. Não há janela. No Ubuntu 24.04 ou no Debian, instale os pacotes necessários e depois compile:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Os testes que capturam som também precisam dos pacotes `pipewire`, `pipewire-bin` e `wireplumber`. Os testes são executados em uma sessão própria do PipeWire, separada da sessão da sua área de trabalho:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Inicie o programa com `target/release/bluecaster-core --cli`. O [guia de instalação](setup#linux) explica como configurar o acesso ao adaptador e escolher o que enviar.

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
│   │   ├── driver/         bluecaster-driver.exe: atribuir / restaurar o WinUSB (privilégios elevados)
│   │   └── hci-open/       bluecaster-hci-open: assume um controlador Bluetooth do kernel (Linux)
│   ├── lang/               Localização (en.json é o original; tools/check_lang.py verifica os demais)
│   └── resources/          Ícone e manifesto
├── crates/                 Bibliotecas, uma pasta por camada
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (codificador aptX Adaptive), le-game-codec,
│   │                       sbc-voice-sys e os crates -sys dos codificadores
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, input-helper, link-api, vendor-control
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
├── packaging/              Linux: regra do udev e scripts para o acesso ao adaptador; macOS: script para empacotar o aplicativo
├── compat/                 Cabeçalhos de compatibilidade MSVC para o código do AOSP
├── docs/                   Documentação (este site)
├── extern/                 Bibliotecas de terceiros em C (submódulos do git)
│   ├── btstack/            Pilha Bluetooth BTstack
│   ├── libldac/            Codificador LDAC do AOSP
│   ├── libopenaptx/        Codificador aptX / aptX HD / aptX LL
│   ├── fdk-aac/            Codificador AAC da Fraunhofer
│   ├── lhdcv5-enc/         Codificador LHDC V5
│   ├── opus/               libopus (codificador Opus)
│   └── ssc-enc/            Codificador SSC (Samsung Scalable Codec)
└── tools/
    ├── a2dp_decode/        bluecaster_decode: verifica / decodifica o fluxo de mídia de uma captura HCI (.pklg)
    ├── bluecaster-emu/     Adaptadores Bluetooth virtuais para testes sem hardware
    ├── bluecaster-emu-test/ Executor de testes que substitui aos poucos o emu/run_test.py
    ├── bt-virtual-controller/ Controladores Bluetooth virtuais, a biblioteca usada pelo bluecaster-emu
    ├── emu/                Teste de ponta a ponta com um receptor Bluetooth virtual (Python)
    ├── linux_sink/         bluecaster_sink: receptor A2DP de medição no Linux (Python, Bumble)
    ├── nrf5340-hci/        Firmware que transforma um nRF5340 DK em um adaptador para Auracast
    ├── sign-update/        Assina o instalador para as atualizações no aplicativo
    ├── ui-shot/            Faz capturas das telas da janela
    ├── check_lang.py       Verifica os arquivos de idioma
    └── check_layers.py     Verifica as dependências entre as camadas de crates
```

## Testes {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

O `cargo test --workspace` também testa a janela. O `ui-model` contém as regras das telas, as traduções e a formatação, e não precisa de uma janela para ser executado.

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

## Testes sem hardware (tools/emu) {#emu}

O `tools/emu` transmite todos os codecs do BlueCaster para um receptor Bluetooth virtual no mesmo PC, sem adaptador nem fones de ouvido.

- Funciona no Windows, no Linux e no macOS. Os comandos abaixo são para o Windows. No Linux, a CI executa somente alguns casos de SBC e do [dispositivo de depuração](../debug-peer); no macOS, somente um caso de SBC.
- Requer o **CMake** (incluído no Visual Studio) para a ferramenta de decodificação.

```bash
python tools/emu/setup_env.py                       # uma vez: cria tools/emu/.venv com pacotes de versão fixa
cmake -S tools/a2dp_decode -B build/a2dp_decode     # uma vez: a ferramenta de decodificação
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # todos os codecs e casos de negociação
python tools/emu/run_test.py --jobs 8               # o mesmo, mas 8 casos por vez
```

### Como funciona {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Controlador virtual 1"] <-->|"conexão no<br>mesmo processo"| c2["Controlador virtual 2"]
        c2 <--> sink["Receptor A2DP"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. O `emu_sink.py` executa dois controladores virtuais do [Bumble](https://github.com/google/bumble) conectados entre si no mesmo processo.
   - O receptor oferece SBC (compatível com SBC XQ), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive e SSC.
2. O `run_test.py` executa o `bluecaster-core.exe --cli` para cada codec com opções de desenvolvimento:
   - `--hci-tcp`: controlador virtual em vez do WinUSB
   - `--test-tone`: 1 kHz à esquerda / 1.5 kHz à direita em vez do áudio do sistema
   - `--duration`
   - `--hci-capture`
   - A variável de ambiente `BLUECASTER_CONFIG_DIR` faz o BlueCaster usar uma pasta de configurações separada. Assim, o pareamento com o receptor virtual nunca altera as suas chaves de conexão reais.
3. Em seguida, o `bluecaster_decode` verifica as duas capturas HCI (a do receptor com `--received`).

### Quando um codec é aprovado {#when-a-codec-passes}

Um codec é aprovado quando todas estas condições são atendidas:

- o codec solicitado foi negociado
- o `bluecaster_decode` não encontra nenhum problema no lado do envio nem no lado do recebimento
- o receptor recebeu todos os pacotes de mídia e todos os quadros que o BlueCaster enviou, e pelo menos 90% da duração de áudio solicitada foi enviada
- o áudio decodificado é idêntico nos dois lados e corresponde ao tom de teste (exceto no LDAC, LHDC V5 e aptX Adaptive, que não têm decodificador de código aberto)

### Opções {#options}

| Opção | Descrição |
|:-------|:------------|
| `--codecs sbc aac ...` | Testar só estes codecs (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) ou casos de negociação (taxas de amostragem, bitpools baixos, configurações de quadros SBC, aptX Adaptive, SSC, ...; `-h` lista todos); padrão: todos |
| `--le-audio [case ...]` | Executar os casos de LE Audio em vez dos codecs (padrão: todos) |
| `--auracast [case ...]` | Executar os casos de Auracast em vez dos codecs (padrão: todos) |
| `--scan [case ...]` | Executar os casos de busca de dispositivos em vez dos codecs (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Executar os casos da ferramenta de receptor A2DP em vez dos codecs: um celular simulado reproduz a transmissão de cada codec para o BlueCaster. Há também casos de volume, de transmissão simultânea para fones e de BlueCaster para BlueCaster |
| `--link [case ...]` | Executar os casos de conexão em vez dos codecs (desconexões, reconexões, conexões abertas pelo dispositivo; `-h` lista todos) |
| `--voice [case ...]` | Executar os casos do microfone do headset em vez dos codecs (HFP) |
| `--le-pairing [case ...]` | Executar os casos que pareiam um mesmo dispositivo via LE e Classic em vez dos codecs |
| `--multi [case ...]` | Executar os casos com mais de um par de fones de ouvido em vez dos codecs |
| `--asha [case ...]` | Executar os casos de aparelhos auditivos em vez dos codecs |
| `--hid [case ...]` | Executar os casos de teclados e mouses em vez dos codecs |
| `--peer [case ...]` | Executar os casos do [dispositivo de depuração](../debug-peer) em vez dos codecs |
| `--jobs <n>` | Número de casos executados ao mesmo tempo (padrão 1) |
| `--duration <s>` | Segundos de transmissão por codec (padrão 5) |
| `--max-packet <bytes>` | Repassado ao BlueCaster (tamanho máximo do pacote de mídia, consulte [Uso](usage)) |
| `--bluecaster <exe>` | O núcleo a ser testado (padrão `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | A ferramenta de decodificação (padrão `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Executar os casos nos adaptadores virtuais deste `bluecaster-emu` em vez dos do Bumble (somente alguns casos; `-h` mostra a lista) |
| `--build-dir <dir>`, `--config <cfg>` | Onde a ferramenta de decodificação foi compilada (padrão `build`, `Release`) |
| `--base-port <port>` | Primeira porta TCP (padrão 9101; os casos de LE Audio usam +100); altere-a para executar vários testes ao mesmo tempo |
| `--out <dir>` | Pasta de saída (padrão `tools/emu/out`) |

### Resultados {#results}

- Para cada codec, `tools/emu/out/<codec>/` contém as capturas (`bluecaster.pklg`, `sink.pklg`), os registros, os relatórios do `bluecaster_decode` e os arquivos WAV decodificados.
- O código de saída é 0 quando todos os codecs são aprovados.

{: .note }
A conexão virtual não tem rádio. O teste verifica a codificação, a montagem dos pacotes, a sinalização AVDTP / L2CAP e a interoperabilidade com uma pilha Bluetooth independente (Bumble). O teste não verifica as condições de rádio, a temporização em hardware real nem como fones de ouvido reais reproduzem o áudio.

Os pacotes do Bumble são apenas ferramentas de teste e não fazem parte do BlueCaster (consulte THIRD_PARTY_LICENSES.md).

### Receptor no Linux (emu_vhci.py) {#linux-receiver-emu_vhcipy}

O `emu_vhci.py` faz o mesmo com a pilha Bluetooth do Linux.

- No Linux, o `emu_vhci.py` conecta um adaptador virtual ao BlueZ por meio de `/dev/vhci`.
- Em seguida, o receptor de medição `tools/linux_sink` usa esse adaptador como se fosse um adaptador real.
- Assim, você testa o receptor sem hardware, opcionalmente com pacotes de mídia perdidos ou retidos (`--drop`, `--stall`).
- Consulte `tools/linux_sink/README.md`.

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
| libopus | submódulo do git | v1.6.1 | BSD-3-Clause |
| Codificador SSC | submódulo do git | a fixada no submódulo | BSD-3-Clause |
| GPUI, crates do Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 e outras (`licenses/third-party/rust-crates.txt` na versão lançada) |

{: .warning }
Como o BTstack é vinculado ao programa, qualquer BlueCaster que você compilar só pode ser usado e redistribuído para fins pessoais e não comerciais, mesmo que o código-fonte do BlueCaster em si tenha licença dupla Apache-2.0 ou MIT.

Consulte o [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) para ver todos os detalhes das licenças.
