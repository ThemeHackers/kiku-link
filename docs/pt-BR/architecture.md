---
title: Arquitetura
layout: default
parent: Início
nav_order: 4
---

# Arquitetura
{: .no_toc }

## Conteúdo
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Visão geral {#overview}

O BlueCaster leva codecs Bluetooth de alta qualidade ao Windows. Por padrão, o BlueCaster usa o driver WinUSB que já vem com o Windows, então você não precisa instalar um driver de kernel separado.

- **Codecs**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ e SBC, além de LC3 via LE Audio.
- **Pilha Bluetooth do próprio Windows**: para A2DP, oferece suporte apenas a SBC, aptX clássico e AAC (somente no Windows 11). O BlueCaster adiciona os demais.
- **Transporte**: **BTstack + WinUSB** por padrão. Nesse caso, todo o código do BlueCaster é executado no modo de usuário, então não é preciso assinar drivers.
  - Um driver de kernel próprio do BlueCaster para o adaptador está em desenvolvimento como opção experimental do modo de desenvolvedor. Esse driver substitui o WinUSB. Veja a [nota para desenvolvedores](../driver-method-dev).
- **Linguagem**: o BlueCaster é escrito em Rust desde a versão 2.0.
  - As bibliotecas em C que não podem ser substituídas (BTstack e os codificadores dos codecs) são compiladas a partir do código-fonte e chamadas por meio de pequenos crates FFI.
  - Todo o resto é Rust, incluindo o codificador SBC.

## Processos {#processes}

O BlueCaster funciona com até três programas:

| Programa | Quando é executado | O que faz |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | Enquanto o BlueCaster está em execução (iniciado pela janela, pelo menu Iniciar ou por **Iniciar com o Windows**) | Bluetooth, captura e codificação do áudio, perfis e configurações, o ícone da área de notificação e o menu desse ícone, o servidor IPC. `--cli` executa o mesmo núcleo em um console |
| `bluecaster.exe` | Somente enquanto há uma janela aberta (é encerrado 3 minutos após o fechamento da última janela) | A janela principal e a janela da área de notificação (Rust, GPUI). Não guarda nenhum estado próprio |
| `bluecaster-driver.exe` | Por um breve momento, com direitos de administrador (UAC), para uma troca de driver ou uma importação de chaves | Atribui o WinUSB (ou o driver próprio do BlueCaster, experimental) a um adaptador, restaura o driver anterior do adaptador ou lê as chaves de conexão que o Bluetooth do Windows guarda para um adaptador (`windows-keys`) e depois é encerrado. Também gerencia os cabos do driver de áudio virtual próprio do BlueCaster ([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), experimental) |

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
    ui["bluecaster.exe:<br>janela principal e janela<br>da área de notificação<br>(GPUI)"]
    src["Áudio do Windows:<br>loopback do sistema /<br>dispositivo virtual /<br>um aplicativo"]
    subgraph core["bluecaster-core.exe"]
        ctl["Menu da área de notificação /<br>servidor IPC / CLI (--cli)"] --> svc["Serviço do núcleo:<br>máquina de estados da conexão,<br>seleção de codec, perfis,<br>reconexão"]
        svc --> cap["Captura WASAPI"]
        cap -- PCM --> enc["Pipeline de codificação"]
        enc --> bt["BTstack"]
    end
    ui <-->|"pipe nomeado<br>por usuário"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["Adaptador Bluetooth USB<br>(driver WinUSB)"]
    usb -. Bluetooth .-> hp["Fones de ouvido / alto-falantes"]
    svc -->|UAC| drv["bluecaster-driver.exe (elevado):<br>atribuir / restaurar o driver do adaptador,<br>ler as chaves de conexão do Windows"]
    drv -->|SetupAPI| usb
```

- **O núcleo não é um serviço do Windows.**
  - O núcleo é um processo comum do usuário conectado, porque o loopback do WASAPI captura o áudio da sessão desse usuário.
  - Um mutex por sessão permite apenas uma instância. Se o núcleo for iniciado novamente, a janela é aberta.
  - A exceção é o [serviço do BlueCaster](integration#the-service-pipe), um protótipo do modo de desenvolvedor para usar teclados e mouses Bluetooth na tela de entrada. O serviço executa o núcleo, e um agente na sessão do usuário captura e reproduz o áudio.
- **A área de notificação pertence ao núcleo.**
  - O menu de contexto do ícone na área de notificação (abrir, dispositivos, ações da transmissão e do adaptador, sair) abre instantaneamente, sem iniciar a janela.
  - Um clique com o botão esquerdo abre a janela da área de notificação ou a janela principal, conforme as Configurações.
- **A janela apenas exibe o estado.**
  - A janela recebe um instantâneo do estado do núcleo e, em seguida, cada alteração.
  - Fechar a janela, ou uma falha da janela, não interrompe o áudio.
  - Fechar a janela apenas a oculta, por isso reabri-la pela área de notificação é instantâneo.
- **O Linux e o macOS são diferentes do Windows.**
  - No Linux, o núcleo mostra seu ícone somente se o ambiente de trabalho tiver uma área de notificação. Um clique no ícone abre a janela. Nem o ícone nem a janela foram testados ainda em uma área de trabalho Linux real.
  - No Wayland, é o ambiente de trabalho que decide se uma janela pode vir para o primeiro plano. Quando você clica no ícone, o núcleo repassa à janela a permissão do ambiente de trabalho (um token de ativação). Se o ambiente de trabalho não fornecer um token, a janela pode ficar atrás de outras.
  - No macOS, a janela tem um ícone na barra de menus em vez do ícone na área de notificação. Nesse sistema, encerrar o BlueCaster também encerra o núcleo.
  - No macOS, o processo da janela mostra as notificações do núcleo e registra os atalhos de teclado, porque o macOS reserva essas duas funções aos aplicativos. A abertura ao iniciar sessão, as notificações e os atalhos de teclado ainda não foram testados em um Mac.
  - O `bluecaster-core` sem `--cli` permanece em execução, e outros programas controlam o núcleo pelo socket dele.
  - Somente um núcleo pode usar o socket. Um segundo núcleo apenas informa que o BlueCaster já está em execução.
  - `bluecaster-core --quit`, Ctrl+C e `SIGTERM` interrompem a transmissão, liberam o adaptador e removem o socket.
- **A linha de comando usa o mesmo núcleo.** `bluecaster-core.exe --cli` executa o núcleo sem área de notificação nem IPC. O teste com o emulador usa esse modo.

## Transporte: BTstack + WinUSB {#transport-btstack--winusb}

O BlueCaster dispensa totalmente a pilha Bluetooth do Windows e se comunica diretamente com um adaptador Bluetooth USB.

- **WinUSB**: o driver USB genérico assinado pela Microsoft.
- **BTstack**: uma pilha Bluetooth com código-fonte disponível (licença não comercial). A BTstack implementa HCI, L2CAP, AVDTP e A2DP no modo de usuário.

**Vantagens**:
- Sem custo de assinatura de drivers
- Não exige o modo de assinatura de teste
- Não é preciso desativar a Inicialização Segura
- Todo o código é executado no modo de usuário (depuração mais fácil)

**Desvantagens**:
- Exige um adaptador Bluetooth USB dedicado (separado do Bluetooth integrado do Windows)
- Enquanto o adaptador usa o WinUSB, o Bluetooth do próprio Windows não pode usá-lo, exceto por meio do [compartilhamento com o Windows](../shared-radio-dev) (experimental, modo de desenvolvedor)
- O adaptador USB encontra os dispositivos com uma busca (GAP inquiry), ou o usuário digita manualmente o endereço de um dispositivo

**Como funciona**:
1. O usuário atribui o WinUSB a um adaptador Bluetooth USB, no aplicativo (**Adaptadores > Substituir pelo driver WinUSB**, consulte [Atribuição do driver](#driver-assignment)) ou com o Zadig
2. O crate `hci-transport` abre o adaptador por meio do WinUSB com `nusb` e o conecta à BTstack como transporte HCI

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as Adaptador USB
    participant Sink as Fones de ouvido
    App->>Ad: Abertura via WinUSB,<br>reset / inicialização HCI
    opt O adaptador precisa de firmware
        App->>Ad: Carregamento do firmware
    end
    App->>Sink: Conexão ACL
    Note over App,Sink: SSP Just Works na primeira conexão<br>(a chave de conexão é salva)
    App->>Sink: Canal L2CAP, PSM 0x0019<br>(sinalização AVDTP)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Endpoints de transmissão e codecs
    App->>Sink: SET_CONFIGURATION<br>(codec selecionado), OPEN, START
    loop Durante a transmissão
        App->>Sink: Pacotes de mídia<br>AVDTP via L2CAP
    end
```

### Etapas de recuperação do USB {#usb-recovery-steps}

O transporte USB mantém as etapas de recuperação que os adaptadores reais exigiram na v1, para que a sessão seguinte encontre um controlador ocioso:

- Redefine os pipes de eventos e de ACL ao abrir o adaptador
- Tenta novamente uma leitura de eventos que falhou
- Aplica um tempo limite aos comandos HCI
- Envia HCI Reset ao fechar o adaptador, exceto para um controlador que ainda está no bootloader

### A pilha própria do BlueCaster via USB {#bluecasters-own-stack-on-usb}

A pilha própria do BlueCaster (`bt-stack-host`) usa o mesmo transporte USB. Ela é a única pilha fora do Windows. No Windows, a variável de ambiente `BLUECASTER_STACK=rust` seleciona essa pilha para desenvolvimento.

- **Linux**: O transporte toma o adaptador do driver Bluetooth do kernel por meio do usbfs e devolve o adaptador a esse driver ao fechar. O microfone do headset usa transferências isócronas. A cópia do `nusb` incluída no BlueCaster acrescenta suporte a elas.
- **macOS**: O transporte acessa o adaptador pelo IOKit. O microfone do headset usa transferências isócronas, como no Linux. O microfone ainda não foi testado com um adaptador.
- **Firmware**: O `bt-stack` executa os carregadores de chip do `bt-chips` antes de configurar o controlador. O `realtek_common` cobre a maioria dos chips Realtek (RTL8761B e outros). O `bt-stack` recusa chips Realtek que não têm carregador.
- **Ordem dos pacotes**: Os eventos e os dados ACL chegam por endpoints USB diferentes, então podem chegar fora de ordem. O `bt-engine` retém os dados de uma nova conexão até chegar o evento que anuncia essa conexão.
- **LE Audio**: O `bt-stack-host` também reproduz LE Audio, transmissões Auracast e áudio para aparelhos auditivos (ASHA). A ferramenta Receptor LE Audio também funciona nele. Por enquanto, essa parte só foi executada com o emulador. O `bt-engine` reconhece os dados ISO recebidos no pipe bulk pelo handle da transmissão.

### A pilha própria do BlueCaster sobre o driver Bluetooth do kernel (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

Neste caminho, o driver Bluetooth do kernel mantém o adaptador e carrega o firmware. O BlueCaster troca pacotes HCI com o controlador por um socket HCI bruto no modo de canal de usuário, que dá a um único programa o uso exclusivo do controlador.

- **Programa auxiliar**: Abrir o canal exige `CAP_NET_ADMIN`. Somente o `bluecaster-hci-open` tem essa capacidade. O núcleo inicia o programa auxiliar com uma ponta de um par de sockets como entrada padrão. O programa auxiliar desliga o controlador, abre o canal, abre mão da capacidade, passa o socket ao núcleo e encerra. O `hci-open-proto` define os argumentos do programa auxiliar e as respostas dele ao núcleo.
- **Firmware**: O `bt-stack` não executa os carregadores de chip, então os chips Realtek também funcionam.
- **Pacotes**: Cada leitura e cada gravação transporta um pacote inteiro. O socket recusa pacotes ACL com mais de 1023 bytes de dados, então o `bt-engine` mantém os pacotes dentro desse limite.
- **Sem suporte**: Links de voz. O kernel aceita os pacotes, mas não os envia ao adaptador.
- **Devolução**: Quando o socket é fechado, mesmo depois de uma falha, o kernel devolve o controlador ao sistema, desligado. Em um encerramento normal, o BlueCaster redefine o controlador antes. Depois de uma falha, os fones de ouvido conectados continuam conectados até que o controlador seja ligado novamente.

O grupo de testes `hci-socket` do `bluecaster-emu-test` testa esse caminho com um adaptador USB virtual no kernel. O grupo `usb` usa o mesmo adaptador virtual para testar os links de voz via usbfs.

### Escolha entre os dois caminhos (Linux) {#choosing-between-the-two-paths-linux}

O `adapter_way`, no `bluecaster-core`, lista cada adaptador físico uma única vez e decide como abri-lo. Ele associa um controlador do kernel ao dispositivo USB correspondente pela ID da instância. Um controlador integrado que não está no USB só pode usar o driver do kernel.

- **Automático**: O BlueCaster abre o adaptador diretamente se tiver acesso ao dispositivo USB e o chip não precisar de firmware. Se o chip precisar de firmware, o BlueCaster usa o driver do kernel, que já carregou o firmware. Os carregadores do próprio BlueCaster ainda não foram testados em hardware real. Se apenas um caminho funcionar, o BlueCaster usa esse caminho.
- **Forçado**: A configuração `adapter_way` (`direct` ou `system`) ou a opção `--adapter-way` seleciona um dos caminhos. `--hci-socket hci0` dispensa essa escolha e abre esse controlador pelo driver do kernel.
- **Nenhum caminho funciona**: A lista de adaptadores mostra o motivo, e iniciar uma transmissão falha com a mesma mensagem.
- **Reconexão do adaptador**: O BlueCaster refaz a escolha sempre que a pilha é iniciada. Ele identifica o adaptador pela ID da instância, porque o kernel pode dar outro número ao controlador.
- **Falha no envio do firmware**: O BlueCaster verifica se os arquivos de firmware existem antes de escolher um caminho. Se o envio ao adaptador falhar depois disso, o BlueCaster não muda para o outro caminho.

## Estrutura dos crates {#crate-structure}

O código é um único workspace do Cargo (`Cargo.toml` na raiz do repositório).

- **Bibliotecas**: `crates/<layer>/<crate>`, uma pasta por camada.
- **Programas**: `app/src/core`, `app/src/ui`, `app/src/driver` e `app/src/hci-open`.
- O crate `aptx-adaptive`, incluído no repositório, é uma dependência por caminho de `codec-aptx-adaptive` e fica fora do workspace.
- Somente os crates `*-sys` (incluindo o `win-sys`) e os crates de terceiros em `crates/vendored` podem conter código `unsafe`. A CI verifica essa regra.

O áudio passa pelas camadas nesta ordem: audio → codecs → processing → profiles → stack → transport. Hoje o `cargo tree` confirma estas regras:

- Os crates de transport não dependem da pilha (`btstack-sys`, `bt-host`).
- Os crates de processing também não dependem da pilha.
- O `vendor-control` também não depende da pilha. Ele se comunica com um dispositivo conectado só pelos traits do `link-api`, que as duas pilhas implementam.
- O `bluecaster-core` também chama a pilha em execução só pelo `bt-api`. O `bt-config` contém a configuração com que uma pilha é iniciada. Só o `stack.rs` cita uma pilha pelo nome: o `bt-host` no Windows, ou o `bt-stack-host`, a pilha própria do BlueCaster. Os arquivos de chaves ficam no `bt-store` e a captura HCI, no `bt-hci`.
- A pilha não depende dos codificadores e não conhece nenhum codec. Uma pilha recebe seus endpoints de transmissão e cada configuração pelo `bt-api` como informações brutas de codec, e repassa os recursos de um dispositivo da mesma forma.
- A pilha não depende de nenhum crate que chame o sistema operacional, nem indiretamente. Ao iniciar a pilha, o núcleo entrega a ela o transporte como o trait `TransportSource` do `bt-hci`.

As setas contínuas vão de um crate para os crates que ele usa.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(traits)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"implementa"| api
    own["bt-stack-host<br>(pilha própria)"] -.->|"implementa"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"implementa"| hci
```

Outras dependências ainda não seguem essa ordem. Por exemplo, `auracast` usa o `bt-api`, de `stack`.

O código que chama o sistema operacional fica na camada responsável por ele:

- a camada de plataforma
- os crates de dispositivos da camada de áudio (`audio-capture`, `audio-render`, `audio-devices`)
- o `pcm-link`, a memória que dois processos compartilham para o áudio
- o `hci-transport`, a conexão com o adaptador
- o `input-helper`, que repassa ao Windows a entrada do teclado e do mouse
- os programas em `app/src` e o `ui-host`, que faz parte do programa da janela

Os outros crates obtêm o que precisam do sistema operacional por meio de um hook ou de um trait. Um crate responsável por essa parte do sistema fornece a implementação. Ao iniciar, o `bluecaster-core.exe` entrega ao núcleo uma implementação do `os-api`, com a qual o núcleo configura a maioria dos hooks (`os_hooks`).

O comando `python tools/check_layers.py` verifica essas regras e também é executado na CI. O script lista cada exceção com o motivo.

| Pasta | Crate | O que faz |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | Captura WASAPI (crate `wasapi`): loopback do sistema, dispositivo virtual, um aplicativo (loopback de processo), o cabo virtual próprio do BlueCaster; no Linux, captura PipeWire (crate `pipewire`): dispositivo de saída padrão, dispositivo de saída próprio do BlueCaster, um aplicativo; no macOS, captura Core Audio (crate `cpal`): um dispositivo de saída ou de entrada, um aplicativo; lista de aplicativos, tom de teste, reabertura de uma fonte que parou (`supervise`) |
| `crates/audio` | `audio-render` | Reprodução: o microfone do headset e a música da ferramenta de receptor A2DP em um dispositivo de saída (WASAPI, Core Audio ou PipeWire), o dispositivo de microfone próprio do BlueCaster no Linux, arquivos WAV, sinais de teste em uma segunda saída |
| `crates/audio` | `audio-devices` | Os dispositivos de áudio do sistema: listas de dispositivos, dispositivo padrão, volume de saída, volume por aplicativo (Mixer de volume, somente no Windows e no Linux) |
| `crates/audio` | `audio-driver-proto` | As mensagens entre o aplicativo e o driver de áudio virtual do próprio BlueCaster |
| `crates/audio` | `pcm-link` | PCM entre dois processos: um buffer circular sem bloqueios em memória compartilhada e um evento de ativação |
| `crates/audio` | `resample` | Converte a taxa de amostragem do áudio em tempo real nos sistemas cuja API de áudio não faz isso. A conversão é limitada em banda e pode ser executada com segurança em um callback de áudio |
| `crates/audio` | `test-signal` | Sinais de teste para medições (tom, varredura, ruído, cliques) e os arquivos WAV deles |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | Compilam os codificadores em C e os expõem; um crate por biblioteca, para que cada licença fique separada |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | Compilam os decodificadores LDAC e LHDC V5 da ferramenta de receptor A2DP e os expõem |
| `crates/codecs` | `sbc-voice-sys` | Compila os codecs que acompanham o BTstack, separados da pilha: o decodificador SBC, o codificador e o decodificador mSBC, a ocultação de pacotes CVSD perdidos |
| `crates/codecs` | `a2dp-caps` | Os codecs A2DP e os tipos da negociação deles, sem codificadores: a tabela de codecs (`CodecKind`), o formato da Codec Information de SBC e AAC, o trait `Negotiate` com a `Offer` que ele lê, os tipos de configuração, os ajustes do modo de desenvolvedor |
| `crates/codecs` | `codec-api` | O contrato dos codificadores: o trait `Encoder` com seus tipos de configuração e de erro, e o trait `Codec` dos descritores; nada específico de um só codec |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | Um crate por família de codecs: o codificador dela e, numa família A2DP, também o código que lê a Codec Information dela (sempre incluído) e os descritores dos codecs dela (`Codec`). O codificador SBC é um port em Rust do codificador do Bluedroid, também para SBC XQ e FastStream; G.722 é escrito em Rust; os demais codificadores são wrappers seguros |
| `crates/codecs` | `codec` | O registro: fornece a negociação e o descritor de cada codec (`codec::negotiation`, `codec::descriptor`), cria o codificador dele, guarda o que um dispositivo oferece (`codec::caps::RemoteCaps`) e escolhe o codec. Cada família de codecs tem uma feature que inclui o codificador da família. Com a feature desativada, o BlueCaster ainda reconhece o codec entre os que um dispositivo oferece, mas nunca o usa |
| `crates/codecs` | `aptx-adaptive` | O codificador aptX Adaptive em Rust (incluído no repositório a partir de AKS-Logic/aptx-adaptive-linux, MIT) |
| `crates/codecs` | `le-game-codec` | Modo jogo: o codec de jogo dos dongles LE Audio para jogos, com codificador e decodificador |
| `crates/codecs` | `a2dp-sink` | O lado de recepção da ferramenta de receptor A2DP: desempacota e decodifica o que uma fonte envia |
| `crates/processing` | `pipeline` | Buffers circulares de PCM, conversão de formato, downmix, codificação, payloads de mídia, cadência de envio, ABR |
| `crates/processing` | `media-queue` | Leva o áudio codificado das threads de codificação até a pilha: o buffer circular de pacotes de mídia, as filas de SDU do LE Audio, as estatísticas do link |
| `crates/processing` | `le-stream` | O que as threads de codificação e o código do LE Audio compartilham: a configuração de uma transmissão (canais, codec e tempos) e a fila de áudio codificado entre eles |
| `crates/processing` | `multi-output` | Envia uma captura para várias saídas: os atrasos que mantêm as saídas sincronizadas, um par com uma saída para cada ouvido, a taxa de bits que as saídas compartilham |
| `crates/processing` | `chain-api` | O contrato dos módulos de processamento de áudio: um trait para o processamento espacial antes de o áudio ser dividido entre as saídas, outro para o processamento de uma única saída e uma forma de mudar as configurações durante a reprodução |
| `crates/processing` | `spatial-matrix` | O mixer de matriz (modo de desenvolvedor), o primeiro módulo espacial: mistura os canais da fonte para cada saída e aplica o atraso, a polaridade, o equalizador e o crossover da saída |
| `crates/processing` | `dsp`, `speaker-layout` | Equalizador, noise gate e limitador; o alto-falante de cada canal e a mixagem para estéreo |
| `crates/profiles` | `le-audio` | LE Audio: a lógica sem BTstack nem Windows (números atribuídos, LTV, PDUs de PACS / ASCS, predefinições, os modelos CSIP / VCP / MCP / CCP) |
| `crates/profiles` | `auracast` | Transmissões Auracast: a configuração e o volume de uma transmissão, 5.1 enviado por dois adaptadores, o assistente que instrui os receptores a reproduzir a transmissão |
| `crates/profiles` | `voice-link` | O áudio do microfone do headset: a captura convertida em mono (downmix) para o envio e os codecs de voz CVSD / mSBC / LC3-SWB em payloads SCO. O `audio-render` reproduz o microfone no dispositivo de saída escolhido ou, no Linux, o oferece aos aplicativos como dispositivo de entrada |
| `crates/profiles` | `lan-audio` | Conexão de áudio entre PCs: PCM de um PC para outro pela rede local, pareado e criptografado |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Teclados e mouses: os relatórios HID são decodificados em eventos de tecla e de mouse. Um processo auxiliar na sessão do usuário os repassa ao Windows. O `hid-types` contém os tipos de entrada que o `bt-api` usa. O `hid-bridge` mostra controles de jogo e touchpads no Windows como dispositivos USB. |
| `crates/profiles` | `link-api` | Como o código acima da pilha se comunica com um dispositivo conectado: um trait para cada um de RFCOMM, L2CAP, GATT e SDP, e os tipos de dados deles. O `bt-api` também inclui tudo isso |
| `crates/profiles` | `vendor-control` | Os protocolos de controle próprios dos fabricantes de fones (controle de ruído, equalizador, multiponto, bateria, configurações de codec) por RFCOMM, L2CAP clássico e GATT |
| `crates/stack` | `btstack-sys` | Compila a BTstack com `cc` (MSVC), declarações FFI escritas à mão e wrappers seguros, `btstack_config.h`. A BTstack só pode ser chamada na thread do seu loop de execução, o que o token `!Send` `Stack` garante |
| `crates/stack` | `bt-host` | Executa a BTstack em uma thread própria, controlada por comandos e eventos tipados: GAP, A2DP Source, AVRCP, SDP, canais RFCOMM para a passagem direta (`rfcomm.*`), os serviços SDP de um dispositivo, AFH, a execução dos carregadores de chip, da sondagem do chip e dos scripts do chip do `bt-chips`, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | O necessário para iniciar uma pilha, sem a pilha: `HostConfig`, o nome do adaptador, a política de canais AFH, o tempo limite de descarte dos pacotes de mídia |
| `crates/stack` | `bt-api` | A API independente da pilha para o código acima dela: um trait por função (a transmissão A2DP, o volume e os botões, o link de voz, o LE Audio, as transmissões broadcast, os aparelhos auditivos, os teclados e mouses, o pareamento, a busca de dispositivos, RFCOMM, L2CAP, GATT, SDP), os tipos de dados deles e os endpoints de transmissão A2DP como informações brutas de codec. O `bt-host` (`BtHost`) e o `bt-stack-host` (`StackHost`) implementam os traits |
| `crates/stack` | `bt-store` | Os arquivos de pareamento: chaves de conexão, vínculos LE, chaves LE obtidas do Windows, conjuntos coordenados, o cache GATT e os descritores HID. A pilha os usa enquanto está em execução, e o núcleo os altera enquanto a pilha está parada |
| `crates/stack` | `bt-stack-host` | A pilha própria do BlueCaster por trás do `bt-api`: a política de conexão, as chaves de conexão, os eventos e as linhas do registro |
| `crates/stack` | `bt-stack` | Executa o `bt-engine` em uma thread própria, com o transporte, a captura HCI, os temporizadores e a fila de mídia. Antes disso, executa os carregadores de chip do `bt-chips`. Também executa a sondagem do chip e os scripts do chip |
| `crates/stack` | `bt-engine` | As máquinas de estados da pilha própria do BlueCaster, sem E/S, threads nem relógio: HCI, conexões ACL, L2CAP, SDP, fonte e receptor AVDTP, AVRCP, RFCOMM, HFP, host HID e LE com cliente GATT, pareamento e transmissões ISO |
| `crates/stack` | `bt-proto` | Codifica e interpreta os pacotes Bluetooth para o `bt-engine`: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. Não guarda nenhum estado |
| `crates/transport` | `bt-hci` | O contrato entre a pilha e os transportes HCI dela: pacotes, solicitações de controle USB, o caminho de volta para a pilha; a captura HCI (`.pklg`) |
| `crates/transport` | `hci-transport` | HCI via USB ("H2") com `nusb` (WinUSB, IOKit no macOS, usbfs no Linux) ou pelo driver para Windows próprio do BlueCaster, H4 via TCP para um controlador virtual (`tools/bluecaster-emu`) e, no Linux, HCI pelo socket bruto que o `bluecaster-hci-open` abre. Também compartilha um adaptador com a pilha Bluetooth do próprio sistema (`shared`, experimental) |
| `crates/transport` | `bt-chips` | A inicialização do controlador antes do HCI: os carregadores de chip (`bringup`), a busca do firmware, a sondagem do chip e os scripts do chip, a detecção de chips |
| `crates/transport` | `hci-socket-sys` | As chamadas de sistema do Linux que tomam um controlador do driver Bluetooth do kernel: abrir o socket, desligar o controlador, fazer o bind. Usado pelo `bluecaster-hci-open` e pelo receptor de teste `bluecaster-sink` |
| `crates/transport` | `hci-open-proto` | Os argumentos que o núcleo passa ao `bluecaster-hci-open` e as respostas do programa auxiliar |
| `crates/transport` | `driver-proto` | As mensagens entre o aplicativo e o driver USB próprio do BlueCaster |
| `crates/transport` | `driver-logic` | O que o driver USB próprio do BlueCaster decide sem chamar o Windows, para poder ser testado sem o kit de drivers. Somente o driver o usa |
| `crates/transport` | `driver-info` | O que o Windows sabe sobre um adaptador USB e seu driver, como dados simples: o dispositivo com seus IDs e seu status, os INFs dos pacotes de driver, os pacotes gerados por ferramentas como o Zadig e o driver instalado. O `win-sys` lê os dados; o `bt-chips` e o núcleo os utilizam |
| `crates/platform` | `win-sys` | APIs do Win32 sem biblioteca Rust: MMCSS, o dispositivo de áudio padrão (IPolicyConfig), a API de WLAN (AFH), notificações de energia, a chave Run, as teclas de mídia, a DACL do pipe, a elevação, a atribuição do driver WinUSB (SetupAPI) e o Bluetooth do próprio Windows (rádios, dispositivos pareados e chaves de conexão) |
| `crates/platform` | `mac-sys` | APIs do macOS sem biblioteca Rust segura: o agendamento das threads de áudio, o tipo de conexão de um dispositivo de áudio, o volume dele, o dispositivo padrão, as notificações quando os dispositivos mudam, o relógio compartilhado, suspensão e retomada, a fonte de energia, a versão do macOS, o tempo de CPU e as threads do processo, a desativação do App Nap para o processo, os canais Wi-Fi, o ícone na barra de menus, a cor de destaque, os aplicativos que estão gravando, os taps que gravam o que um aplicativo ou dispositivo reproduz, as notificações do aplicativo, os atalhos de teclado que funcionam em todos os aplicativos e o pressionamento de teclas de mídia. Fica vazio nos outros sistemas |
| `crates/platform` | `linux-sys` | Serviços do Linux sem biblioteca Rust segura: aumenta a prioridade das threads de áudio (com o RealtimeKit via D-Bus ou chamando o kernel diretamente) e usa o D-Bus para suspensão e retomada, dispositivos pareados com o sistema, players de mídia, notificações da área de trabalho, o ícone na área de notificação e as frequências do Wi-Fi (lidas no NetworkManager). Fica vazio nos outros sistemas |
| `crates/platform` | `os-api` | O que o núcleo precisa do sistema operacional, com um trait por função (arquivos criptografados, adaptadores USB, o Bluetooth do Windows, Wi-Fi, energia, informações do sistema, o processo, entrada e nomes), e seus tipos de dados |
| `crates/platform` | `os-host` | Implementa os traits do `os-api`: com o `win-sys` no Windows, com o `mac-sys` no macOS e com o `linux-sys`, o kernel e o D-Bus no Linux |
| `crates/platform` | `ipc` | Os tipos do protocolo compartilhados pelo núcleo e pela janela (serde; tipos TypeScript gerados com `ts-rs`), o enquadramento das mensagens e o socket de domínio Unix para Linux e macOS |
| `crates/platform` | `service-trust` | Consulta o Windows sobre o serviço do BlueCaster e verifica se um pipe realmente pertence ao serviço |
| `crates/platform` | `session-host` | Executa o trabalho vinculado à sessão (listas de dispositivos, captura, reprodução) por trás de uma única fachada, `SessionHost`, seja no processo do núcleo ou no agente de sessão (`--session-agent`) por meio de um pipe nomeado |
| `crates/platform` | `extern-version` | Verifica na compilação se cada biblioteca em `extern/` está no commit listado em `extern/versions.txt` |
| `crates/app` | `bluecaster-core` (diretório `core`) | A máquina de estados, as reconexões, suspensão / retomada, os perfis, as configurações e a migração da v1, a sincronização de volume, o silenciamento da saída, a verificação de atualizações, o download do firmware Realtek, o cliente do teste com receptor, as estatísticas |
| `crates/app` | `ui-model` | A lógica da janela sem a janela: o estado do núcleo como a janela o vê, as traduções, a formatação e as regras das telas; um simples `cargo test` cobre tudo isso |
| `crates/app` | `ui-host` | A parte do processo da janela fora da interface: a conexão com o núcleo, as atualizações dentro do aplicativo (assinaturas verificadas com `minisign-verify`), o complemento de serviço, o controle de instância única e o registro. Fora do Windows, não há complemento de serviço, e as atualizações são anunciadas, mas não instaladas |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | Crates de terceiros com alterações do BlueCaster, usados no lugar das versões do crates.io |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: núcleo, área de notificação (`tray-icon` em um loop de eventos `tao`; D-Bus no Linux), servidor IPC, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: as telas, os controles e o tema, construídos sobre o GPUI (`gpui-kit`), e a janela da área de notificação. No macOS, há um ícone na barra de menus (`os/macos`) e não há janela da área de notificação; `os/windows` e `os/portable` contêm o código que difere |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: o auxiliar elevado. Os comandos `audio-cable` dele usam o crate `audio-cables` do workspace do driver de áudio (`drivers/bluecaster-audio/cables`) |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | O programa auxiliar do Linux que toma um controlador do driver Bluetooth do kernel para o núcleo. Com um adaptador compartilhado, também abre o nó de dispositivo do kernel para controladores virtuais |

## Caminho do áudio e threads {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["Saída de áudio do sistema<br>(loopback / dispositivo virtual / um aplicativo)"]
    out --> cap["thread capture:<br>WASAPI, orientada a eventos<br>(geralmente float32, 44.1–96 kHz)"]
    cap -->|"buffer circular<br>sem bloqueios (PCM)"| enc["thread encode:<br>conversão, downmix, codificador,<br>payload de mídia + cabeçalho RTP, ABR"]
    enc -->|"buffer circular sem<br>bloqueios (pacotes)"| stack["thread bt-runloop: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → adaptador Bluetooth USB → rádio"]
    usb -.-> hp["Fones de ouvido / alto-falantes"]
```

| Thread | Prioridade | Trabalho |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | Lê o WASAPI; preenche com silêncio os trechos sem som |
| encode | MMCSS "Pro Audio" | Converte o PCM para o formato de entrada do codificador, codifica blocos inteiros do codificador (o restante espera a próxima rodada) e empacota os quadros em payloads de mídia, em rodadas de cerca de 10 ms para que os pacotes saiam de forma regular |
| bt-runloop | -- | O loop de execução da BTstack; envia um pacote da fila sempre que o L2CAP pode enviar. Cada vez que um pacote entra na fila, a fila de envio (64 pacotes) descarta os pacotes que esperam há 100 ms (350 ms quando o adaptador não descarta pacotes), começando pelo mais antigo. Somente os pacotes do canal de mídia são descartáveis (flushable): o adaptador descarta um pacote que não conseguiu entregar em 100 ms |
| USB | -- | Transferências WinUSB: três leituras em andamento em cada pipe IN (eventos, dados ACL), uma fila de escrita para os comandos e outra para os dados ACL (até 8 transferências em andamento) |
| core | Normal | Máquina de estados, IPC (tokio; as filas da passagem direta RFCOMM, por conexão), configurações, estatísticas (4 Hz), verificação de atualizações |

- **Sem alocação nem bloqueios**: depois que uma transmissão começa, o caminho do áudio não aloca memória nem adquire nenhum bloqueio.
- **Estatísticas**: contadores atômicos que o núcleo lê quatro vezes por segundo.
- **Acesso à BTstack**: a BTstack não é thread-safe, por isso as outras threads enviam a ela comandos que são executados na thread bt-runloop.

### Prioridade das threads no Linux {#thread-priority-on-linux}

A tabela acima mostra as prioridades no Windows. No Linux, cada thread de áudio solicita uma prioridade mais alta ao iniciar. O `linux-sys` tenta estes métodos em ordem e usa o primeiro que funcionar:

1. Uma prioridade de tempo real do RealtimeKit, um serviço do sistema incluído na maioria dos ambientes de desktop. O RealtimeKit só funciona para usuários conectados no próprio computador, não por SSH.
2. Uma prioridade de tempo real definida diretamente. Funciona para o root e para usuários cujo limite (`ulimit -r`) permita.
3. Um valor nice de -11 do RealtimeKit.
4. O mesmo valor nice definido diretamente, se o limite do usuário (`ulimit -e`) permitir.

Se todos os métodos falharem, a thread mantém a prioridade normal. O registro mostra cada resultado uma única vez.

| Threads | Prioridade de tempo real |
|:--------|:-------------------|
| Encode, pilha Bluetooth, transferências USB, socket HCI | 20 |
| Capture (só preenche os trechos sem som), tom de teste, som recebido de outro PC | 15 |
| Threads de rede da conexão de áudio entre PCs | Nenhuma, apenas um valor nice |

- **O som capturado** chega em uma thread do PipeWire. O PipeWire define a prioridade dessa thread.
- **Threads descontroladas**: se uma thread de tempo real usar a CPU por 150 ms sem pausa, o `linux-sys` devolve todas as threads de áudio do BlueCaster à prioridade normal. O som continua, e o restante do sistema segue respondendo.

## Núcleo e IPC {#core-and-ipc}

A janela se comunica com o núcleo pelo pipe nomeado do usuário `\\.\pipe\bluecaster-<user SID>`. A DACL do pipe permite acesso apenas a esse usuário. As mensagens são quadros JSON prefixados pelo comprimento.

No Linux e no macOS, o núcleo troca as mesmas mensagens por um socket de domínio Unix que só o usuário pode abrir. Consulte [Integração (IPC)](integration#socket) para ver o caminho.

### Sequência de conexão {#connection-sequence}

A janela se conecta como qualquer outro cliente. Consulte [Integração (IPC)](integration#handshake) para ver o handshake, os eventos e as solicitações.

- Se o núcleo responder `reject`, a janela informa que os dois programas são de versões diferentes.
- Se a janela perder uma revisão, ela solicita um novo instantâneo.

### Erros, assinaturas e outros clientes {#errors-subscriptions-and-other-clients}

- **Outros programas** usam o mesmo pipe ou socket; consulte [Integração (IPC)](integration).
- **Os erros** são códigos com parâmetros (por exemplo, `adapter.driver_missing`), não textos. A janela os traduz e mostra a solução ao lado da mensagem.
- **Os dados de alta frequência** (qualidade da conexão, o registro) são enviados apenas enquanto uma tela está inscrita para recebê-los.

### Máquina de estados da conexão {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Iniciar
    Connecting --> Streaming: transmissão iniciada
    Connecting --> Idle: parado
    Connecting --> Error: falha de inicialização /<br>conexão / codec
    Streaming --> Reconnecting: conexão perdida
    Reconnecting --> Streaming: reconectado
    Reconnecting --> Error: falha na reconexão
    Reconnecting --> Idle: Parar
    Streaming --> Idle: Parar
    Error --> Connecting: Iniciar novamente
```

| Situação | Tentativas |
|:----------|:---------|
| Falha na conexão | Até 3 |
| Conexão perdida: fones fora do alcance | 3 imediatamente e depois mais 10 em cerca de 9 minutos. Uma configuração do modo de desenvolvedor muda as tentativas posteriores |
| Conexão perdida: fones que foram desligados e conectados novamente | Até 3 |
| Conexão perdida após reiniciar a pilha (depois da suspensão ou depois que um adaptador parou de funcionar) | Até 10 |

O BlueCaster não tenta alcançar fones que foram desligados ou trocados para outro dispositivo, porque isso poderia tirar os fones de um celular. Em vez disso, o BlueCaster espera que os fones se reconectem.

Quando o PC entra em suspensão, o núcleo para a BTstack sem contar a conexão perdida como falha. O núcleo reconecta quando o PC sai da suspensão.

## Atribuição do driver {#driver-assignment}

O Windows 8 e as versões posteriores incluem o driver WinUSB assinado pela Microsoft (`winusb.inf`). O `bluecaster-driver.exe` faz o mesmo que "Atualizar driver > Permitir que eu escolha > WinUsb Device" do Gerenciador de Dispositivos, por meio da SetupAPI:

1. Abre o adaptador pela ID da instância do dispositivo.
2. Grava um valor `DeviceInterfaceGUIDs` em `Device Parameters`, para que o WinUSB registre uma interface de dispositivo para o adaptador.
3. Seleciona o modelo "WinUsb Device" de `%SystemRoot%\INF\winusb.inf` e o instala com `DiInstallDevice`.
   - O driver incluído no Windows é assinado, por isso nenhum certificado é instalado.
   - Já o Zadig e a libwdi assinam um INF gerado com um certificado autoassinado.
4. **Restaurar**: remove o dispositivo (`DiUninstallDevice`) e o enumera novamente.
   - O Windows então escolhe de novo o driver mais bem classificado (normalmente o `BthUSB` ou o driver do fabricante).
   - O driver anterior do adaptador fica registrado na pasta de configurações (`adapters\driver\`) e é comparado com o resultado após a restauração.
   - `restore --records <folder>` restaura todos os adaptadores registrados em uma única execução elevada. O desinstalador usa esse comando depois de perguntar ao usuário.

**Elevação**:
- O núcleo nunca é executado como administrador.
- Para uma atribuição ou restauração, o núcleo inicia o auxiliar com uma solicitação do UAC (`ShellExecuteEx` "runas") e lê o resultado JSON do auxiliar.
- Listar os adaptadores e seus drivers não exige elevação.

**Driver próprio do BlueCaster** (experimental, modo de desenvolvedor):
- `assign --method driver` instala no adaptador o driver próprio do BlueCaster em vez do WinUSB. Sem `--method`, o auxiliar atribui o WinUSB.
- O pacote do driver precisa estar na pasta `driver`, ao lado do `bluecaster-driver.exe`. Nenhuma versão inclui o pacote ainda, então a atribuição falha com `driver_package_missing`.
- A **restauração** funciona da mesma forma para os dois drivers.
- A [nota para desenvolvedores](../driver-method-dev) descreve o driver e o estado atual dele.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (elevado)
    participant Win as Windows (SetupAPI)
    Core->>Drv: início com uma solicitação do UAC
    alt Atribuir
        Drv->>Win: DeviceInterfaceGUIDs<br>em Device Parameters
        Drv->>Win: instalar winusb.inf<br>(WinUsb Device)
    else Restaurar
        Drv->>Win: remover o dispositivo<br>e enumerá-lo novamente
        Win->>Win: escolhe de novo o<br>melhor driver
    end
    Drv-->>Core: resultado (JSON)
```

## Módulos principais {#key-modules}

### Escolha do codec (`codec::caps`) {#codec-choice-codeccaps}

O `codec::caps` lê o que o dispositivo remoto oferece e decide com qual codec, taxa de amostragem e qualidade transmitir.

```mermaid
flowchart TD
    mode{"Codec do perfil"} -->|"Automático"| pick["Transmitir com o codec<br>que o Automático escolhe"]
    mode -->|"Um codec específico"| offers{"O dispositivo oferece<br>esse codec?"}
    offers -->|"Sim"| use["Transmitir com<br>o codec escolhido"]
    offers -->|"Não"| forced{"Escolhido no cartão<br>mesmo assim?<br>(codec_forced)"}
    forced -->|"Sim"| use
    forced -->|"Não (perfil ou --fallback)"| pick
    forced -->|"Não (linha de comando)"| err["Informar um erro"]
```

- **Recursos do dispositivo remoto**: analisa os elementos padrão de SBC e AAC e os codecs de fabricante.
  - O aptX LL é reconhecido com os dois Vendor IDs.
  - O aptX Adaptive é reconhecido em receptores R1 e R2 e só pode ser usado com 48 kHz estéreo.
- **Escolha do codec**: o modo Automático escolhe o codec com a maior qualidade de som que o dispositivo remoto oferece.
  - Um codec escolhido no próprio cartão, mesmo que o dispositivo remoto não o ofereça (o `codec_forced` do perfil), é solicitado assim mesmo, sem alternativa (`RemoteCaps::forcing`).
  - Um codec cujo cartão oferece mais do que o dispositivo remoto informa (`unlisted_options`) é configurado a partir de `RemoteCaps::unlisted`.
- **Configuração de seleção automática** (`auto_codec`, Codecs > Selecionar automaticamente o codec de maior qualidade): enquanto essa configuração está ativada, todos os perfis A2DP usam o modo Automático, com as configurações padrão desse modo.
  - Uma única configuração para todos os dispositivos desde o esquema 5.
  - O perfil do dispositivo mantém o codec escolhido para quando a configuração for desativada.
- **Ordem dos codecs**: segue a ordem que o usuário definiu arrastando os cartões do dispositivo (o `codec_order` do perfil; `codec::AutoOrder`, vazio significa maior qualidade de som primeiro).
  - A ordem vale para a escolha do Automático e para a alternativa de um codec escolhido, inclusive com a seleção automática.
  - FastStream, Opus 05 e SSC nunca são a escolha do Automático nem uma alternativa.
- **Taxa de amostragem da família aptX**: 44.1 ou 48 kHz, entre as taxas que o dispositivo remoto anuncia. O WASAPI reamostra a captura.
  - O aptX Adaptive usa 48 kHz, ou 96 kHz quando essa taxa é escolhida, a qualidade é Alta e o receptor é R2 e anuncia 96 kHz.
- **Taxa de amostragem em Automático** (também com a seleção automática): solicita 48 kHz. Se o receptor não anunciar 48 kHz, o seletor de cada codec escolhe a melhor taxa que o receptor anuncia (issue #86: não a taxa mais alta anunciada nem a taxa de mixagem do Windows).
- **Qualidade**: a qualidade do perfil é mapeada para os níveis que o codec oferece (`Quality::for_codec`, issue #86):

  | Codec | Qualidades |
  |:------|:----------|
  | LDAC | Alta / Média (`sq`) / Baixa (`mq`) |
  | LHDC V5 | Alta / Média-alta (`mhq`) / Média (`sq`) / Baixa (`mq`) |
  | aptX Adaptive | Alta / Baixa latência |
  | Todos os outros codecs | Alta (a maior taxa de bits que o dispositivo aceita) |

  Uma qualidade que o codec não tem mais (Standard / Mobile do aptX Adaptive, os níveis mais baixos do AAC) funciona como Alta.
- **Recursos registrados**: para cada codec que o dispositivo ofereceu, o `codec::caps` registra o que o dispositivo informa (`KnownCodecs.caps`: taxas de amostragem, profundidades de bits, taxa de bits máxima; `RemoteCaps::listed_*`). As configurações do codec então oferecem apenas esses valores. A faixa de bitpool do SBC já era registrada.

<details markdown="1">
<summary>Atualizar a partir das versões beta da 2.0.2</summary>

As versões beta da 2.0.2 tinham uma única ordem de codecs para todos os dispositivos, o `auto_order` do settings.json. Essa configuração agora é ignorada.

</details>

### Host Bluetooth (`bt-host`) {#bluetooth-host-bt-host}

**Responsabilidades**:

- **Pilha**
  - Executar a BTstack com o transporte HCI USB (ou TCP) em uma thread própria
  - Registrar os endpoints de transmissão: codecs de fabricante (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC), além de SBC (usado também pelo SBC XQ) e AAC: 12 no total. O limite da BTstack (`MAX_NR_AVDTP_STREAM_ENDPOINTS`) é maior, para a ferramenta de receptor A2DP e para mais fones ao mesmo tempo
  - Criar os registros SDP: A2DP Source, AVRCP Controller, AVRCP Target e HFP Audio Gateway (somente para o nível de bateria, enquanto essa configuração estiver ativada)
- **Conexões**
  - Gerenciar o pareamento SSP (Just Works, General Bonding; chaves de conexão persistentes)
  - Encerrar uma conexão semiaberta após o tempo limite de conexão, para que as novas tentativas funcionem
  - Tentar novamente uma conexão que falhou (até 3 tentativas) e distinguir as causas: sem resposta, conexão sem dados, o dispositivo encerrou a conexão, autenticação
  - Descartar uma chave de conexão que o dispositivo não reconhece mais e parear novamente
  - GAP inquiry para a busca de dispositivos
- **Controle do áudio e qualidade da conexão**
  - Volume absoluto do AVRCP e os botões dos fones de ouvido
  - Classificação de canais AFH do host e leituras de RSSI / AFH para a exibição da qualidade da conexão
- **Carregamento de firmware**
  - Os drivers de chipset da BTstack carregam o firmware da maioria dos chips Realtek e um arquivo `.hcd` da Broadcom que esteja na pasta de firmware
  - Os carregadores do `bt-chips` cobrem Intel, MediaTek, Qualcomm (incluindo AR30xx), o patch do driver da Broadcom para Windows e os chips Realtek cujo firmware só existe no driver da Realtek para Windows (`realtek_btnic`). O `bt-host` os executa na própria thread
  - A tela Adaptadores mostra o progresso do carregamento enquanto o adaptador é iniciado
- **Modo de desenvolvedor**
  - A sondagem do chip: o que um adaptador responde a comandos de leitura padrão, como relatório JSON em `logs\probe\`
  - Os scripts do chip: solicitações escritas como texto, executadas em um adaptador com WinUSB
  - Os serviços SDP que um dispositivo conectado informa
- **Captura HCI** (`.pklg`), incluindo o estabelecimento da conexão quando a captura começa com a conexão já em andamento

**Principais APIs da BTstack usadas**:
- `a2dp_source_create_stream_endpoint()` — Registrar os endpoints de codec
- `a2dp_source_establish_stream()` — Conectar ao receptor A2DP
- `a2dp_source_set_config_other()` — Configurar um codec específico do fabricante
- `a2dp_source_stream_send_media_payload_rtp()` — Enviar áudio codificado com cabeçalho RTP (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Enviar pacotes de mídia brutos sem cabeçalho RTP (aptX, aptX LL, FastStream) ou com o cabeçalho RTP próprio do BlueCaster (aptX Adaptive)

### Captura de áudio (`audio-capture`) {#audio-capture-audio-capture}

No Windows, o `audio-capture` usa a Windows Audio Session API:

- **Fontes**: loopback do sistema do dispositivo de saída padrão, loopback de um dispositivo (virtual) escolhido ou loopback de processo de um aplicativo e dos processos filhos dele (Windows 10 build 19041 ou posterior)
- **Formato**: entrega o formato de mixagem do modo compartilhado do dispositivo (geralmente float32). O pipeline o converte para o codificador.
- **Modo Aplicativo**: aguarda o aplicativo iniciar e volta a capturá-lo depois de uma reinicialização
- **No macOS** (`src/macos/`), captura por meio do Core Audio (crate `cpal`). A captura de um dispositivo de saída ou de um aplicativo requer o macOS 14.6 ou posterior.
  - O modo Aplicativo grava o som dos processos do aplicativo por meio de um tap do Core Audio e se adapta quando eles iniciam ou terminam. Os programas auxiliares dentro do pacote do aplicativo fazem parte dele.
  - Um dispositivo de saída que também tem entrada é gravado por meio de um tap do `mac-sys`, porque o `cpal` gravaria o microfone no lugar dele.
  - Nenhum dos dois tipos de tap foi testado em um Mac ainda.
- **No Linux** (`src/linux/`), captura por meio do PipeWire (crate `pipewire`).
  - O modo de aplicativo conecta todos os fluxos PipeWire do aplicativo à captura. O aplicativo continua tocando no próprio dispositivo de saída.
  - O loopback do sistema grava o dispositivo de saída padrão e passa para o novo dispositivo quando o padrão muda.
  - O dispositivo virtual é o dispositivo de áudio virtual próprio do BlueCaster (somente alto-falante). O dispositivo é o próprio fluxo de captura, então só existe durante uma captura e não precisa de driver. O [driver para Windows](../virtual-audio-driver-dev) com a mesma finalidade está em desenvolvimento.
  - O PipeWire converte o som para a taxa solicitada e entrega float32 na thread de tempo real do PipeWire.
- **Volume do aplicativo** (`audio-devices`): define o volume e o silenciamento de um aplicativo na saída padrão, como faz o Mixer de volume do Windows. No Linux, define o volume dos fluxos do PipeWire do aplicativo em todas as saídas.
  - O volume de uma sessão se aplica à captura por loopback.
  - Isso continua valendo mesmo enquanto o núcleo silencia essa saída durante uma transmissão com loopback do sistema (`bluecaster-core::mute_output`).

### Reprodução de áudio (`audio-render`) {#audio-playback-audio-render}

- **No Windows**, reproduz pelo WASAPI no modo compartilhado. O Windows converte a taxa de amostragem.
- **No macOS** (`src/macos/`), reproduz pelo Core Audio (crate `cpal`) na taxa atual do dispositivo. O BlueCaster converte a taxa de amostragem.
- **No Linux** (`src/linux/`), reproduz pelo PipeWire (crate `pipewire`), que converte a taxa de amostragem.
  - Sem um dispositivo escolhido, a reprodução acompanha o dispositivo de saída padrão.
  - O microfone do headset tem um dispositivo de entrada próprio, o **BlueCaster Microphone**. O dispositivo é o próprio fluxo de reprodução, então só existe enquanto o microfone está ativado e não precisa de driver.
  - Enquanto nenhum aplicativo grava desse dispositivo, o BlueCaster continua lendo o som do microfone e o descarta. Assim, um aplicativo que começa a gravar recebe o som atual.
  - A reprodução só foi testada em uma sessão do PipeWire com dispositivos silenciosos, ainda não em um computador com placa de som.

### Protocolos de fabricante (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Alguns fones de ouvido só oferecem um codec ou uma taxa de bits depois que o aplicativo do fabricante ativa um modo pelo serviço RFCOMM próprio dos fones. Cada módulo de fabricante faz o mesmo pela conexão do BlueCaster.

Os módulos ficam no crate `vendor-control`, que o `bluecaster-core` reexporta como `vendor`. O crate também tem módulos que não ativam nenhum codec. Esses módulos cuidam do controle de ruído, do equalizador, do multiponto ou do nível de bateria de AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL e Bowers & Wilkins.

Como um módulo reconhece os fones do seu fabricante:

- **Registro Device ID**: a ID do fabricante no registro decide.
- **Sem registro**: os fones são considerados do fabricante quando informam um serviço que só os fones desse fabricante oferecem.
- **ID do fabricante do chip no registro**: para vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme e Xiaomi, o serviço próprio do fabricante vale, seja qual for o fabricante indicado no Device ID (`Vendor::service_over_device_id`, `Vendor::claim`). O módulo da OPPO segue o Device ID sempre que ele existe.
- **Sem ID conhecida**: para SoundPEATS, QCY e Moondrop, só a opção **Sempre** em Desenvolvedor > Transmissão > Fabricantes ativa a troca de codec. Antes de qualquer gravação, esses módulos verificam as respostas do próprio dispositivo.
- **Sondagem**: quando nem o Device ID nem um serviço indica o fabricante, o controle de ruído consulta os módulos de alguns fabricantes, um de cada vez (`probe.rs`). Cada módulo envia uma leitura que não altera nada e só continua se a resposta estiver no formato do seu fabricante.
- **Nunca pelo nome do dispositivo**, porque o usuário pode alterá-lo.

A cada conexão, o núcleo grava no registro o Device ID (`vendor::device_id_text`, que sinaliza a ID de um fabricante de chips) e os fabricantes cujos serviços próprios o dispositivo informa (`vendor::makers_by_service`). O modo de desenvolvedor mostra o Device ID no cartão do dispositivo na guia Rádio (`RemoteChip.device_id`), para que os usuários possam informar IDs ainda desconhecidas.

Na tabela, todos os módulos a partir da Sony:

- são executados somente no modo de desenvolvedor e ainda não foram testados com fones reais
- usam a troca de codec genérica descrita abaixo da tabela

Esses módulos e o da Huawei são executados somente para um codec escolhido no perfil, nunca no Automático.

| Fabricante | Quando é executado | O que o módulo faz |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | Um perfil solicita LDAC e os fones não o informam | Ativa o modo "qualidade de som em primeiro lugar" dos fones e conecta novamente. Se o LDAC ainda não aparecer, o módulo desativa o modo outra vez nos fones em que o modo estava desativado |
| **OPPO** | Há uma transmissão com LHDC V5 (escolhido ou pelo Automático) | Solicita Hi-Res aos fones uma vez e reconecta uma vez para ler o que eles passam a informar. O resultado é registrado com os codecs do dispositivo (`device_codecs.json`) até que `device.forget_codecs` o apague. Se o Hi-Res não trouxer nada, o módulo o desativa outra vez nos fones em que estava desativado |
| **vivo / iQOO** | Antes da [verificação de LE Audio](#le-audio-check), quando o adaptador consegue transmitir LE Audio. O serviço próprio da vivo vale mesmo quando o Device ID indica outro fabricante (o dos TWS 5 Pro indica o fabricante do chip, a Bestechnic) | Ativa o modo jogo, porque os fones só oferecem LE Audio com esse modo. Se a verificação não encontrar LE Audio, o módulo desativa o modo jogo outra vez nos fones em que estava desativado. Se os fones usarem LE Audio no BlueCaster, o módulo mantém o modo jogo ativado |
| **Sony** | Um perfil solicita LDAC e os fones não o informam | Define o modo de conexão como prioridade para a qualidade de som e conecta novamente, por até 15 s, porque os fones podem reiniciar com a mudança. Se o LDAC ainda não aparecer, o módulo restaura o modo anterior |
| **Nothing / CMF** | Um perfil solicita LDAC ou LHDC V5 e os fones não o informam | Define a configuração de codec de alta resolução para esse codec e conecta novamente, por até 15 s, porque os fones podem reiniciar com a mudança. Os modelos que sabidamente não têm o codec não são alterados. Se o codec ainda não aparecer, o módulo restaura o valor anterior |
| **Soundcore** | Um perfil solicita LDAC e os fones não o informam | Ativa a configuração de LDAC dos fones e reconecta, como o módulo da Sony. Se o LDAC ainda não aparecer, o módulo desativa a configuração outra vez. Os últimos dígitos do UUID do serviço variam conforme o modelo. Por isso, o módulo compara apenas o prefixo do UUID e abre o UUID informado nos registros SDP dos fones |
| **EarFun** | Um perfil solicita LDAC, aptX, aptX HD ou aptX Adaptive e os fones não o informam | Lê a configuração de codec dos fones pelo serviço de porta serial e grava o valor que faz os fones oferecerem esse codec (LDAC ou a família aptX). Os fones reiniciam com a mudança. Como no caso da Sony, a transmissão conecta novamente, e o módulo restaura o valor anterior se o codec ainda não aparecer. Muitos dispositivos têm um serviço de porta serial. Por isso, o módulo não grava nada em um dispositivo que não responde à leitura no formato da EarFun |
| **Technics** | Um perfil solicita LDAC e os fones não o informam | Lê o modelo que os fones informam e só continua com modelos conhecidos da Technics. O serviço de controle é do fabricante do chip, e fones de outros fabricantes usam os mesmos comandos para outras finalidades. Em seguida, define um modo de conexão com LDAC. A configuração de multiponto é apenas lida: com três dispositivos permitidos, o módulo não grava nada |
| **Edifier** | Um perfil solicita LDAC e os fones não o informam | Ativa a configuração de LDAC pelo serviço próprio da Edifier (ou pelo serviço de porta serial), em um dos dois formatos de pacote da Edifier. Depois disso, os fones podem aceitar somente LDAC. Por isso, o módulo desativa a configuração outra vez se o LDAC não aparecer |
| **Audio-Technica** | Um perfil solicita LDAC e os fones não o informam | Define a preferência de codec como LDAC nos modelos com chip Realtek. Se o LDAC ainda não aparecer, o módulo restaura a preferência anterior. Nos modelos com outros chips, o módulo apenas lê |
| **UGREEN** | Um perfil solicita LDAC e os fones não o informam | Ativa a configuração Hi-Res pelo serviço de porta serial, mas só depois de uma leitura do estado com soma de verificação válida. Ao restaurar a configuração, o módulo reativa a conexão dupla e o modo jogo se os fones os tiverem desativado |
| **Cambridge Audio** | Um perfil solicita LDAC e os fones não o informam | Lê a lista de codecs ativados dos fones e adiciona o LDAC a ela, com o ID de fabricante GAIA próprio da Cambridge Audio. Nunca remove um codec que já estava na lista. Nesses fones, ativar o LDAC desativa o multiponto; o módulo não grava a configuração de multiponto. Se o LDAC não aparecer, o módulo remove somente o LDAC |
| **FiiO** | Um perfil solicita LDAC, aptX, aptX HD ou AAC e o receptor não o informa | O FiiO Control desativa todos os codecs que não estão marcados, por isso o módulo adiciona o codec à lista de codecs do receptor. O módulo nunca remove um codec e restaura a lista anterior se o codec ainda não aparecer. Somente os receptores cujo tipo de dispositivo o módulo conhece são alterados; os outros são apenas lidos |
| **SoundPEATS** | Um perfil solicita LDAC e os fones não o informam. Sem ID conhecida: somente com **Sempre** | Ativa a configuração de LDAC pelo serviço de porta serial, mas só quando o texto de versão do firmware informado pelos fones tem o formato da SoundPEATS. Com o multiponto ativado, o módulo não grava nada |
| **QCY** | Um perfil solicita LDAC e os fones não o informam. Sem ID conhecida: somente com **Sempre**. Requer o lado LE do adaptador (LE Audio ou aparelhos auditivos ativados) | Encontra os fones pelo anúncio LE, que contém o endereço clássico deles, e ativa a configuração de LDAC via GATT |
| **Moondrop** | Um perfil solicita LDAC e os fones não o informam. Sem ID conhecida: somente com **Sempre** | Ativa o LDAC com a configuração de codec do aplicativo, mas só quando a lista de recursos dos fones contém o recurso de codec da Moondrop |

Desenvolvedor > Transmissão > Fabricantes define quando cada módulo é executado (Automático, Sempre, Nunca) e oferece as opções próprias do fabricante.

Os módulos mais novos usam uma etapa genérica em vez de ter código próprio na transmissão: uma entrada `Vendor` com um `CodecSwitch` (os codecs que a configuração traz, `ask`, `set_back`). A transmissão consulta o primeiro fabricante cuja troca abrange o codec escolhido no perfil. Ela registra os codecs que a configuração não trouxe ou que já estavam ativados (`switch_asked` em `device_codecs.json`), para que os fones não sejam consultados a cada conexão. Um módulo marcado como `untested` é executado somente no modo de desenvolvedor.

#### Verificação de LE Audio em dispositivos clássicos (`le_gatt_check`) {#le-audio-check}

Alguns fones são compatíveis com LE Audio, mas não anunciam isso. Se o pareamento de um dispositivo clássico também forneceu chaves LE ao BlueCaster, o BlueCaster procura o LE Audio antes do início da primeira transmissão:

- O BlueCaster se conecta via LE e lê os serviços GATT. Um dispositivo que informa PACS e ASCS ganha um lado LE Audio, salvo com o lado clássico como um único dispositivo.
- O resultado é registrado em `device_codecs.json`, então a verificação é feita só uma vez por pareamento. Uma verificação que falhou é repetida em conexões posteriores, até 3 vezes no total.

Às vezes, a transmissão usa uma alternativa ao codec escolhido, e o Device ID ou o serviço próprio do fabricante indica um fabricante cujo aplicativo pode ocultar esse codec (`vendor::APP_HINTS`). Nesse caso, a tela Início mostra qual aplicativo verificar enquanto essa transmissão está em andamento. Nas outras páginas, a marca de aviso do codec indica o aplicativo. A dica não precisa de nenhum protocolo de fabricante e funciona para todos os usuários.

### Pareamentos (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **As chaves de conexão** são armazenadas em `link_keys.txt`.
- **Importação do Windows**: ao adicionar dispositivos, o núcleo pode importar as chaves que a pilha Bluetooth do Windows armazenou para o adaptador que o BlueCaster usa agora.
  - `bluecaster-driver.exe windows-keys` lê essas chaves (uma solicitação do UAC).
  - As chaves que o BlueCaster já tem são mantidas.
  - Os dispositivos de áudio importados são salvos com os nomes que têm no Windows.
- **O modo de desenvolvedor** mostra a chave de conexão de um dispositivo e os serviços SDP que o dispositivo informa.

#### Criptografia dos arquivos de chaves {#key-file-encryption}

- Os arquivos de chaves em `pairing\` (chaves de conexão, vínculos LE, conjuntos coordenados, chaves LE obtidas do Windows, chaves do Windows substituídas) são criptografados com DPAPI para o usuário do Windows (`win-sys::dpapi`).
- Outros usuários não conseguem lê-los, nem outro PC para o qual os arquivos sejam copiados.
- Os arquivos em texto simples de versões anteriores são lidos e regravados criptografados.
- No Linux e no macOS, o BlueCaster criptografa esses arquivos com uma chave guardada no chaveiro da área de trabalho ou nas Chaves do macOS (`os-host::secret_store`). Se o sistema Linux não tiver um chaveiro, os arquivos ficam em texto simples, mas só o usuário pode lê-los.
- Um arquivo que não pode ser descriptografado é mantido como `<name>.undecryptable`, e os dispositivos dele são pareados novamente.
- O próprio BlueCaster guarda o TLV LE da BTstack (o `TlvFile` de `bt-store`, com o conteúdo que o `btstack_tlv_windows` gravava).
- O `keys_for_windows.json`, que o auxiliar elevado lê durante uma restauração, continua em texto simples, porque o auxiliar pode ser executado como outro administrador. O arquivo é excluído quando o auxiliar é encerrado.

### Codificadores de áudio {#audio-encoders}

| Codificador | Biblioteca | Taxa de bits | Recursos |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (port em C do codificador do AOSP) | 400/500/900/1000 kbps (Baixa/Média/Média-alta/Alta), limitado ao máximo informado pelo receptor, ABR 160–400 kbps | 16/24 bits, quadros de 5 ms, cabeçalho de payload de mídia de 2 bytes, cabeçalho RTP; baixa latência quando o receptor a informa (codifica a cada 10 ms em vez de 20; com ABR desativada, adiciona a proteção da fila descrita abaixo) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | Modos Alta/Média/Baixa (HQ/SQ/MQ), ABR |
| aptX Adaptive | aptx-adaptive (codificador em Rust puro de AKS-Logic/aptx-adaptive-linux, MIT) | 427 kbps em Alta, 265 kbps em Baixa latência (receptores R2: 270); a ABR reduz para 364/318 (R2: 270/204) | 48 kHz estéreo (96 kHz em Alta quando escolhido, para um receptor R2 que informa essa taxa: 646/340/255 kbps), 24 bits; um pacote do codec por pacote de mídia, após o cabeçalho RTP próprio do BlueCaster; ABR em Alta; o Automático o escolhe depois de LHDC V5 e LDAC |
| Opus | libopus 1.6.1 | 256 kbps (estéreo; mono, a metade) | Opus A2DP do Android: 48 kHz, quadros de 20 ms (10 ms se o receptor só tiver essa opção), VBR restrita limitada ao payload de mídia, um quadro por pacote, cabeçalho de payload de mídia de 1 byte, cabeçalho RTP |
| SSC | ssc-enc (codificador SSC de código aberto, baseado no CELT do libopus 1.1) | 192 kbps (96 kHz: 584); a ABR reduz para 128/88 (96 kHz: 291/152); no máximo 128 para um receptor sem o sinalizador de taxa ilimitada | Samsung Scalable / Seamless Codec: 44.1/48 kHz com 16 bits, 48 kHz com 24 bits, 96 kHz com 24 bits, estéreo; quadros de 864 amostras com um cabeçalho de 4 bytes que indica a taxa de bits; um quadro por pacote (dois a 291 e 152 kbps), sem cabeçalho de payload de mídia, cabeçalho RTP cujo carimbo de data/hora conta pacotes |
| aptX HD | libopenaptx | 529/576 kbps | Entrada de 24 bits, taxa fixa, cabeçalho RTP |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | Estéreo de 16 bits, sem cabeçalho RTP |
| aptX LL | libopenaptx | 352/384 kbps | Latência de ~32 ms, sem cabeçalho RTP, pacotes ≤ ~7.5 ms |
| AAC | fdk-aac | até 256 kbps (no máximo a taxa de bits informada pelo receptor) | AAC-LC, transporte LATM |
| SBC XQ | o mesmo codificador SBC | ~385/505/552 kbps | Canal duplo, bitpool 47 / 43 a 44.1 / 48 kHz (Alta); somente quando o SBC do receptor permite canal duplo e um bitpool de pelo menos 29 (o bitpool fica então limitado ao máximo do receptor, como no PipeWire); compartilha com o SBC o endpoint de transmissão, o cabeçalho de payload de mídia e o cabeçalho RTP |
| SBC | Port em Rust do codificador do Bluedroid | até ~345 kbps | Base obrigatória do A2DP; idêntico bit a bit ao codificador em C (testado em todas as configurações) |
| FastStream | o mesmo codificador SBC | 198/216 kbps (44.1/48 kHz) | Codec de fabricante da CSR, somente na direção de música (sem canal de retorno de voz): SBC joint stereo com bitpool 29, quadros preenchidos até 72 bytes, 3 por pacote, sem cabeçalho de payload de mídia e sem cabeçalho RTP (como no PipeWire); nunca é escolhido pelo Automático |
| LC3 | liblc3 | 32–124 kbps por canal | LE Audio: 16/24/32/48 kHz, 16 bits, quadros de 7.5 ou 10 ms, um quadro por canal, enviados por canais isócronos sem cabeçalho RTP |
| LC3 LL | o mesmo codificador LC3 | 64–124 kbps por canal | As predefinições de baixa latência a 32/48 kHz: as do GMAP se o headset for compatível com GMAP; caso contrário, as do BAP |
| Modo jogo | le-game-codec | 328 kbps em estéreo ou 138 kbps por fone | LE Audio, 48 kHz: quadros estéreo de 5 ms ou quadros de 6.25 ms para cada fone; somente no modo de desenvolvedor, nunca é escolhido pelo Automático |

#### Proteção da fila do LHDC V5 {#lhdc-v5-queue-guard}

Vale quando a baixa latência está ativada e a ABR está desativada.

- **Início**: o codificador começa em 500 kbps e sobe um nível a cada 10 segundos sem problemas, até a primeira redução.
- **Redução**: enquanto a fila de envio tiver média de 12 pacotes ou mais durante um segundo, o codificador desce um nível (1000, 900 e depois 500 kbps), com pelo menos 2 s entre as mudanças.
- **Aumento**: após uma redução, o codificador espera 20 segundos sem problemas e sobe um nível novamente.
- **Espera crescente**: se um aumento não se mantiver por 30 s, a espera dobra, até 10 minutos. Quando um aumento se mantém, a espera volta a ser de 20 s.

#### ABR do LHDC V5 {#lhdc-v5-abr}

- **Níveis**: os níveis do Android, de 160 a 400 kbps (de 256 a 400 em 96 e 192 kHz).
- **Redução**: igual à do Android. A cada 4 pacotes enviados, se a média da fila de envio for maior que 0, a taxa de bits cai para o nível mais baixo.
- **Início da transmissão**: nos 3 primeiros segundos de uma transmissão, a taxa de bits só cai quando a fila tem média de 4 pacotes ou mais.
- **Aumento**: próprio do BlueCaster. O Android espera 3000 pacotes por nível (cerca de um minuto). O BlueCaster sobe um nível a cada 5 s de fila vazia.
- **Nova tentativa**: um nível em que a fila ficou congestionada é testado novamente após a mesma espera do SBC: 10 s, que dobram a cada novo congestionamento nesse nível, até 2 minutos.

#### ABR estendida {#extended-abr}

Modo de desenvolvedor, `abr_extended`.

- **LHDC V5**:
  - Recebe mais níveis acima de 400 kbps, nas taxas do codificador (480 / 500, 900, 1000 kbps), limitados pelo máximo do receptor e pela MTU.
  - A ABR continua começando em 400 kbps.
  - Acima de 400 kbps, uma fila com média de 12 pacotes ou mais durante um segundo faz descer um nível, e a próxima redução espera 1 s.
  - Acima de 400 kbps, um aumento tolera até 3 pacotes na fila.
  - Picos mais curtos são normais nessas taxas e não contam como congestionamento.
  - A 400 kbps ou menos, a redução do Android para o nível mais baixo continua valendo.
- **LDAC**: mantém a ABR do libldac e adiciona um aumento próprio.
  - Sobe um degrau na escala (MQ, 396, 492 kbps, SQ, HQ) a cada segundo em que a fila permanece vazia.
  - Memoriza os congestionamentos da mesma forma que o SBC.

#### Interface dos codificadores {#encoder-interface}

- Todos os codificadores implementam o trait `codec::Encoder`. Um codificador informa o formato PCM e o número de quadros que uma chamada consome, e retorna quadros do codec. Para adicionar um codec, veja a [nota para desenvolvedores](../codec-dev).
- O libopenaptx espera grupos de 4 amostras estéreo como PCM de 24 bits compactado em little-endian.
  - Os wrappers do aptX convertem as amostras de 16 ou 32 bits para esse formato.
  - A entrada mono é duplicada nos dois canais.

## Elementos de informação de codecs de fabricante {#vendor-codec-information-elements}

Os codecs não padrão são registrados como Vendor Specific no AVDTP:

| Codec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) ou Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC e SBC usam os Codec IDs padrão do A2DP definidos na especificação do A2DP.

### Tamanhos e estrutura dos elementos {#element-sizes-and-layout}

Tamanhos dos elementos de informação de codec (incluindo os 6 bytes de Vendor ID/Codec ID):

- **aptX**: 7 bytes (byte 6 = taxa de amostragem / modo de canal)
- **aptX HD**: 11 bytes (byte 6 como no aptX, mais 4 bytes reservados); estéreo é obrigatório
- **aptX LL**: 8 bytes, ou 17 bytes quando o receptor ativa o sinalizador estendido ("new caps").
  - O BlueCaster registra um único endpoint aptX LL e configura a transmissão com o Vendor ID que o receptor usou.
- **LHDC V5**: 11 bytes (`a2dp_vendor_lhdcv5_constants.h` do Android). Somente estéreo.
  - Byte 6: taxas de amostragem (0x20 44.1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Byte 7: profundidade de bits (0x04 16 bits, 0x02 24 bits) e os limites mínimo/máximo de taxa de bits do receptor
  - Byte 8: subversão do codec (0x01 = V5 ver.1) e 0x10 = quadros de 5 ms
  - Bytes 9-10: recursos opcionais (baixa latência, sem perdas, JAS, AR, META)
  - O BlueCaster solicita baixa latência (byte 9, 0x40) quando a baixa latência está ativada nas configurações do LHDC V5 e o receptor a informa. O BlueCaster não oferece nenhum dos outros recursos.
  - Os limites de taxa de bits do receptor são devolvidos na configuração e aplicados ao codificador, como faz o Android.
  - Os pacotes de mídia levam um cabeçalho de payload de 2 bytes: número de quadros << 2 (bits de latência 0) e um número de sequência.
- **FastStream**: 8 bytes (`a2dp_faststream_t` do PipeWire).
  - Byte 6: direção (0x01 sink = música, 0x02 source = voz)
  - Byte 7: no nibble baixo, as taxas do receptor (0x2 44.1k, 0x1 48k); no nibble alto, a taxa da fonte (0x2 16k)
  - O BlueCaster oferece e configura somente a direção de música.
- **Opus**: 7 bytes (`a2dp_vendor_opus_constants.h` do Android).
  - Byte 6: bits 2..0 modo de canal (0x01 mono, 0x02 estéreo, 0x04 mono duplo), bits 4..3 duração do quadro (0x08 10 ms, 0x10 20 ms), bit 7 48 kHz
  - O BlueCaster oferece mono e estéreo, 10 e 20 ms, e configura estéreo com 20 ms (mono somente para entrada mono e um receptor que ofereça mono).
  - Os pacotes de mídia levam um pacote Opus após um cabeçalho de payload de 1 byte (número de quadros 1 nos 4 bits baixos).
- **aptX Adaptive**: 40 bytes.
  - O evento de recursos da BTstack corta as informações de codec do receptor para 30 bytes, que ainda contêm tudo o que o BlueCaster usa.
  - SET_CONFIGURATION: 48 kHz com tipo de fonte 2 (codificador no host: o próprio receptor controla o tempo da reprodução), estéreo.
  - Um receptor R1 recebe de volta os próprios bytes de latência alvo, com LL0 elevada para pelo menos 80 ms e uma latência HQ zero substituída por 200 ms.
  - Um receptor R2 recebe o bloco R2 próprio da fonte.

### Cabeçalho RTP {#rtp-header}

**Com ou sem RTP**:

| Cabeçalho RTP | Codecs |
|:-----------|:-------|
| Cabeçalho RTP de 12 bytes | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| **Sem** cabeçalho RTP (como fazem o Android e o PipeWire), para que toda a MTU do L2CAP fique disponível para os quadros aptX | aptX, aptX LL, FastStream |
| Cabeçalho RTP de 12 bytes próprio do BlueCaster (a BTstack não adiciona nenhum) | aptX Adaptive |

O **aptX Adaptive** envia um pacote do codec por pacote de mídia, após o cabeçalho RTP próprio do BlueCaster:

- Tipo de payload 96
- Número de sequência +1 por pacote
- Carimbo de data/hora = as amostras por canal no pacote (não um relógio)
- SSRC = o modo de latência do receptor (0x000000A3 HQ, 0x000000A1 LL)
- O payload tem os bytes trocados em palavras de 16 bits.
- Os pacotes HQ têm 656 bytes (12 ms), e os LL, 348 bytes (10 ms).

## Configurações e arquivos {#settings-and-files}

Tudo é armazenado na pasta de configurações: `%APPDATA%\BlueCaster` no Windows, `~/.config/bluecaster` no Linux (ou `$XDG_CONFIG_HOME/bluecaster`) e `~/Library/Application Support/BlueCaster` no macOS. A variável de ambiente `BLUECASTER_CONFIG_DIR` permite indicar outra pasta.

| Caminho | Conteúdo |
|:-----|:---------|
| `settings.json` | Configurações do aplicativo, com um `schema_version`; chaves desconhecidas são mantidas |
| `ui-state.json` | Estado da janela mantido entre as inicializações: a atualização adiada com **Mais tarde**, a opção **Mostrar apenas codecs compatíveis** e um aviso dispensado |
| `profiles.json` | Perfis |
| `eq_presets.json` | Predefinições salvas do equalizador, comuns a todos os dispositivos |
| `devices\devices.txt` | Dispositivos conhecidos |
| `devices\le_audio_devices.txt` | LE Audio: as entradas LE Audio da lista de dispositivos |
| `devices\play_record.json` | Por quanto tempo cada dispositivo tocou sem problemas com cada codec e modelo de adaptador, para a pergunta sobre o relatório do dispositivo; fica somente no PC |
| `devices\le_audio_sets.txt` | LE Audio: os conjuntos coordenados dos dispositivos salvos (somente os endereços dos membros; os dois fones de um par são um único dispositivo) |
| `devices\device_codecs.json` | O que cada dispositivo clássico ofereceu na última conexão (e se foi solicitado Hi-Res a fones OPPO, se o suporte do dispositivo a LE Audio foi verificado e quais codecs a configuração de um fabricante não trouxe) |
| `pairing\link_keys.txt` | Chaves de conexão: fones pareados com a v1 ou a 2.0.x reconectam sem parear novamente |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: vínculos LE (com os valores CCC persistentes do servidor GATT) e conjuntos coordenados |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Chaves LE obtidas do Windows até que uma pilha as adicione; as chaves do Windows que **Restaurar driver original** substituiu |
| `adapters\adapter_caps.json` | O que a pilha descobriu sobre cada adaptador (suporte a LE Audio, endereço, versão HCI, o nome que o Windows dá a ele e, no Linux e no macOS, o número de série USB) |
| `adapters\driver\<instance id>.json` | O driver anterior de cada adaptador cujo driver foi alterado pelo BlueCaster |
| `firmware\` | Arquivos de firmware (`*.bin`, `*.hcd`, `ibt-*`; os da Intel também em `firmware\intel\`, como o linux-firmware os organiza); os arquivos que versões anteriores deixavam soltos na pasta de configurações são movidos para cá |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | Os registros do núcleo, da janela e do auxiliar de driver, uma pasta por dia (UTC); sem mascaramento |
| `hci_<date>_<time>.pklg` | Capturas HCI que você mesmo inicia (Diagnóstico). Os pacotes de diagnóstico incluem apenas capturas mascaradas: sem áudio, endereços, nomes, chaves nem entradas de teclado ou mouse |
| `logs\hci\*.pklg` | Capturas HCI: as do gravador de bordo, gravadas quando uma transmissão falha ou uma conexão é perdida (as 10 mais recentes) |
| `logs\probe\` | Relatórios da sondagem do chip e dos scripts do chip (os 10 mais recentes) |
| `logs\crash\` | Relatórios de falhas: um arquivo de texto por falha e, no Windows, também um minidump (`*.dmp`) (os 5 mais recentes por programa) |
| `logs\bundles\*.zip` | Pacotes de diagnóstico (os 3 mais recentes) |
| `backup\v1\` | Uma cópia das configurações da v1, criada uma única vez na primeira inicialização da v2 |
| `backup\v2\` | Uma cópia das configurações e dos pareamentos da 2.0.x, criada uma única vez na primeira inicialização da 3.0.0 |
| `backup\profiles-before-codecs.json` | O `profiles.json` como estava antes de a tela Codecs juntar vários perfis de um dispositivo em um só (gravado uma vez) |

### Outras pastas {#other-folders}

- **Pasta do programa**: `%LOCALAPPDATA%\BlueCaster\`. Contém os três programas, o desinstalador e `licenses\` (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`).
- **Cache de download do firmware**: `%TEMP%\bluecaster-cache`.

### Atualizar a partir de versões anteriores {#upgrading-from-earlier-versions}

- Os arquivos da v1 e da 2.0.x mantêm seus formatos.
- A 2.0.x usava `%APPDATA%\A2DPWB`. Na primeira inicialização, a 3.0.0 renomeia essa pasta e organiza os arquivos nas pastas acima.

## Sistema de build {#build-system}

- O **Cargo** compila os programas; eles não precisam do CMake.
  - Cada crate `-sys` compila sua biblioteca em C a partir do submódulo git em `extern/` com o MSVC, no `build.rs`.
  - Somente a ferramenta de desenvolvedor `tools/a2dp_decode` é compilada com o CMake.
- **Tipos TypeScript** para ferramentas de terceiros: `cargo test -p ipc export_bindings` gera em `crates/platform/ipc/bindings` os tipos TypeScript do protocolo IPC a partir dos tipos Rust.
- **Arquivos de idioma** (`app/lang/*.json`): são usados tanto pela janela quanto pelo menu da área de notificação do núcleo.
- **Versão de lançamento**: `installer/build-release.ps1` gera o instalador (Inno Setup, `installer/BlueCaster.iss`), o zip portátil, o zip de símbolos e o manifesto do atualizador. No macOS, `packaging/macos/build-bundle.sh` gera o pacote do aplicativo e o `.dmg`. No Linux, `packaging/linux/build-deb.sh` gera dois pacotes Debian: `bluecaster-core`, com o núcleo e seu programa auxiliar, e `bluecaster`, com a janela. Um computador sem área de trabalho precisa apenas do `bluecaster-core`. Consulte [Compilação](building).

## Considerações importantes {#important-considerations}

- **Compatibilidade de adaptadores**: Realtek (os mais testados), CSR, Intel, Broadcom, MediaTek e outros ([Hardware verificado](hardware)).
  - Os adaptadores Realtek, e os Intel no modo bootloader, precisam receber o firmware na inicialização.
  - O firmware de alguns adaptadores limita a taxa de bits que se pode alcançar.
  - Adaptadores USB Bluetooth 5.0+ geralmente funcionam bem com LDAC.
- **Segundo adaptador recomendado**: mantenha o Bluetooth integrado para o Windows e use um adaptador USB dedicado para o BlueCaster.
- **Prioridade da seleção automática de codec** (por qualidade de som, issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 e SSC são usados somente quando escolhidos.
