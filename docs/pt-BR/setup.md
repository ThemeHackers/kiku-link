---
title: Instalação
layout: default
parent: Início
nav_order: 1
---

# Instalação
{: .no_toc }

## Conteúdo
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Pré-requisitos {#prerequisites}

- **Windows 10 / 11** (x64 ou ARM64)
- **Um adaptador Bluetooth USB para o BlueCaster.** O ideal é um adaptador separado. Um adaptador USB integrado também funciona, mas nesse caso o Windows fica sem Bluetooth próprio (consulte a [Etapa 2](#winusb)).

O próprio BlueCaster atribui o driver WinUSB, então você não precisa do [Zadig](#zadig).

Usa Linux ou um Mac? Consulte [Linux](#linux) ou [macOS](#macos). O suporte a ambos é experimental.

## Instalar o BlueCaster {#installing-bluecaster}

Cada [versão](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) é publicada em dois formatos, com os mesmos arquivos.

| | Instalador | Portátil |
|:--|:--|:--|
| Arquivo (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| Arquivo (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| Como iniciar | Atalho **BlueCaster** no menu Iniciar | Extraia em qualquer pasta e execute `bluecaster.exe` |
| Atualizações | **Configurações > Atualizações > Atualizar agora** | O aplicativo apenas avisa |
| Local do programa | `%LOCALAPPDATA%\BlueCaster\` | A pasta onde você extraiu |

- O instalador não exige permissão de administrador e inclui um desinstalador.
- A versão portátil precisa de `bluecaster.exe`, `bluecaster-core.exe` e `bluecaster-driver.exe` na mesma pasta.
- Os dois formatos guardam configurações, perfis, chaves de link e firmware em `%APPDATA%\BlueCaster`, então você pode alternar entre eles.

{: .warning }
A desinstalação exclui `%APPDATA%\BlueCaster`, a menos que você desmarque **Excluir dados do usuário**.

Está atualizando da v1 ou da 2.0.x (A2DP Windows Bridge)? Execute o instalador sobre a versão antiga. Suas configurações e pareamentos são mantidos ([detalhes](upgrading#from-v1)).

## Etapa 1: Configuração inicial {#first-run}

Conecte o adaptador Bluetooth USB e inicie o BlueCaster. O **Assistente de configuração** leva você até a primeira conexão em quatro passos.

- O assistente abre quando ainda não há nenhum dispositivo de áudio ou nenhum adaptador com WinUSB.
- **Configurar depois** pula o restante. **Configurações > Avançado > Executar configuração** abre o assistente novamente.

### 1. Escolher o adaptador {#1-choose-the-adapter}

- Se o seu adaptador não aparecer, conecte-o e clique em **Atualizar**.
- Adaptadores marcados como **Incompatível** não podem ser selecionados.

### 2. Driver e firmware {#2-driver-and-firmware}

**Configurar este adaptador** substitui o driver do adaptador pelo WinUSB ([Etapa 2](#winusb)) e baixa o firmware Realtek necessário ([Firmware](#firmware)). O Windows pede permissão de administrador.

{: .warning }
Dispositivos que o Windows pareou por meio deste adaptador, como um teclado ou mouse, param de funcionar no Windows enquanto o BlueCaster usa o adaptador. **Configurar este adaptador** mostra esses dispositivos antes, e **Cancelar** mantém todos funcionando. Dispositivos com receptor USB próprio não são afetados.

### 3. Encontrar seus dispositivos de áudio {#3-find-your-audio-devices}

1. Coloque o dispositivo de áudio no modo de pareamento. A busca começa automaticamente.
2. Clique em **Conectar** ao lado do dispositivo, ou digite o endereço dele e clique em **Usar**.
3. O BlueCaster salva o dispositivo com o codec em Automático (o melhor que o dispositivo suporta) e se conecta a ele.

- **Adicionar um dispositivo** desconecta o dispositivo atual e procura outro.
- **Importar pareamentos do Windows** traz os dispositivos que o Windows pareou por meio deste adaptador ([Etapa 3](#headphones)).
- **Avançar** também funciona sem dispositivo. Você pode adicionar dispositivos depois em **Dispositivos de áudio**.

#### Cabos virtuais {#virtual-cables}

O BlueCaster escolhe a fonte de saída e o cabo do microfone de um dispositivo novo de acordo com os cabos instalados ([detalhes](usage#microphone-cables)).

| Cabo | Recomendado para | No assistente |
|:--|:--|:--|
| Hi-Fi Cable | Som (adiciona o menor atraso) | **Baixar** abre a página da VB-Audio |
| VB-CABLE | O microfone dos fones de ouvido | **Instalar** baixa e instala o pacote da VB-Audio (1,3 MB) |

- Se a solicitação de administrador do VB-CABLE não aparecer, reinicie o Windows.
- Quando você instala um cabo depois, o BlueCaster reconfigura os dispositivos que ele configurou automaticamente.

{: .note }
Os dois cabos são donationware da VB-Audio ([vb-cable.com](https://vb-cable.com/)). O BlueCaster não inclui o VB-CABLE, e as doações vão para a VB-Audio. Empresas e outras organizações precisam de uma licença por instalação ([licenciamento](https://vb-audio.com/Services/licensing.htm)).

### 4. Configurações gerais {#4-general-settings}

As mesmas opções estão em Configurações. A configuração inicial ativa **Iniciar com o Windows** e **Iniciar na área de notificação**.

## Etapa 2: Atribuir o WinUSB ao adaptador {#winusb}

O BlueCaster controla o adaptador diretamente pelo WinUSB, o driver USB genérico incluído no Windows.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Driver do Windows<br>O adaptador funciona no Windows"] -->|"Configurar este adaptador"| usb["WinUSB<br>O adaptador funciona no BlueCaster"]
    usb -->|"Restaurar driver original"| win
```

O botão **Configurar este adaptador** do assistente faz isso por você. Para fazer manualmente, clique em **Substituir pelo driver WinUSB** na tela **Adaptadores**.

Se a linha do driver mostrar **Reconecte ou reinicie o Windows**, desconecte o adaptador e conecte-o novamente (se for um adaptador integrado, reinicie o Windows). Até lá, a conexão falha com `failed to initialize WinUSB (error 50)`.

{: .warning }
Enquanto o adaptador estiver com o WinUSB, o Bluetooth do próprio Windows não pode usá-lo. Se você entregar um adaptador integrado ao BlueCaster, **o PC fica totalmente sem Bluetooth do Windows** (sem mouses, teclados ou outros dispositivos de áudio) até você restaurar o driver original.

### Devolver o adaptador ao Windows {#giving-the-adapter-back-to-windows}

**Restaurar driver original**, na tela **Adaptadores**, devolve o adaptador ao Bluetooth do Windows.

- O Windows usa apenas um adaptador Bluetooth por vez. Se outro adaptador estiver ativo, desabilite-o no Gerenciador de Dispositivos e reconecte este.
- Fones de ouvido que o Windows tinha pareado por meio deste adaptador se conectam no Windows sem precisar parear novamente. O BlueCaster repassa a nova chave ao Windows.
- Dispositivos LE (LE Audio) precisam ser pareados novamente no Windows. O modo de desenvolvedor pode tentar repassar também as chaves LE ([Avançado](advanced#developer-debug)).

### Ao desinstalar {#when-you-uninstall}

| Opção | O que faz | Padrão |
|:--|:--|:--|
| **Restaurar o driver Bluetooth original** | Restaura todos os adaptadores aos quais o BlueCaster atribuiu o WinUSB | Marcada |
| **Excluir dados do usuário** | Exclui configurações, codecs, pareamentos e firmware em `%APPDATA%\BlueCaster` | Marcada |
| **Remover o VB-CABLE**, **Remover o Hi-Fi Cable** | Desinstala o cabo virtual | Desmarcada, porque outros aplicativos podem usá-lo |

- Para adaptadores configurados com o Zadig, **Restaurar o driver Bluetooth original** vem desmarcada por padrão. Se você marcar essa opção, o Windows escolhe um driver para eles.
- Atualizações e a desinstalação silenciosa (`/S`) mantêm o WinUSB e os seus dados de usuário.

### Usar o Zadig {#zadig}

Um driver WinUSB instalado pelo [Zadig](https://zadig.akeo.ie/) funciona igualmente bem:

1. No Zadig, escolha **Options > List All Devices**.
2. Selecione o seu adaptador Bluetooth USB.
3. Selecione **WinUSB** e clique em **Replace Driver**.

### Manualmente no Gerenciador de Dispositivos {#device-manager}

Use o Gerenciador de Dispositivos (clique com o botão direito em **Iniciar**) se o adaptador não aparecer na lista do BlueCaster ou se um botão da tela **Adaptadores** falhar. As duas tarefas exigem permissão de administrador.

**Substituir pelo driver WinUSB**

1. Encontre o adaptador em **Bluetooth**. **Exibir > Dispositivos por conexão** ajuda a diferenciá-lo do Bluetooth integrado.
2. Clique com o botão direito no adaptador > **Atualizar driver** > **Procurar drivers no meu computador** > **Permitir que eu escolha em uma lista de drivers disponíveis em meu computador**.
3. Se o Windows pedir um tipo de dispositivo, escolha **Dispositivos USB (barramento serial universal)**.
4. Desmarque **Mostrar hardware compatível**, escolha **Dispositivo WinUsb** como fabricante e como modelo, clique em **Avançar** e confirme.
5. Reinicie o BlueCaster ou abra a tela **Adaptadores** novamente.

**Restaurar o driver original**

1. Em **Dispositivos USB (barramento serial universal)**, clique com o botão direito no adaptador > **Desinstalar dispositivo**. Se o driver veio do Zadig, marque também **Tentar remover o driver deste dispositivo**.
2. Desconecte o adaptador e conecte-o novamente. O Windows instala o driver padrão.
3. Se o adaptador passar a mostrar um ponto de exclamação amarelo (por exemplo, Código 31), escolha **Atualizar driver** > **Procurar drivers no meu computador** > **Permitir que eu escolha em uma lista de drivers disponíveis em meu computador** > **Adaptador Bluetooth Genérico**.

## Etapa 3: Encontrar seus fones de ouvido {#headphones}

Coloque os fones no modo de pareamento e clique em **Adicionar um dispositivo > Buscar dispositivos** em **Dispositivos de áudio**. A busca dura 30 segundos. No assistente, a busca continua até que um dispositivo se conecte.

### Digitar o endereço manualmente {#entering-the-address-by-hand}

Se a busca não encontrar os fones, digite o endereço Bluetooth deles em **Manual:** e clique em **Usar**. Qualquer formato comum funciona, como `AA:BB:CC:DD:EE:FF` ou `AABBCCDDEEFF`.

Para ver o endereço de fones pareados com o Windows, abra **Configurações > Bluetooth e dispositivos**, clique no dispositivo e depois em **Propriedades**.

### Importar pareamentos do Windows {#importing-pairings-from-windows}

Fones que o Windows pareou por meio deste adaptador podem manter esse pareamento.

- **Importar pareamentos do Windows**, no assistente, mostra esses fones. Dispositivos importados se conectam sem entrar no modo de pareamento.
- **Adicionar mesmo assim** pareia um desses dispositivos novamente, como um dispositivo novo.

Consulte [Uso](usage) para todo o resto.

---

## Firmware (adaptadores Realtek) {#firmware}

Adaptadores com chip Realtek (como o TP-Link UB500) precisam do firmware da Realtek. Adaptadores CSR não precisam de nenhum. Para outros chips, consulte [Adaptadores recomendados](#adapters).

{: .note }
Sem o firmware, um adaptador Realtek ainda é reconhecido e parece normal, mas a conexão ou a transmissão falha. O adaptador mantém o firmware carregado até ficar sem energia. Por isso, remover os arquivos só tem efeito depois de reiniciar o PC ou reconectar o adaptador.

### No aplicativo (download guiado) {#in-the-app-guided-download}

A tela **Adaptadores** e o assistente mostram o status do firmware. **Firmware não encontrado** também mostra quais arquivos faltam. **Não requer arquivos Realtek** significa que o chip está configurado como **Não Realtek**.

**Baixar firmware** baixa os arquivos do linux-firmware (kernel.org), verifica e salva os arquivos na pasta de firmware. Os arquivos não fazem parte do BlueCaster e só são baixados quando você pede.

### Download manual {#manual-download}

1. **Abrir página de download** abre [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt). Baixe os arquivos `.bin` de firmware e de configuração do seu chip (como `rtl8761bu_fw.bin` e `rtl8761bu_config.bin`).
2. **Abrir pasta de firmware** abre `%APPDATA%\BlueCaster\firmware`. Coloque os dois arquivos ali.

{: .note }
Esses arquivos proprietários da Realtek vêm do projeto linux-firmware. Consulte [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) para ver os termos de redistribuição.

### RTL8761B com o driver da Realtek para Windows {#rtl8761b-with-realteks-windows-driver}

Se o driver da Realtek para Windows estiver instalado, um adaptador RTL8761B (como o TP-Link UB500) não precisa de nenhum download. O BlueCaster usa o firmware do driver.

Para carregar os arquivos da pasta de firmware em vez disso, selecione **Usar firmware personalizado** no quadro de firmware do adaptador. **Usar firmware do driver** volta a usar o firmware do driver.

### Outros fabricantes {#other-vendors}

Para outros fabricantes, uma etiqueta mostra de onde vem o firmware:

| Etiqueta | Fabricante | Observações |
|:--|:--|:--|
| **Do driver da MediaTek** | MediaTek | Mantenha o driver do fabricante para Windows instalado |
| **Do driver da Qualcomm** | Qualcomm | Mantenha o driver do fabricante para Windows instalado |
| **Do driver Wi-Fi** | Marvell | Mantenha o Wi-Fi ligado |
| **Da pasta de firmware** | Intel | Consulte [Detalhes da Intel](#intel-details) |
| **Opcional** | Broadcom | Consulte [Detalhes da Broadcom](#broadcom-details) |
| **Desnecessário** | CSR, Barrot, Actions, Realtek RTL8761C | |

Depois do carregamento, a etiqueta mostra **Carregado** ou **Não carregado**.

### Configuração do chip Bluetooth {#bluetooth-chip-setting}

A lista **Chip Bluetooth** da tela **Adaptadores** define se o BlueCaster envia firmware Realtek ao adaptador:

| Opção | Significado |
|:-------|:--------|
| **Automático** (padrão) | Escolhe o chip dos adaptadores Realtek conhecidos. Os outros adaptadores não recebem firmware Realtek |
| **Não Realtek** | Nunca envia firmware Realtek |
| **RTL8761BU**, **RTL8822CU**, ... | Para um adaptador Realtek que o Automático não reconhece, como um produto OEM |
| **Custom** | Envia `custom_fw.bin` e `custom_config.bin` da pasta de firmware no lugar dos arquivos do chip. Só para adaptadores Realtek que o Automático reconhece |

{: .warning }
Não escolha um chip Realtek nem **Custom** para um adaptador que não seja Realtek. O adaptador pode não iniciar.

---

## Adaptadores recomendados {#adapters}

Adaptadores USB Bluetooth 5.0+ funcionam melhor com taxas de bits altas, como as do LDAC. [Hardware verificado](hardware) lista os adaptadores e fones que os usuários já testaram.

| Chipset | Produtos de exemplo | Firmware | Observações |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | Do driver da Realtek, ou [baixe-o](#firmware) | O mais testado |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | Do driver da Realtek para Windows, ou o arquivo indicado no registro | Ainda não testado em hardware real |
| Realtek | RTL8922A (`0BDA:D922`) | Do driver da Realtek para Windows, ou o arquivo indicado no registro | Funciona, inclusive com LE Audio |
| Realtek | Adaptadores RTL8761C (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | Não é necessário | Funcionam sem configuração extra |
| Realtek | RTL8922D | – | Incompatível ([ajude a adicionar suporte](chip-support)) |
| CSR | Adaptadores CSR8510 | Não é necessário | Funcionam sem configuração extra |
| Barrot | Adaptadores Bluetooth 5.3 / 5.4 / 6.0 (`33FA:0001`, `33FA:0010`, `33FA:0012`) | Não é necessário | Dois relatos de usuários até agora |
| Barrot | Adaptadores Bluetooth 6.0 (`33FA:0013`, `33FA:0014`) | Não é necessário | Ainda não testado em hardware real |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | Do driver Wi-Fi: mantenha o Wi-Fi ligado | Ainda não testado em hardware real |
| Actions | Adaptadores ATS2851 (`10D7:B012`) | Não é necessário | Ainda não testado em hardware real |
| Broadcom | ASUS BT400 (BCM20702), outros BCM20702 / BCM20703 / BCM43142 | Patch opcional ([detalhes](#broadcom-details)) | Funciona sem o patch |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([detalhes](#intel-details)) | A leitura dos arquivos do driver da Intel ainda não foi testada em hardware real |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | `BT_RAM_CODE_MT*_hdr.bin` do driver da MediaTek, ou `mediatek/` do linux-firmware | Os MT7927, MT7920 e MT7902 ainda não foram testados em hardware real |
| MediaTek | MT7663 | Arquivo de patch do driver da MediaTek, ou o arquivo indicado no registro | Ainda não testado em hardware real |
| Qualcomm | WCN785x (FastConnect 7800) | Do driver da Qualcomm, ou `qca/` do linux-firmware | Funciona, inclusive o microfone. Um relato de usuário até agora |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | Do driver da Qualcomm, ou `qca/` do linux-firmware | Ainda não testado em hardware real |
| Qualcomm Atheros | AR3012 e outros AR30xx (notebooks mais antigos) | Do driver da Qualcomm Atheros, ou os arquivos indicados no registro | Ainda não testado em hardware real |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | Incompatíveis ([ajude a adicionar suporte](chip-support)) |

Coloque na pasta de firmware os arquivos do linux-firmware ou os arquivos indicados no registro.

### Escolher entre vários adaptadores {#choosing-between-several-adapters}

Se você escolheu um entre vários adaptadores no **Assistente de configuração**, o BlueCaster usa esse adaptador. Caso contrário, o BlueCaster usa o primeiro adaptador com WinUSB que encontra. Para usar outro, clique em **Usar este adaptador** no cartão desse adaptador, na tela **Adaptadores**.

### Detalhes da Broadcom {#broadcom-details}

- O BlueCaster envia ao adaptador o patch do driver da Broadcom para Windows, se esse driver estiver instalado. Um arquivo PatchRAM `.hcd` na pasta de firmware tem prioridade.
- Se o patch falhar, o BlueCaster pede que você reconecte o adaptador e depois ignora o patch.
- O patch do driver ainda não foi testado em hardware real.

### Detalhes da Intel {#intel-details}

- Depois de uma inicialização a frio, o adaptador precisa dos arquivos `ibt-*.sfi` e `ibt-*.ddc` indicados no registro.
- O BlueCaster lê esses arquivos do driver da Intel para Windows, se esse driver estiver instalado. Caso contrário, coloque na pasta de firmware os arquivos de `intel/` do linux-firmware.
- Os modelos 7260 / 3160 / 7265 / 3165 / 3168 não precisam de arquivos.

---

## Linux (experimental) {#linux}

Ainda não há uma versão para Linux, mas você pode compilar o BlueCaster [a partir do código-fonte](building#linux). O BlueCaster ainda não foi testado no Linux com adaptadores USB reais, nem a janela dele em uma área de trabalho Linux real. Este guia usa o `bluecaster-core`, o programa de linha de comando do BlueCaster.

No Linux, você não precisa instalar nenhum driver. O BlueCaster pode usar um adaptador de duas maneiras e escolhe uma delas automaticamente:

| | Pelo driver do sistema | Diretamente |
|:--|:--|:--|
| Adaptadores | Todos os adaptadores Bluetooth compatíveis com o Linux, inclusive os integrados | Apenas alguns adaptadores USB |
| Microfone dos fones de ouvido | Sem suporte | Com suporte, ainda não testado em hardware |
| Preparação | Instalar um pequeno programa auxiliar | Instalar uma regra do udev |
| Opção para sempre usar esta maneira | `--adapter-way system` | `--adapter-way direct` |

Comece pelo driver do sistema, que funciona com a maioria dos adaptadores. Se você preparar as duas maneiras, o BlueCaster escolhe de acordo com o chip do adaptador:

- **O chip não precisa de firmware:** O BlueCaster usa o adaptador diretamente.
- **O chip precisa de firmware:** O BlueCaster usa o driver do sistema, que já carregou o firmware. Para usar o microfone dos fones de ouvido com um adaptador desse tipo, defina **Adaptadores > Acesso ao adaptador** como **Direto** ou adicione `--adapter-way direct`.

Nenhuma das duas maneiras foi testada ainda com LE Audio em adaptadores reais.

{: .warning }
Enquanto o BlueCaster usa um adaptador, o Bluetooth do próprio sistema não pode usar esse adaptador. Teclados, mouses e outros dispositivos conectados por esse adaptador são desconectados.

### Instalar os pacotes Debian {#linux-package}

No Debian e no Ubuntu, dois pacotes instalam o BlueCaster e preparam as duas maneiras de uma só vez, e você pode pular as etapas manuais abaixo.

- **`bluecaster`:** A janela do BlueCaster.
- **`bluecaster-core`:** O programa que reproduz o áudio, além da preparação do adaptador. A janela precisa deste pacote.

Ainda não há pacotes para baixar, mas você pode criá-los:

1. Instale os [requisitos de compilação](building#linux) e o cargo-about:

   ```bash
   cargo install cargo-about --locked
   ```

2. Compile o BlueCaster e depois crie os pacotes:

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. Instale os pacotes:

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. Se o adaptador já estava conectado, desconecte-o e conecte-o novamente.

Agora você pode abrir o BlueCaster pelo menu de aplicativos. Para usar a linha de comando, execute o `bluecaster-core` em qualquer pasta.

- **Sem área de trabalho:** Instale apenas o pacote `bluecaster-core`. O BlueCaster é executado em segundo plano ou pela linha de comando.
- **Atualizações:** Crie e instale os novos pacotes. Não é preciso executar nenhum script depois.
- **Desinstalação:** Execute `sudo apt remove bluecaster bluecaster-core`. Suas configurações e seus pareamentos são mantidos.
- **Preparação manual anterior:** Remova os arquivos antigos com `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`.

### Iniciar o BlueCaster ao entrar no sistema {#linux-autostart}

Se você instalou os pacotes, o BlueCaster pode ser executado em segundo plano desde o momento em que você entra no sistema. Escolha um destes métodos:

- **Pela janela do BlueCaster:** Ative **Configurações > Geral > Abrir ao iniciar sessão**. Se **Iniciar na área de notificação** também estiver ativado, apenas o ícone na área de notificação aparece. Em um ambiente de trabalho sem área de notificação, a janela é aberta em vez disso.

- **Com o systemd:** O BlueCaster também reinicia automaticamente após uma falha.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  Para desativar, execute `systemctl --user disable --now bluecaster.service`.

- **Com a inicialização automática da sua área de trabalho:** Use este método se você não instalou a janela e o seu sistema não tem o systemd.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  Para desativar, exclua `BlueCaster.desktop` dessa pasta.

Enquanto o BlueCaster é executado em segundo plano, outros programas podem controlá-lo pelo [socket](integration#socket). Para encerrar o BlueCaster, execute `bluecaster-core --quit`.

### Usar o driver do sistema {#linux-system-driver}

1. Compile o BlueCaster e o programa auxiliar:

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Instale o programa auxiliar. O script precisa do `setcap` (pacote `libcap2-bin` no Debian e no Ubuntu, `libcap` no Fedora).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. Inicie o BlueCaster com o endereço Bluetooth dos seus fones de ouvido:

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   Se você também instalou a regra do udev e o chip do seu adaptador não precisa de firmware, adicione `--adapter-way system`.

   Se os fones de ouvido já estiverem pareados nas configurações de Bluetooth do sistema, você pode omitir `-d`: o BlueCaster se conecta ao primeiro dispositivo de áudio pareado. `target/release/bluecaster-core -l` lista os dispositivos pareados com seus endereços. Ainda é preciso parear os fones com o BlueCaster, então coloque-os em modo de pareamento na primeira vez.

- **Permissão:** O programa auxiliar abre o adaptador para o BlueCaster, então você pode executar o BlueCaster sem `sudo`. Todos os usuários deste computador podem usar o programa auxiliar.
- **Atualizações:** Execute o script de instalação novamente depois de atualizar o BlueCaster.
- **Adaptador em uso:** Se o BlueCaster informar que o adaptador está em uso, desative o Bluetooth nas configurações do sistema e tente novamente.
- **Bluetooth desativado:** Se o BlueCaster informar que o Bluetooth está desativado, desative o modo avião ou ative o Bluetooth nas configurações do sistema e tente novamente.
- **Devolver o adaptador ao sistema:** Feche o BlueCaster. Se o Bluetooth continuar desativado, ative o Bluetooth nas configurações do sistema.

### Usar o adaptador diretamente {#linux-direct}

1. Instale a regra do udev a partir da pasta do código-fonte:

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Desconecte o adaptador e conecte-o novamente.

- **Devolver o adaptador ao sistema:** Feche o BlueCaster. Se o Bluetooth do sistema ainda não conseguir usar o adaptador, desconecte o adaptador e conecte-o novamente.
- **Firmware:** O BlueCaster procura primeiro na própria pasta de firmware e depois em `/lib/firmware`. Arquivos compactados (`.zst`, `.xz`) em `/lib/firmware` também funcionam.
- **Adaptadores Realtek:** O carregador de firmware para adaptadores como o TP-Link UB500 é novo e ainda não foi testado em hardware real. Consulte [Chips Realtek no Linux](chip-support#realtek-chips-on-linux).

### Escolher o adaptador {#linux-choose-adapter}

Se o seu computador tiver vários adaptadores, escolha um com `-u`. Para escolher como o BlueCaster usa o adaptador, adicione `--adapter-way` ou, na janela, altere **Adaptadores > Acesso ao adaptador**. As duas opções de linha de comando funcionam com `--cli` e quando o BlueCaster [é executado em segundo plano](integration#socket).

| Opção | Efeito |
|:--|:--|
| `-u 0bda:8771` | Usa o adaptador USB com este ID de fornecedor e de produto |
| `-u hci0` | Usa o adaptador que o sistema chama de `hci0`. `ls /sys/class/bluetooth` lista os nomes |
| `--adapter-way auto` | Escolhe automaticamente como usar o adaptador (padrão) |
| `--adapter-way direct` | Sempre usa o adaptador diretamente |
| `--adapter-way system` | Sempre usa o driver do sistema |

Se você desconectar o adaptador, conecte-o novamente à mesma porta USB. O BlueCaster encontra o adaptador de novo, mesmo que o nome `hci` dele tenha mudado.

### Escolher o que enviar {#linux-sound}

Para capturar o som, o BlueCaster precisa do [PipeWire](https://pipewire.org) com o gerenciador de sessão WirePlumber. As edições atuais para desktop do Ubuntu, do Fedora e do Debian (com GNOME) usam o PipeWire por padrão. Em um sistema que usa o PulseAudio, mude primeiro para o PipeWire.

| Opção | Envia | Seus alto-falantes |
|:-------|:------|:--------------|
| Nenhuma | O som do dispositivo de saída padrão | Continuam tocando |
| `-m virtual` | Tudo o que os aplicativos reproduzem no dispositivo de saída **BlueCaster** | Sem som |
| `-m virtual --audio-device <name>` | O som do dispositivo de saída cujo nó do PipeWire tem esse nome | Sem som, a menos que você escolha o dispositivo dos próprios alto-falantes |
| `-m app --app <name>` | O som de um único aplicativo, como o `firefox` | Continuam tocando |

- **Para ouvir o som apenas nos fones de ouvido**, use `-m virtual`. O BlueCaster adiciona um dispositivo de saída chamado **BlueCaster** e o define como padrão durante a transmissão. Quando a transmissão termina, o BlueCaster restaura o dispositivo de saída padrão anterior.
- **Sem nenhuma opção**, os alto-falantes também continuam tocando. Se você silenciar os alto-falantes, os fones de ouvido continuam tocando.
- Se você mudar o dispositivo de saída padrão durante a transmissão, o BlueCaster passa a usar o novo dispositivo.
- **Volume:** Quando o BlueCaster [é executado em segundo plano](integration#socket), o controle de volume dos alto-falantes também ajusta o volume dos fones de ouvido, e os botões de volume dos fones movem esse controle. Quando a transmissão termina, os alto-falantes voltam ao volume anterior. Com `--cli`, os dois volumes são independentes.
- **Volume com `-m virtual`:** O controle de volume do dispositivo de saída **BlueCaster** muda o nível do áudio enviado aos fones de ouvido. O volume dos próprios fones não muda.
- **Um único aplicativo:** `<name>` é o nome do arquivo do programa, como `firefox`. Se o aplicativo ainda não estiver em execução, o BlueCaster espera até ele iniciar.
- **Se o som falhar quando o computador estiver sobrecarregado**, procure `normal priority` no registro do BlueCaster. Se encontrar esse texto, instale o pacote `rtkit` e reinicie o BlueCaster.

### Usar o microfone dos fones de ouvido {#linux-microphone}

Para usar o microfone dos fones de ouvido, o BlueCaster precisa de [acesso direto ao adaptador](#linux-direct).

Enquanto os fones de ouvido estão conectados, o sistema tem um dispositivo de entrada chamado **BlueCaster Microphone**. Escolha esse dispositivo como microfone no seu aplicativo ou nas configurações de som do sistema. O microfone dos fones é ativado quando um aplicativo começa a gravar e desativado quando a gravação termina. Você não precisa de um cabo virtual.

Na janela do BlueCaster, esse já é o padrão para fones de ouvido novos. Na linha de comando, adicione `--headset-mic auto`:

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| Opção | Para onde vai o som do microfone |
|:-------|:------|
| Nenhuma | Para o dispositivo de entrada **BlueCaster Microphone** |
| `--mic-output <name>` | Para o dispositivo de saída com esse nome |
| `--mic-output <file>.wav` | Para um arquivo WAV |

- Para manter o microfone ativado enquanto os fones de ouvido estiverem conectados, use `--headset-mic` sem `auto`.
- O uso do microfone com o BlueCaster no Linux ainda não foi testado com fones de ouvido reais.

### Desbloquear o chaveiro {#linux-keyring}

O BlueCaster usa uma chave para criptografar os pareamentos salvos. Essa chave fica no chaveiro do seu ambiente de trabalho, como o GNOME Keyring ou o KWallet.

- **Se o ambiente de trabalho pedir para desbloquear o chaveiro**, digite a senha dele. Muitas vezes, é a mesma senha que você usa para iniciar sessão.
- **Se você não desbloquear o chaveiro em um minuto**, o BlueCaster não consegue ler os pareamentos salvos nem salvar novos. Para que o pedido apareça de novo, reinicie o BlueCaster.
- **Se o sistema não tiver um chaveiro**, o BlueCaster salva os pareamentos sem criptografia em `~/.config/bluecaster/pairing`. Somente a sua conta de usuário pode ler esses arquivos.

### Botões de mídia, notificações e suspensão {#linux-desktop}

- **Botões de mídia:** Os botões de reproduzir, pausar, parar e trocar de faixa dos fones de ouvido controlam o player que está tocando ou o último que você usou. O player precisa ser compatível com os controles de mídia do seu ambiente de trabalho.
- **Informações da faixa:** Fones de ouvido LE Audio também podem consultar o título, a duração e a posição da faixa atual.
- **Notificações:** Enquanto o BlueCaster [é executado em segundo plano](integration#socket), sua área de trabalho mostra uma notificação quando os fones se conectam ou estão com a bateria fraca.
- **Suspensão:** O BlueCaster se reconecta aos fones quando o computador sai da suspensão. Isso requer o systemd ou o elogind.
- **Área de notificação:** Se o seu ambiente de trabalho tiver uma área de notificação, o BlueCaster mostra um ícone nela. No menu do ícone, você pode conectar ou desconectar um dispositivo e sair do BlueCaster. No GNOME, esses ícones precisam de uma extensão.

Esses recursos ainda não foram testados com fones de ouvido reais nem em uma área de trabalho real.

## macOS (experimental) {#macos}

O BlueCaster para macOS é novo e ainda não foi testado com adaptadores Bluetooth nem fones de ouvido reais. Ainda não há uma versão para macOS, mas você pode [compilar o aplicativo a partir do código-fonte](building#macos).

Você precisa de:

- **macOS 14.6 ou posterior**
- **Um adaptador Bluetooth USB para o BlueCaster**

No macOS, você não precisa instalar nenhum driver.

### Abrir o BlueCaster pela primeira vez {#macos-first-start}

O macOS bloqueia cópias baixadas do BlueCaster, como versões de teste, porque o aplicativo não é assinado com um certificado da Apple. Para permitir o aplicativo:

1. Abra o arquivo `.dmg` e arraste o BlueCaster para a pasta **Aplicativos**.
2. Abra o BlueCaster e feche a mensagem do macOS.
3. Acesse **Ajustes do Sistema > Privacidade e Segurança** e clique em **Abrir Mesmo Assim**.

No macOS 14, você também pode clicar no aplicativo com a tecla Control pressionada e escolher **Abrir**.

### Permissões {#macos-permissions}

O macOS pode pedir as seguintes permissões:

| Permissão | Para que o BlueCaster a usa |
|:--|:--|
| Gravação do áudio do sistema | Enviar o som do Mac para os fones de ouvido |
| Microfone | Enviar o som de um microfone ou de outra entrada de áudio |
| Rede local | Compartilhar o som com outros computadores da sua rede |
| Chaves | Proteger os pareamentos salvos |
| Notificações | Avisar quando um dispositivo se conecta ou está com a bateria fraca |

- **Se você não ouvir nada nos fones de ouvido**, verifique em **Ajustes do Sistema > Privacidade e Segurança** se o BlueCaster tem permissão para gravar o áudio do sistema.
- **Depois de uma atualização**, o macOS pede novamente acesso às chaves. Clique em **Permitir Sempre**. O macOS também pode pedir de novo a permissão para o áudio do sistema e o microfone.

### Usar o microfone dos fones de ouvido {#macos-microphone}

O BlueCaster não consegue adicionar um microfone próprio ao macOS. Para usar o microfone dos fones de ouvido nos seus aplicativos, você precisa de um dispositivo de áudio virtual que tenha saída e entrada, como o VB-CABLE.

1. Instale o dispositivo de áudio virtual.
2. No BlueCaster, abra **Dispositivos de áudio** e selecione seus fones de ouvido.
3. Em **Fonte de entrada**, escolha **Automático** e depois o dispositivo de áudio virtual na lista.
4. No seu aplicativo, escolha o mesmo dispositivo de áudio virtual como microfone.

- O microfone dos fones é ativado quando um aplicativo começa a gravar e desativado quando a gravação termina.
- Enquanto os fones de ouvido estão conectados, o dispositivo de áudio virtual é a entrada padrão do Mac. Quando eles são desconectados, o BlueCaster restaura a entrada padrão anterior.
- Não escolha o mesmo dispositivo de áudio virtual como saída de som do Mac nem como **Fonte de saída** no BlueCaster. Caso contrário, os aplicativos podem gravar também o som que está sendo reproduzido.
- Para ouvir o som do Mac nos fones de ouvido, você não precisa de um dispositivo de áudio virtual.
- O uso do microfone dos fones de ouvido ainda não foi testado em um Mac.

### Se o adaptador estiver em uso {#macos-adapter}

Quando você conecta um adaptador Bluetooth USB, o macOS pode passar a usá-lo para o próprio Bluetooth. Nesse caso, o BlueCaster informa que o adaptador está em uso. Desative o Bluetooth em **Ajustes do Sistema > Bluetooth** e tente novamente.

{: .warning }
Ao desativar o Bluetooth, todos os dispositivos Bluetooth são desconectados do Mac, inclusive teclados e mouses.

### Diferenças em relação ao Windows {#macos-differences}

- **Barra de menus:** O BlueCaster tem um ícone na barra de menus em vez do ícone na área de notificação. O menu mostra o status da conexão e o nível da bateria. Pelo menu, você também pode conectar ou desconectar um dispositivo, mudar o controle de ruído, abrir ou encerrar o BlueCaster.
- **Ao fechar a janela:** O áudio continua e o BlueCaster permanece no Dock. Para encerrar o BlueCaster, escolha **Sair do BlueCaster** ou pressione Cmd+Q.
- **Atualizações:** O BlueCaster avisa quando há uma nova versão, mas não consegue instalá-la. Baixe a nova versão na página da versão ou, se não houver uma para macOS, [compile-a](building#macos). Depois, substitua o aplicativo antigo.
- **Botões dos fones de ouvido:** Para controlar a reprodução com os botões de reproduzir/pausar e de troca de faixa dos fones de ouvido, ative **Desenvolvedor > Recursos > Controlar a reprodução pelos botões do dispositivo de áudio** no modo de desenvolvedor. Esse recurso ainda não foi testado em um Mac.
