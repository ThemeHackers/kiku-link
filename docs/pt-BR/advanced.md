---
title: Opções avançadas e modo de desenvolvedor
layout: default
parent: Início
nav_order: 2.3
---

# Opções avançadas e modo de desenvolvedor
{: .no_toc }

Ferramentas para testar dispositivos, ajustar a conexão e verificar o que o KikuLink envia. A maioria dos usuários nunca precisa delas.

- A maioria dessas ferramentas exige **Configurações > Avançado > Modo de desenvolvedor**.
- As demais são ferramentas para usuários avançados: a linha de comando, as capturas HCI e o teste com receptor remoto.

## Sumário
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Modo de desenvolvedor {#developer-mode}

**Configurações > Avançado > Modo de desenvolvedor** entra em vigor sem reiniciar. O modo de desenvolvedor adiciona:

- as telas [Desenvolvedor](#developer) e **Ferramentas**
- a **Configuração de quadros** do SBC nas configurações do codec (consulte [Opções de codec](#developer-codec-options))
- mais detalhes no registro
- a configuração **Microfone** para fones LE Audio (consulte [Microfone dos fones](#mic-earbud))

Estes itens também precisam da opção correspondente ativada:

- o codec **Opus (PipeWire)**: **Codec Opus (PipeWire)** em **Desenvolvedor > Transmissão > Configurações de codecs**
- a etiqueta **Serviços** em **Dispositivos de áudio** e as chaves de pareamento da etiqueta: **Mostrar serviços** e **Mostrar chaves de pareamento** em **Desenvolvedor > Depuração** (consulte [Serviços e chaves de pareamento](#shared-pairing))
- **Ler informações do chip** em **Adaptadores**: **Ferramentas do chip e adaptadores incompatíveis** em **Ferramentas > Escolher ferramentas** (consulte [Chip](#developer-chip))

## Desenvolvedor {#developer}

A tela **Desenvolvedor** serve para testar dispositivos e solucionar problemas. Algumas configurações da tela funcionam apenas com determinados dispositivos.

A tela **Ferramentas** mostra as ferramentas que você ativa em **Ferramentas > Escolher ferramentas**.

### Recursos {#developer-app-settings}

Um recurso desativado fica oculto e não é usado.

| Configuração | O que faz | Padrão |
|:-------------|:----------|:-------|
| **Usar o mixer de volume** | Ativa a tela **Mixer de volume**, a lista de aplicativos do painel suspenso e o silenciamento da saída (consulte [Mixer de volume e silenciamento da saída](#volume-mixer)). Não recomendado: o VB-CABLE é uma forma melhor de manter o PC em silêncio | Desativado |
| **Mostrar todos os dispositivos de áudio nas listas de fontes** | **Fonte de saída** e **Fonte de entrada**, em **Dispositivos de áudio**, oferecem todos os dispositivos, inclusive os inadequados (consulte [Todos os dispositivos de áudio nas listas de fontes](#every-audio-device)) | Desativado |
| **Ocultar o aviso sobre dispositivos de áudio virtuais** | Remove o aviso de que falta um cabo da VB-Audio (consulte [Cabos virtuais](usage#virtual-cables)) | Desativado |
| **Incluir versões alfa na busca por atualizações** | Oferece também as versões alfa: compilações entre duas versões beta, por exemplo com suporte a novos chips, lançadas com mais frequência e menos testadas | Ativado nas versões alfa |

A guia também tem **Crossfeed** (consulte [Crossfeed](#crossfeed)) e **Mostrar o nível de bateria no ícone da área de notificação** (consulte [Ícone e janela da área de notificação](usage#tray)).

Em um Mac, a guia também tem **Controlar a reprodução pelos botões do dispositivo de áudio**. Quando você ativa essa opção, o macOS solicita a permissão de Acessibilidade. Você pode mudar sua escolha em **Ajustes do Sistema > Privacidade e Segurança > Acessibilidade**. Os botões passam a funcionar como as teclas de mídia de um teclado, por isso o macOS pode abrir o app Música quando nenhum aplicativo está reproduzindo mídia. Um botão de parar não tem efeito. Esse recurso ainda não foi testado em um Mac.

### Configurações de codecs {#developer-codec-settings}

Na guia **Transmissão**, em **Configurações de codecs**:

- **Codec Opus (PipeWire)**: adiciona o cartão **Opus (PipeWire)** à tela **Codecs** (consulte [Opus (PipeWire)](#opus-pipewire)).
- Opções para descobrir por que um dispositivo fica sem som: bit marcador RTP, configuração do AAC e opções do codificador.
- O **Tamanho máximo do pacote de mídia** de cada dispositivo salvo (consulte [Tamanho máximo do pacote de mídia](#max-packet)).
- **Usar as configurações de cada codec quando ele for selecionado automaticamente**: com a seleção automática ativada, o **…** de um cartão de codec abre sem desativar a seleção automática. O codec escolhido automaticamente então usa essas configurações ao conectar, e não as do modo Automático.
- **Igualar a taxa de amostragem e a profundidade de bits à saída do PC**: uma taxa de amostragem ou profundidade de bits definida como Automático segue o formato do dispositivo de saída nas configurações de som do Windows, em vez de usar 48 kHz.
  - Entre as taxas que o dispositivo informa para o codec, o KikuLink escolhe a mesma taxa do PC. Se não houver, escolhe a mais próxima da mesma família (múltiplos de 44,1 ou 48 kHz) e, por último, a mais próxima acima.
  - Com uma saída de 16 bits, a transmissão usa 16 bits.
- **Ignorar a taxa de bits máxima do dispositivo**: todos os codecs usam a taxa de bits da qualidade escolhida, mesmo quando o dispositivo informa um máximo menor (a taxa de bits do LHDC V5, do AAC ou do Opus 05, ou o bitpool do SBC).
  - A tela **Codecs** passa então a oferecer todas as qualidades e todos os bitpools.
  - Acima do máximo, o dispositivo pode ter cortes ou ficar sem som.
- **ABR mais rápida com taxas de bits maiores**: com a ABR ativada, o LHDC V5 passa de 400 kbps, até 1000 kbps ou o máximo do dispositivo.
  - Acima de 400 kbps, o LHDC V5 desce um nível por vez quando a conexão piora.
  - O LDAC aumenta a qualidade um nível por segundo, em vez de a cada 2 a 6 segundos.
  - Em uma conexão fraca, espere mais cortes.
- **Pausar A2DP após silêncio** (segundos; vazio ou 0 = desativado): quando o Windows informa silêncio por esse tempo, o KikuLink para de enviar áudio aos fones, mas continua capturando. O envio é retomado assim que algum áudio volta a tocar.
  - Só funciona com uma fonte de loopback do Windows, e não enquanto houver fones adicionados em **Mais fones de ouvido**.
  - Uma chamada reinicia a contagem.
  - Se os fones se recusarem a retomar, por exemplo porque um celular está tocando áudio neles, o KikuLink tenta mais duas vezes. Depois disso, a transmissão continua pausada e, se houver áudio tocando, o KikuLink tenta de novo após 5 segundos.
  - Se a retomada demorar, parte do áudio pode se perder, porque o buffer de captura é limitado.
- **Limite da fila de envio** (consulte [Limite da fila de envio](#send-queue-limit)).
- **Codificar no momento do envio**: enquanto a conexão está travada, o áudio espera sem codificação, e não como pacotes já codificados.
  - Com a ABR ativada (SBC, SBC XQ, LDAC, LHDC V5 e aptX Adaptive), esse áudio sai na taxa de bits que a ABR adotou nesse meio-tempo, e não na que estava em uso quando o travamento começou.
  - O travamento em si não fica mais curto: nada é enviado até o rádio voltar. Só a recuperação depois do travamento exige menos dados.
  - Nos dois casos, o áudio que espera mais do que o limite da fila de envio é descartado. O Diagnóstico conta o áudio em espera em **Espera na fila de envio**.

Em **Codecs**, as configurações de AAC, LHDC V5, Opus e Opus (PipeWire) incluem **Taxa de bits do codificador (kbit/s)** na guia **Desenvolvedor**:

- O codificador usa essa taxa de bits em vez da taxa da qualidade escolhida. Deixe o campo vazio para voltar a usar a taxa de bits da qualidade.
- O LHDC V5 aceita qualquer taxa de bits de 64 a 1000 kbit/s, não só os degraus que o Android usa. Uma taxa entre dois degraus pode colocar dois quadros em cada pacote em vez de um, e os fones recebem metade dos pacotes.
- Os limites do dispositivo e o tamanho do pacote de mídia continuam valendo. O log mostra a taxa de bits em uso. No LHDC V5, ele também mostra os quadros por pacote.
- Definir uma taxa de bits desativa o ABR do LHDC V5.
- Alguns fones ficam mudos em taxas de bits que o Android nunca usa.

Todas essas opções vêm desativadas por padrão e entram em vigor quando a próxima transmissão começa.

### Fabricantes {#developer-vendors}

Na guia **Transmissão**, em **Fabricantes**, você define se o KikuLink usa os protocolos próprios dos fones: Huawei para LDAC e baixa latência, OPPO para Hi-Res, vivo para LE Audio, e AirPods e muitos outros fones para bateria, controle de ruído, equalizador e multiponto (consulte [Codecs](usage#codecs)).

- Cada fabricante tem **Protocolo do fabricante**:
  - **Automático** (o padrão): fones que o KikuLink reconhece como desse fabricante, pelo fabricante que informam ou pelo serviço Bluetooth próprio da marca. O nome não importa
  - **Sempre**: qualquer dispositivo
  - **Nunca**
- A OPPO também tem **Solicitar Hi-Res a cada conexão (reconecta a cada vez)**.
- A vivo também tem **Verificar LE Audio a cada conexão**.

Ao escolher um destes codecs, o KikuLink também altera a configuração do próprio dispositivo. Isso ainda não foi testado com dispositivos reais, por isso só funciona no modo de desenvolvedor:

| Fabricante | Codec escolhido | O que o KikuLink altera no dispositivo |
|:--|:--|:--|
| Sony | LDAC | Ativa o modo de qualidade de som |
| Nothing, CMF | LDAC ou LHDC V5 | Ajusta a configuração de codec de alta resolução para esse codec |
| Soundcore, Technics, Edifier, UGREEN, Cambridge Audio, Audio-Technica (só alguns modelos) | LDAC | Ativa a opção LDAC |
| EarFun | LDAC ou um codec aptX | Ajusta a configuração de codec de acordo |
| Receptores FiiO (série BTR) | LDAC, aptX, aptX HD ou AAC | Adiciona o codec à lista de codecs do receptor se o receptor não o oferecer |
| SoundPEATS, QCY, Moondrop | LDAC | Ativa a opção LDAC, só com **Sempre** |

- EarFun: para fones que não se identificam como da EarFun, escolha **Sempre**.
- FiiO: o FiiO Control desativa todos os codecs que não estão marcados no aplicativo. O KikuLink nunca desativa um codec. Se o codec continuar sem aparecer, o KikuLink restaura a lista de codecs anterior. Só os modelos que o KikuLink conhece são alterados.
- SoundPEATS, QCY e Moondrop: o KikuLink não consegue reconhecer esses fones pelo fabricante, então o **Automático** nunca aplica essa opção. Em vez disso, escolha **Sempre** para esse fabricante. Assim, o KikuLink só altera fones que respondem como os desse fabricante e não mexe nos outros dispositivos. Nos fones SoundPEATS, nada é alterado enquanto o multipoint estiver ativado. Para QCY, o LE Audio ou os aparelhos auditivos precisam estar ativados, porque o KikuLink encontra os fones QCY pelo Bluetooth LE.
- SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus e Haylou: para o controle de ruído, o modo **Automático** consegue reconhecer esses fones pela forma como respondem. Se o controle de ruído não aparecer, escolha **Sempre** para o fabricante e reconecte os fones.
- Fones Sony via LE Audio: durante a reprodução, **Mais configurações**, na tela **Dispositivos de áudio**, inclui **Qualidade da conexão LE Audio**, a mesma configuração do aplicativo da Sony. Se o som ficar picotado ou abafado com o microfone ligado, escolha **Baixa latência**. Os fones salvam a configuração e se reconectam após a alteração. A configuração só aparece se os fones forem compatíveis.
- Se você escolher **Sempre** para vários fabricantes, o KikuLink tenta um de cada vez para o controle de ruído, começando pelo fabricante que os próprios fones informam.
- As alterações entram em vigor quando a próxima transmissão começa.
- Essas configurações não são usadas enquanto o modo de desenvolvedor estiver desativado.

### Adaptadores {#developer-adapters}

Essas opções ficam na guia **Desenvolvedor** da página **Adaptadores**.

- **Modo combinado para evitar canais Wi-Fi** (consulte [Combinado](#afh-blend)).
- **Usar o firmware do driver do adaptador em chips Realtek, exceto o RTL8761B**.
- **Mostrar dispositivos que não são adaptadores Bluetooth**: para um adaptador que não aparece na lista **Adaptadores**.
- **Receber as notificações de conclusão USB em threads com prioridade de áudio**: ativado por padrão. Nos adaptadores com WinUSB, mantém a latência baixa quando o PC está ocupado. Desative para usar o pool de threads padrão do Windows. A alteração entra em vigor na próxima inicialização do adaptador. Com o modo de desenvolvedor desativado, fica sempre ativado.
- **MediaTek LE Audio**: experimentos para adaptadores MediaTek.

### Registro de eventos {#developer-logging}

- Por quanto tempo os arquivos de registro são mantidos (padrão: 7 dias).
- O limite de tamanho diário (padrão: 100 MB).
- Registro detalhado permanente: sem o limite de 24 horas ou de 1 hora, e ativo desde o momento em que o núcleo inicia.
- A linha de estado da transmissão, a cada 10 segundos.
- **Registrar os primeiros pacotes**: grava no registro o tamanho, o timestamp e os primeiros bytes de cada pacote.
- **Adicionar marcador**: grava uma linha numerada no registro, para você encontrar esse momento depois.

Desativar o modo de desenvolvedor restaura os padrões.

### Teste com receptor remoto {#developer-receiver}

A ferramenta transmite para o receptor de medição em outro PC e compara o que foi enviado com o que chegou (consulte [Teste com receptor remoto](#receiver)).

### Receptor A2DP {#developer-sink}

Toca neste PC o áudio de um celular ou de outro PC, como uma caixa de som Bluetooth (consulte [Receptor A2DP](#a2dp-sink)).

### Receptor LE Audio {#developer-le-sink}

Toca neste PC o áudio de um celular ou PC com LE Audio (consulte [Receptor LE Audio](#le-audio-sink)).

### Mais fones de ouvido {#developer-more-headphones}

Toca a transmissão em mais fones ao mesmo tempo (consulte [Mais fones de ouvido](#more-headphones)).

### Conexão de áudio entre PCs {#developer-pc-link}

Toca o áudio de outros PCs nos fones deste PC pela rede doméstica. Os PCs são emparelhados uma única vez com um código (consulte [Conexão de áudio entre PCs](#pc-audio-link)).

### Teste de taxa de bits {#developer-rate-test}

Testa a transmissão em várias taxas de bits e conta os pacotes perdidos em cada uma (consulte [Teste de taxa de bits](#rate-test)).

### TWS {#developer-tws}

A ferramenta contém o **Mixer matricial TWS**, **Defasagem entre os fones** e **Balanço entre os fones**.

**Defasagem entre os fones** recentraliza o som em fones true wireless cujos lados esquerdo e direito tocam fora de sincronia pelo LE Audio.

- Funciona durante a reprodução LE Audio (não com Auracast).
- No Bluetooth clássico, ative primeiro **Usar a matriz** e reconecte.
- Arraste o controle para o lado ao qual o som deve ir. Os botões mudam a defasagem em 0,1 ms ou em um quadro do codec (1 ms no Bluetooth clássico). A defasagem dos fones costuma ser um número inteiro de quadros.
- Ative **Mono** para tocar o mesmo som nos dois lados. Assim fica mais fácil encontrar o centro.
- A correção, o balanço e **Mono** não são salvos. Eles são mantidos ao trocar de codec e redefinidos ao conectar outros fones ou alternar entre LE Audio e Bluetooth clássico. A correção também volta a 0 quando a conexão LE Audio cai, porque a defasagem costuma mudar.
- Mudar a correção pode causar um clique.
- Desativar **TWS** ou o modo de desenvolvedor zera a correção e o balanço e desativa **Mono**.

**Balanço entre os fones** deixa um lado até 12 dB mais alto que o outro. Use para verificar se um dos fones toca mais baixo. O volume do outro lado é reduzido, então o som não distorce.

Se uma correção centralizar o som, relate no GitHub e informe os fones, o adaptador, o codec e o número de quadros. Esses relatos nos ajudam a criar uma correção automática.

### Chip {#developer-chip}

- Para usar esta ferramenta, ative **Ferramentas do chip e adaptadores incompatíveis** em **Ferramentas > Escolher ferramentas**.
- Executa um script do chip em um adaptador com WinUSB: solicitações ao chip, digitadas ou carregadas de um arquivo.
- A ferramenta é para quem está adicionando suporte a um chip (consulte [Adicionar suporte a chips](chip-support#chip-scripts)).
- As linhas que podem alterar o chip só são executadas depois que você clica em **Executá-las**.
- Para isso, o Bluetooth para e reinicia na próxima vez que for necessário.
- As ferramentas do chip também funcionam no Linux e no macOS, sem o WinUSB. Consulte [Linux e macOS](chip-support#linux-macos).

Com a mesma opção ativada, **Adaptadores** também oferece:

- **Ler informações do chip**, em um adaptador com WinUSB: salva em `logs\probe\` as respostas do chip a alguns comandos de leitura, para quem está adicionando suporte ao chip. Para isso, o Bluetooth para e reinicia na próxima vez que for necessário. Em seguida, **Relatar no GitHub** abre uma issue com essas informações já preenchidas.
- WinUSB para um adaptador que o KikuLink não consegue usar (consulte [Adaptadores que o KikuLink não consegue usar](usage#unsupported-adapters)).

### Depuração {#developer-debug}

Experimentos, todos desativados por padrão.

- **Mostrar serviços** (consulte [Serviços e chaves de pareamento](#shared-pairing)).

Em **Chaves de pareamento e Windows**:

- **Mostrar chaves de pareamento** (consulte [Chaves de pareamento](#pairing-keys)).
- **Copiar também as chaves LE para o Windows ao restaurar o driver original**: ao clicar em **Restaurar driver original**, grava no Windows as chaves LE do KikuLink (chave de longo prazo, EDIV, Rand, tamanho da chave, chave de resolução de identidade).
  - Apenas para dispositivos cujas chaves LE o Windows já guarda para esse adaptador.
  - As chaves antigas do Windows são salvas em `pairing\replaced_windows_keys.json`, que só a sua conta do Windows pode ler.
- **Comparar com o Windows** (exige permissão de administrador): para um adaptador, conta os dispositivos cujas chaves de conexão e chaves LE são iguais no KikuLink e no Windows, são diferentes ou existem em apenas um dos lados.
  - O resultado mostra e registra apenas números, nunca um endereço ou uma chave, então é seguro compartilhá-lo.
  - O resultado também lista os nomes, tipos e tamanhos dos valores que o Windows guarda para o adaptador e para os dispositivos LE dele, nunca o conteúdo desses valores.

## Opções de codec {#developer-codec-options}

### Configuração de quadros do SBC {#sbc-frame-setup}

**Configuração de quadros**, nas configurações do SBC e do SBC XQ, exige o modo de desenvolvedor.

- Define os blocos, as sub-bandas, a alocação de bits e, no SBC, o modo de canal.
- Automático mantém 16 blocos, 8 sub-bandas, Loudness e Joint stereo.
- Se o dispositivo não aceitar um valor, o KikuLink usa Automático para esse valor ao conectar.
- Em um dispositivo Sony testado por um usuário, 12 blocos distorcem o som e podem causar uma desconexão. A saída do codificador é decodificada corretamente, e as outras quantidades de blocos funcionam bem.
- Suas escolhas ficam salvas, mas não são usadas enquanto o modo de desenvolvedor estiver desativado.

### aptX Adaptive: Sincronizado pela fonte {#aptx-adaptive-source-timed}

A opção **Sincronizado pela fonte** fica nas configurações do aptX Adaptive e do aptX Adaptive LL. Ela não exige o modo de desenvolvedor.

- A opção é para fones que ficam sem som com aptX Adaptive, como o Bose QC Ultra Headphones.
- O KikuLink marca cada pacote com o momento em que ele deve ser reproduzido, de acordo com o relógio do adaptador Bluetooth.
- O adaptador precisa conseguir informar esse relógio. Se não conseguir, a transmissão não começa e o registro informa o motivo.

### Opus (PipeWire) {#opus-pipewire}

- O cartão **Opus (PipeWire)** é o codec Opus 05 do PipeWire, para receptores PipeWire. O cartão aparece apenas com **Desenvolvedor > Transmissão > Configurações de codecs > Codec Opus (PipeWire)** ativado.
- O KikuLink usa o Opus 05 apenas quando você o escolhe, seja qual for a posição do cartão. Com essa opção desativada, o Opus 05 não é usado, mesmo quando escolhido.

#### Detalhes do Opus 05 {#opus-05}

O Opus 05 é o codec de fabricante Opus A2DP próprio do PipeWire (ID de fabricante 0x000005F1, codec 0x1005; `opus_05` no PipeWire). Só o PipeWire implementa esse codec, então o receptor precisa ser um PC que execute o PipeWire como receptor A2DP.

- O KikuLink envia apenas música estéreo (sem 5.1 / 7.1 e sem canal de retorno).
- 48 kHz, quadros de 10 ms (20 ms se o receptor só aceitar esse valor).
- O mesmo codificador libopus e as mesmas taxas de bits do Opus, limitadas ao máximo do receptor.
- O Opus 05 passa no teste de ponta a ponta com um receptor virtual que oferece os recursos do PipeWire, mas ainda não foi testado com um receptor PipeWire real.

| Ubuntu | PipeWire | Decodifica |
|:--|:--|:--|
| 24.04 LTS | 1.0.5 | Apenas Opus 05 |
| 25.10 | 1.4.7 | Opus 05 e o Opus do Android |
| 26.04 LTS | 1.6.2 | Opus 05 e o Opus do Android |

Como receptor A2DP, o PipeWire decodifica o Opus 05 desde a versão 0.3.57 e o Opus do Android (`opus_g`) desde a versão 1.2.0. Nenhum dos dois codecs foi testado com o KikuLink ainda.

### SSC {#ssc}

- O cartão **SSC** é o codec da Samsung para os Galaxy Buds. SSC significa Samsung Scalable Codec; a Samsung chama os modos de 24 bits de Samsung Seamless Codec.
- O KikuLink usa o SSC apenas quando você o escolhe, seja qual for a posição do cartão.
- O SSC funciona com os Galaxy Buds 2 (consulte [Hardware verificado](hardware#headphones)). Os outros modelos de Galaxy Buds ainda não foram testados.

| Taxa de amostragem | Profundidade de bits | Taxa de bits | Com ABR |
|:--|:--|:--|:--|
| 44,1 kHz | 16 bits | 192 kbps | cai para 128 e depois para 88 kbps |
| 48 kHz | 16 ou 24 bits | 192 kbps | cai para 128 e depois para 88 kbps |
| 96 kHz | 24 bits | 584 kbps | cai para 291 e depois para 152 kbps |

- Em **Automático**, o SSC funciona a 48 kHz, e em 24 bits se os fones informarem esse modo.
- A 44,1 e 48 kHz, o SSC funciona a 128 kbps se os fones não informarem 192 kbps.
- A **ABR** reduz a taxa de bits quando a conexão está congestionada e volta a aumentá-la quando a conexão se recupera. Os celulares Galaxy fazem o mesmo.
- Na linha de comando, use `-c ssc`. Adicione `--rate 96000` para 96 kHz.
- O modo de 96 kHz só está disponível com fones que informam esse modo.
- Os Galaxy Buds 2 informam 44,1 e 48 kHz em 16 bits e 48 kHz em 24 bits, mas nenhum modo de 96 kHz. Por isso, nesses fones o SSC funciona a 48 kHz, 24 bits e 192 kbps.
- O KikuLink não tem vínculo com a Samsung, e a Samsung não certificou o suporte do KikuLink ao SSC.

### Modo jogo (LE Audio) {#game-mode}

- O **Modo jogo** é um codec de jogo de baixa latência que alguns headsets e fones LE Audio aceitam além do LC3.
- Para mostrar o cartão **Modo jogo**, ative o modo de desenvolvedor e abra **Configurações de LC3** (a engrenagem no cartão **LC3**) em **Codecs**. Depois, ative a opção do Modo jogo na guia **Desenvolvedor**.
- O KikuLink usa o Modo jogo apenas quando você o escolhe. Se os fones não forem compatíveis com o codec, o KikuLink usa o LC3.
- O Modo jogo funciona a 48 kHz. A taxa de bits é de 328 kbps em um headset estéreo ou de 138 kbps em cada fone de um par.
- O som pode ter artefatos. O Modo jogo funciona com os Creative Aurvana Ace 2 (consulte [Hardware verificado](hardware#headphones)).

### OPPO Hi-Res {#oppo-hi-res-again}

**Solicitar Hi-Res novamente**, nas configurações do LHDC V5, esquece o que o dispositivo informou e o fato de o KikuLink já ter feito a solicitação. A próxima conexão então solicita de novo (consulte [OPPO Hi-Res](usage#oppo-hi-res)).

## Opções dos dispositivos de áudio {#developer-audio-options}

### Crossfeed {#crossfeed}

Com **Desenvolvedor > Recursos > Crossfeed** ativado, cada dispositivo em **Dispositivos de áudio** tem a configuração **Crossfeed** abaixo de **Equalizador**. Com ela, os fones soam mais como alto-falantes: abaixo da frequência da predefinição, cada ouvido também recebe um pouco do outro canal.

- As predefinições vêm do bs2b: **Padrão** (700 Hz, 4,5 dB), **Chu Moy** (700 Hz, 6 dB) e **Jan Meier** (650 Hz, 9,5 dB).
- **Muito forte** (1000 Hz, 2 dB) e **Forte** (700 Hz, 3 dB) misturam mais do outro canal do que qualquer predefinição do bs2b.
- O painel suspenso tem uma opção **Crossfeed** para o dispositivo em uso. Desativar essa opção mantém a predefinição.
- O crossfeed só afeta transmissões estéreo. As alterações são aplicadas imediatamente, mesmo durante a reprodução.

### Microfone dos fones {#mic-earbud}

No modo de desenvolvedor, os fones LE Audio têm a configuração **Microfone** em **Dispositivos de áudio**, na seção **Ajustes do microfone**: **Automático**, **Esquerdo** ou **Direito**.

- **Esquerdo** ou **Direito** usa o microfone desse fone. Se esse fone não tiver microfone ou não estiver conectado, o KikuLink usa o outro.
- Mudar essa configuração faz a transmissão ser configurada de novo.
- Isso ainda não foi testado com fones reais. Fora do modo de desenvolvedor, o KikuLink sempre usa **Automático**.

### Dispositivos padrão do Windows {#developer-default-devices}

No modo de desenvolvedor, **Dispositivos de áudio** mostra **Definir como entrada padrão do Windows enquanto conectado** em **Fonte de entrada**. Essa opção torna o lado de gravação do cabo (*CABLE Output*) o microfone padrão do Windows enquanto o dispositivo está conectado. Fora do modo de desenvolvedor, a opção fica sempre ativada.

- **Definir como saída padrão do Windows enquanto conectado**, com um dispositivo virtual ou um dispositivo de som (consulte [Saída padrão do Windows enquanto conectado](usage#default-output-while-connected)). O Windows não tem uma API pública para alterar o dispositivo padrão. O KikuLink usa a interface não documentada IPolicyConfig, como fazem outras ferramentas de troca de dispositivo de áudio (Windows 10 e 11).
- **Definir como entrada padrão do Windows enquanto conectado**, em **Fonte de entrada**: torna o lado de gravação do cabo (*CABLE Output*) o microfone padrão do Windows enquanto o dispositivo está conectado.

O modo **Ativado** do microfone mantém o microfone aberto. Assim, um aplicativo que grava um dispositivo de saída (por exemplo, a captura de saída de áudio do OBS) pode captar o microfone nesse dispositivo. O modo **Automático** não consegue saber quem está ouvindo uma placa de som. Sem o modo de desenvolvedor, um dispositivo definido como **Ativado** funciona como **Automático**.

### Reconectar fora do alcance {#away-reconnect}

No modo de desenvolvedor, você escolhe com que frequência o KikuLink tenta reconectar fones que saíram do alcance. A configuração fica na guia **Desenvolvedor** de **Dispositivos de áudio > Todos os dispositivos de áudio**. Fora do modo de desenvolvedor, o KikuLink tenta por cerca de 9 minutos, com intervalos cada vez maiores.

- **Limitado**: o KikuLink faz o número de **Tentativas** escolhido, no intervalo de **Tentar a cada**.
- **Sem limite**: o KikuLink continua tentando no intervalo de **Tentar a cada** enquanto **Reconectar automaticamente** estiver ativado.
- **Desativado**: o KikuLink faz só três tentativas rápidas. Depois disso, os fones reconectam quando eles mesmos se conectam ao PC.

Cada tentativa pode tirar os fones de um celular para o qual eles mudaram nesse meio-tempo.

### Todos os dispositivos de áudio nas listas de fontes {#every-audio-device}

Com **Desenvolvedor > Recursos > Mostrar todos os dispositivos de áudio nas listas de fontes** ativado, as listas **Fonte de saída** e **Fonte de entrada** oferecem todos os dispositivos:

- As saídas sem lado de gravação (alto-falantes etc.) aparecem em **Monitoramento**, já que só reproduzem o microfone.
- O cabo de 16 canais do VB-CABLE aparece como *CABLE Output · CABLE In 16ch*: primeiro o lado de gravação compartilhado, depois o nome do próprio cabo.
- O cabo da fonte de saída aparece esmaecido, com *(usado como fonte de saída)* depois do nome.

### Mixer de volume e silenciamento da saída {#volume-mixer}

Com **Desenvolvedor > Recursos > Usar o mixer de volume** ativado, o KikuLink pode silenciar a saída do PC e ajustar o volume de cada aplicativo.

- **Silenciar a saída padrão do Windows enquanto conectado** (na tela **Mixer de volume**; desativado por padrão) silencia esse dispositivo durante a transmissão e reativa o som quando a transmissão termina.
  - O silenciamento vale para todas as fontes de captura, exceto o tom de teste.
  - O silenciamento não afeta o que o KikuLink captura.
- A tecla de mudo do Windows passa então a silenciar os fones: o KikuLink envia silêncio. Pressione a tecla de novo para retomar. O dispositivo continua silenciado.
- As teclas de volume, que no Windows também reativam o som, mantêm o dispositivo silenciado e os fones tocando.
- Com um dispositivo LE Audio, a tecla de mudo apenas mantém o dispositivo silenciado.
- Um dispositivo que você mesmo silenciou continua silenciado.
- Com o modo de desenvolvedor desativado, o silenciamento nunca é aplicado, seja qual for o valor dessa configuração.
- A tela **Mixer de volume** e o painel suspenso ajustam o volume de cada aplicativo, com ou sem o silenciamento. A tela e o painel continuam funcionando com a saída silenciada, quando o mixer do Windows pode cortar o som.
- Se a saída padrão do Windows for um dispositivo virtual, silenciá-la também pode deixar a transmissão sem som. Nesse caso, desative o silenciamento.

{: .warning }
Se o KikuLink for encerrado inesperadamente, o dispositivo continua silenciado. Reative o som no Windows.

## Tamanho máximo do pacote de mídia (por dispositivo) {#max-packet}

**Tamanho máximo do pacote de mídia** define o limite de dados de áudio em cada pacote Bluetooth, de 679 a 1679 bytes.

- Defina o valor em **Desenvolvedor > Transmissão > Configurações de codecs**, com um campo por dispositivo salvo, ou com `--max-packet <bytes>` no modo CLI.
- O limite do próprio dispositivo de áudio (MTU) também vale sempre, e o KikuLink usa o menor dos dois.
- As alterações entram em vigor a partir da próxima conexão.
- O valor fica salvo, mas não é usado enquanto o modo de desenvolvedor estiver desativado. Nesse caso, vale o padrão.

**Recomendamos 1005 (padrão).**

- 1005 cabe em um pacote de banda base Bluetooth (3-DH5).
- Valores maiores economizam apenas 1 a 2% de overhead, e cada pacote perdido faz perder mais áudio.
- 679 cabe em um pacote 2-DH5 e é o mínimo que o LDAC aceita.

## Limite da fila de envio {#send-queue-limit}

**Desenvolvedor > Transmissão > Configurações de codecs > Limite da fila de envio** define por quanto tempo um pacote de mídia pode esperar na fila de envio antes de ser descartado: de 50 a 2000 ms (vazio = 100 ms).

- Em uma boa conexão, o limite não muda nada: nenhum pacote chega perto dele e o atraso continua o mesmo (consulte [Latência](usage#latency)).
- O limite só importa quando o rádio trava. Nesse caso, um limite menor troca uma falha no som por menos atraso depois.

## Áudio obsoleto e reinícios da transmissão {#stale-audio}

Quando o rádio trava, o áudio atrasado é descartado para que o atraso não continue aumentando:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"O pacote passa para o adaptador<br>dentro do limite da fila<br>de envio (100 ms)?"}
    q -->|"Sim"| a{"O adaptador entrega<br>em até 100 ms?"}
    q -->|"Não"| drop["Descartado"]
    a -->|"Sim"| play["Os fones reproduzem"]
    a -->|"Não"| drop
    drop -->|"40% ou mais do áudio<br>perdido em 10 s"| rs["A transmissão reinicia quando a conexão<br>passa 5 s sem perdas"]
```

- Apenas o áudio é descartado: mensagens de controle, AVRCP e chamadas sempre chegam. Um adaptador que não consegue descartar pacotes atrasados mantém todos eles.
- A variável de ambiente `KIKULINK_MEDIA_FLUSH_MS` define outro limite para o adaptador, de até 1279 ms. `0` desativa o descarte, e o limite da fila de envio volta a ser 350 ms (100 ms com a baixa latência do LHDC V5).
- A transmissão reinicia automaticamente no máximo uma vez a cada 30 s. `KIKULINK_RESYNC_LOSS_PCT` define outro limite, e `0` desativa o reinício.
- **Pacotes descartados**, em **Diagnóstico > Transmissão**, inclui os pacotes descartados pelo adaptador.

## Verificar a transmissão de mídia (kikulink_decode) {#verify-stream}

A maioria dos fones não consegue mostrar qual codec está em uso. Com uma captura HCI, você pode verificar o que o KikuLink realmente enviou.

### Gravar uma captura {#hci-capture}

- **Diagnóstico > Iniciar captura HCI** / **Parar captura HCI** grava um registro de pacotes HCI: `hci_<date>_<time>.pklg`, na raiz da pasta de configurações.
- O registro contém a negociação do codec e todos os pacotes de mídia enviados.
- No modo CLI, `--hci-capture <file.pklg>` grava toda a execução.
- Por padrão, a captura é mascarada. Ela não contém áudio, endereços Bluetooth, nomes de dispositivos, chaves de emparelhamento nem entradas de teclado e mouse. O tamanho dos pacotes e os tempos são mantidos.
- **Salvar pacote de diagnóstico** inclui as capturas mascaradas.
- Para manter o áudio para o `kikulink_decode`, ative **Desenvolvedor > Registro de eventos > Manter o áudio nas capturas HCI** antes de iniciar a captura. No modo CLI, adicione `--hci-capture-keep audio`.
- **Manter endereços, chaves e entradas nas capturas HCI** mantém também os nomes de dispositivos. Uma captura gravada com uma dessas duas opções ativada não entra no pacote de diagnóstico.
- Se você iniciar a captura durante uma conexão, o KikuLink grava primeiro os pacotes de estabelecimento da conexão que guardou (estabelecimento do canal L2CAP e sinalização AVDTP, incluindo a negociação do codec). Assim, o arquivo ainda pode ser analisado.

{: .warning }
Com LDAC a 990 kbps, uma captura cresce cerca de 0,5 GB por hora. Capture apenas pelo tempo necessário.

### Verificar uma captura {#check-capture}

Abra a captura no Wireshark ou verifique-a com a ferramenta de desenvolvedor `kikulink_decode` (compilada a partir do código-fonte; consulte [Compilação](building)):

```
kikulink_decode "%APPDATA%\KikuLink\hci_20260925_120000.pklg" -o C:\temp\check
```

A ferramenta acompanha a sinalização AVDTP (SET_CONFIGURATION / RECONFIGURE e se os fones a aceitaram). Ela extrai os pacotes de mídia que o KikuLink enviou e os compara com a configuração negociada:

| Codec | O que é verificado | Saída |
|:------|:-------------------|:------|
| SBC, SBC XQ, FastStream, AAC, aptX, aptX HD, aptX LL, Opus, Opus 05, SSC | Decodificação completa com os decodificadores de referência; parâmetros do quadro em relação à configuração; número de quadros no cabeçalho da carga útil de mídia | `<prefix>.<n>.<codec>.wav` para ouvir |
| LDAC | Apenas os cabeçalhos de quadro (palavra de sincronização, taxa de amostragem, modo de canal, tamanho do quadro), número de quadros, taxa de bits. O `kikulink_decode` não tem decodificador LDAC | Apenas relatório |
| LHDC V5 | Apenas os cabeçalhos de quadro (número de quadros no cabeçalho da carga útil de mídia, números de sequência), taxa de bits. O `kikulink_decode` não tem decodificador LHDC V5 | Apenas relatório |
| aptX Adaptive | Apenas o cabeçalho RTP próprio do codec (carimbo de data/hora por contagem de amostras, modo de latência) e o cabeçalho de pacote do codec. Não existe decodificador de código aberto | Apenas relatório |

- `kikulink_decode --le-audio` faz o mesmo com uma captura de LE Audio (LC3 sobre CIS).
- Para cada transmissão, a ferramenta também informa as lacunas na sequência RTP, a velocidade com que o carimbo de data/hora RTP avança, a taxa de bits e quantos pacotes ACL o controlador Bluetooth informou como concluídos.
- A última linha é `RESULT: OK` ou `RESULT: PROBLEMS FOUND` (código de saída 0 ou 1).

{: .note }
Isso mostra o que o KikuLink enviou e que os dados são válidos para o codec negociado. Como um receptor só consegue decodificar o codec que foi negociado, um som correto nos fones junto com um relatório sem problemas é uma forte evidência de que o codec está realmente em uso.

## Guia Rádio e modo Combinado {#radio-and-blend}

### A guia Rádio {#radio-tab}

**Diagnóstico > Rádio** desenha o mapa de canais que o adaptador informa para a conexão (Read AFH Channel Map). A guia mostra onde a conexão sofre interferência, mesmo em um PC sem Wi-Fi.

- Os canais em vermelho são os que o próprio AFH do adaptador deixou de fora. Com LHDC V5 a 900 ou 1000 kbps fixos em um adaptador RTL8761BU, o KikuLink também deixa de fora os canais em que os pacotes falham repetidamente.
- Quando a maior parte da largura de um canal Wi-Fi está em vermelho, a guia indica esse canal.
- Os canais em cinza com contorno são os que o KikuLink pediu ao adaptador para evitar (Automático ou Manual; consulte [Evitar canais Wi-Fi](usage#avoid-wifi)). Os canais Wi-Fi correspondentes aparecem destacados. Um canal Wi-Fi ocupa cerca de 22 MHz, mas os números ficam a apenas 5 MHz um do outro: ao evitar do 4 ao 9, a área em cinza vai aproximadamente do 2 ao 11.

No modo de desenvolvedor, **Buscar** pede ao Windows uma nova busca de redes Wi-Fi e desenha cada rede de 2,4 GHz sobre a banda, mais alta quanto mais forte for o sinal.

- No Windows 11 24H2 e posterior, a lista conta como dados de localização. O Windows pode pedir acesso à localização e, com **Permitir que aplicativos da área de trabalho acessem sua localização** desativado, o Windows não retorna nenhuma lista.
- A busca não altera o AFH: o modo Automático continua evitando apenas o canal do próprio PC (consulte [Evitar canais Wi-Fi](usage#avoid-wifi) para entender o motivo).

No modo de desenvolvedor, o cartão do dispositivo também mostra **Fabricante informado**: o fabricante que os fones informam. Muitas vezes é o fabricante do chip Bluetooth, e não a marca. O registro anota esse fabricante a cada conexão. Se você nos enviar esse fabricante, o KikuLink poderá reconhecer mais fones.

### Combinado {#afh-blend}

Com **Adaptadores > Desenvolvedor > Modo combinado para evitar canais Wi-Fi** ativado, **Evitar canais Wi-Fi** também oferece **Combinado**, com **Leve**, **Médio** ou **Forte**. O modo Combinado evita os mesmos canais que o Automático e também os canais Bluetooth em que dois indícios apontam interferência:

- Redes Wi-Fi detectadas a até 11 MHz, contadas a partir de -90 dBm e com peso total a -50 dBm.
- Quantas vezes o próprio adaptador deixou o canal de fora nos mapas de canais recentes.

| Configuração | Canais que sempre continuam em uso (de 79) |
|:-------------|:-------------------------------------------|
| **Leve** | 56 |
| **Médio** | 48 |
| **Forte** | 40 |

- Quanto mais rigorosa a configuração, mais facilmente um canal é evitado e menos canais continuam sempre em uso.
- Em Leve ou Médio, uma rede forte sozinha não basta se o adaptador continuar usando o canal sem problemas.
- Enquanto o modo Combinado está ativo, o KikuLink busca redes Wi-Fi a cada 2 minutos. A busca exige acesso à localização, assim como **Buscar**. Sem esse acesso, só o mapa do adaptador decide.
- Com essa opção ou o modo de desenvolvedor desativado, o modo Combinado funciona como Automático.
- No `settings.json` e com `--afh`, os valores são `blend-mild`, `blend-medium` e `blend-strong`.

{: .warning }
O modo Combinado ainda não foi medido em adaptadores reais e pode deixar a conexão pior do que o Automático. Compare-o com o [teste com receptor remoto](#receiver) antes de mantê-lo.

## Teste com receptor remoto (kikulink-sink) {#receiver}

A visualização de qualidade da conexão mostra o que o KikuLink envia. Para ver o que realmente chega, execute o `kikulink-sink` em um segundo PC com Linux.

- O receptor controla diretamente o adaptador Bluetooth comum desse PC. O adaptador integrado serve.
- Ele funciona como receptor A2DP para todos os codecs, incluindo o LDAC.
- Ele mede cada pacote de mídia que chega e disponibiliza as estatísticas pela rede.

### Pela linha de comando {#receiver-cli}

1. No PC com Linux, execute:

   ```bash
   git clone --depth 1 https://github.com/ThemeHackers/kiku-link
   cd KikuLink/tools/kikulink-sink
   sh setup.sh             # uma vez: instala o que falta e compila o receptor (Ubuntu / Debian)
   sudo ./kikulink-sink  # inicia o receptor (root: ele assume o adaptador Bluetooth)
   ```

2. No PC com Windows, feche o KikuLink (área de notificação > **Sair**) e execute:

   ```bash
   kikulink-core.exe --cli --remote-sink auto -c ldac --test-tone
   ```

- `--remote-sink auto` encontra o receptor na rede local e transmite para o adaptador Bluetooth dele, a menos que `-d` indique outro dispositivo.
- `--remote-sink <host[:port]>` indica o receptor em vez de procurá-lo.
- Sem `--test-tone`, o teste envia o áudio do sistema.
- As estatísticas do receptor são exibidas a cada 5 segundos e no final:
  - taxa de bits
  - pacotes perdidos e atrasados (números de sequência RTP)
  - jitter e lacunas
  - cortes e saltos de um buffer de reprodução simulado
  - erros de transmissão / decodificação
  - o RSSI no receptor, em relação à faixa ideal de recepção: 0 = bom, negativo = fraco demais

### Pela janela {#receiver-window}

Não é preciso fechar nada antes: a janela usa o KikuLink que já está em execução.

1. Abra **Ferramentas > Escolher ferramentas** e ative **Teste com receptor remoto**. Em seguida, abra **Ferramentas > Teste com receptor remoto**.
2. Deixe **Receptor** vazio para encontrar o receptor na rede local ou digite o endereço dele. **Conectar** se conecta às estatísticas do receptor.
3. Escolha o codec, as configurações dele e a fonte (**Tom de teste** ou **Áudio do sistema**). Se necessário, defina o MTU do L2CAP e o buffer de reprodução que o receptor oferece.
4. Clique em **Iniciar**. O teste verifica cada etapa e mostra o que este PC enviou ao lado do que o receptor contou.

### Interpretar os resultados {#receiver-results}

- Os dois lados contam os pacotes de uma transmissão a partir do primeiro pacote, então os pacotes enviados e recebidos podem ser comparados: as contagens devem coincidir.
- O Bluetooth retransmite os pacotes de rádio perdidos dentro dos controladores. O adaptador descarta o áudio que não conseguiu entregar em até 100 ms (consulte [Áudio obsoleto e reinícios da transmissão](#stale-audio)).
- Por isso, uma conexão de rádio ruim aparece como lacunas, jitter e cortes no receptor, e como pacotes descartados no lado que envia.
- Nenhum dos lados vê com que frequência os controladores retransmitem.
- O contador de contatos com falha do adaptador inclui apenas os pacotes que o adaptador desistiu de enviar. O áudio descartado após 100 ms também pode entrar nessa conta. Em uma boa conexão, o contador fica em 0.

Observações:

- Enquanto a ferramenta está em execução, o adaptador do receptor não fica disponível para a pilha Bluetooth do próprio PC.
- A descoberta usa um broadcast UDP na porta 51201, então os dois PCs precisam estar no mesmo segmento de rede. Caso contrário, digite o endereço.
- Consulte `tools/kikulink-sink/README.md` para ver todas as opções e o protocolo de estatísticas.

## Receptor A2DP {#a2dp-sink}

Um celular ou outro PC transmite para o KikuLink, e o áudio toca no dispositivo de saída que você escolher.

- Abra **Ferramentas > Escolher ferramentas** e ative **Receptor A2DP**. Depois, ative **Receber áudio** em **Ferramentas > Receptor A2DP**.
- Por 3 minutos, outros dispositivos encontram o PC como receptor de áudio. Emparelhe e conecte pelo celular. Um dispositivo já emparelhado pode se conectar mais tarde, enquanto a ferramenta estiver ativada.
- Escolha a saída na ferramenta. Sem uma escolha, é usada a saída padrão.
- O volume do celular define o volume da reprodução (volume absoluto do AVRCP).
- Os codecs compatíveis são SBC (incluindo SBC XQ), AAC, aptX, aptX HD, aptX LL, FastStream, Opus, Opus 05, SSC, LDAC e LHDC V5. O KikuLink não tem decodificador para aptX Adaptive e, por isso, não o oferece.
- Em **Codecs permitidos**, você define quais codecs o celular pode escolher. Só é possível mudá-los enquanto **Receber áudio** está desativado. O SBC é sempre permitido. O Opus do Google vem desativado: um Pixel alternava entre Opus e aptX HD sempre que a reprodução começava, e nenhum som tocava.
- A transmissão para os fones continua enquanto a ferramenta recebe. As duas dividem o tempo de rádio de um só adaptador: com codecs de taxa de bits alta em ambas, qualquer uma pode falhar. Reduzir a qualidade dos fones ou usar um [segundo adaptador](#a2dp-sink-second-adapter) ajuda.
- Desativar a ferramenta desconecta o dispositivo e deixa o PC invisível de novo. Reiniciar o KikuLink ou o Bluetooth também desativa a ferramenta.
- O relógio do celular nunca é idêntico ao do PC. O KikuLink toca um pouco mais rápido ou mais devagar para manter o buffer estável, sem descartar nem repetir amostras. **Correção de clock** mostra a diferença em ppm.
- Enquanto a ferramenta está ativada, **Diagnóstico > Recepção** mostra gráficos do último minuto, para você ver estalos e desvios de clock na hora em que acontecem. A página também mostra a conexão com o celular: sinal (RSSI), salto de canais (AFH) e quanto tempo de rádio a transmissão recebida usa. O tempo de rádio é estimado pelos pacotes que chegam e, portanto, não inclui os reenviados.
- **Diagnóstico > Rádio** também mostra a conexão com o celular, em um cartão **Recepção** próprio. Quando a ferramenta usa o adaptador dos fones, **Total incluindo recepção** soma o tempo de rádio das duas transmissões. Acima de cerca de 80%, qualquer uma pode falhar.

Na linha de comando: `kikulink-core.exe --cli --a2dp-sink`, opcionalmente com `--sink-output <arquivo>.wav` ou junto com uma transmissão (`-d <endereço>`). `--sink-codecs sbc,aac,aptxhd,opus` define os codecs permitidos.

{: .warning }
Enquanto a ferramenta está ativada, qualquer dispositivo próximo pode se emparelhar com o PC sem confirmação. Desative-a quando terminar.

### Reenviar o áudio recebido {#a2dp-sink-relay}

O áudio recebido pode ser a fonte de uma transmissão para fones ou de uma transmissão Auracast. Isso também funciona com um celular sem LE Audio.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    phone["Celular ou<br>outro PC"] -->|"Bluetooth"| bc["KikuLink:<br>decodifica, armazena cerca de 80 ms<br>e codifica de novo"]
    bc -->|"Bluetooth"| hp["Fones de ouvido"]
    bc -->|"Auracast"| au["Ouvintes do<br>Auracast"]
```

- Em **Dispositivos de áudio**, escolha **Recebido por Bluetooth** como fonte do dispositivo. Para o Auracast, escolha essa fonte na guia **Auracast**.
- O áudio vai direto para a transmissão, sem passar por um dispositivo do Windows. Enquanto uma transmissão o usa, ele não toca na saída do PC.
- Quando nada é recebido, a transmissão envia silêncio e continua ativa.
- Se a taxa de amostragem do celular for diferente da taxa da transmissão, o KikuLink faz a conversão. O KikuLink também acompanha o relógio do celular, e o buffer se mantém em cerca de 80 ms.
- Os atrasos se somam: a conexão com o celular, o buffer e o atraso próprio dos fones ou do Auracast.
- Fora do modo de desenvolvedor, um dispositivo com essa fonte recebe o que o Windows está tocando.
- Isso também funciona com a ferramenta em um [segundo adaptador](#a2dp-sink-second-adapter). Nesse caso, a recepção e o envio têm cada um o seu rádio.

Na linha de comando: adicione `-m bluetooth` a `--a2dp-sink -d <endereço>` ou a `--a2dp-sink --auracast <nome>`.

### Receber com um segundo adaptador {#a2dp-sink-second-adapter}

Com um segundo adaptador USB para receber, a recepção e a transmissão para os fones usam cada uma o próprio rádio. O segundo adaptador precisa usar o WinUSB.

- Escolha o adaptador em **Adaptador de recepção**. O padrão é **O mesmo usado pelos fones de ouvido**. A lista não pode ser alterada enquanto só um adaptador usar o WinUSB.
- O segundo adaptador funciona em um processo próprio enquanto a ferramenta está ativada. O Bluetooth principal do KikuLink não usa esse adaptador até a ferramenta ser desativada.
- O celular é emparelhado separadamente com o segundo adaptador. Esses emparelhamentos ficam em `sink-adapter\pairing\`, separados dos emparelhamentos dos seus fones.
- Desativar a ferramenta ou sair do KikuLink encerra esse processo. Se ele parar inesperadamente, a ferramenta é desativada e os fones continuam tocando.
- **Diagnóstico > Recepção** mostra a conexão e o tempo de rádio do segundo adaptador. Esse tempo não conta para o adaptador dos fones.
- Dois adaptadores lado a lado ainda dividem a banda de 2,4 GHz. Um cabo de extensão USB ajuda a afastá-los.
- Isso ainda não foi testado com dois adaptadores reais.

Na linha de comando: adicione `--sink-adapter <ID da instância>` a `--a2dp-sink`. É o mesmo ID da instância usado em `-u`.

## Receptor LE Audio {#le-audio-sink}

Um celular ou outro PC transmite para o KikuLink por LE Audio, e o áudio toca no dispositivo de saída que você escolher.

- O adaptador precisa ser compatível com LE Audio (consulte [LE Audio](usage#le-audio)). A ferramenta não funciona enquanto o compartilhamento com o Windows está configurado em **Ferramentas > Periféricos**.
- Abra **Ferramentas > Escolher ferramentas** e ative **Receptor LE Audio**. Depois, ative **Receber áudio** em **Ferramentas > Receptor LE Audio**.
- No celular, emparelhe com **KikuLink**. O PC fica visível enquanto a ferramenta está ativada.
- O codec é LC3, até 48 kHz em estéreo. O celular não pode usar o microfone do PC.
- Em um mesmo adaptador, só um dos dois pode ficar ativado: este receptor ou o [receptor A2DP](#a2dp-sink). Ao ativar um, o outro é desativado. Um receptor A2DP em um [segundo adaptador](#a2dp-sink-second-adapter) continua ativado.
- Enquanto a ferramenta está ativada, os dispositivos não podem se conectar ao PC por Bluetooth clássico. Conecte os fones pelo KikuLink.
- Ao desativar a ferramenta, o celular é desconectado.

Na linha de comando: `kikulink-core.exe --cli --le-audio-sink`, opcionalmente com `--sink-output <arquivo>.wav`.

{: .warning }
Enquanto a ferramenta está ativada, qualquer dispositivo próximo pode se emparelhar com o PC sem confirmação. Desative-a quando terminar.

## Mais fones de ouvido {#more-headphones}

O áudio do Windows toca ao mesmo tempo em até 3 fones adicionais, além dos fones da transmissão (somente A2DP).

- Abra **Ferramentas > Escolher ferramentas** e ative **Mais fones de ouvido**. Depois, em **Ferramentas > Mais fones de ouvido**, escolha **Adicionar** ao lado dos fones salvos que você quer usar.
- Os fones adicionados se conectam sempre que há uma transmissão em andamento. Eles se reconectam automaticamente depois de serem desligados ou saírem do alcance. **Remover** os desconecta.
- **Codec.** Cada um dos fones adicionados usa o próprio codec. Mudar o codec reconecta esses fones.
  - Em **Automático**, o KikuLink escolhe um codec com taxa de bits moderada, para que todas as transmissões caibam em um adaptador. É o codec da transmissão, se for AAC, aptX Adaptive, aptX ou SBC e os fones o aceitarem. Caso contrário, é o primeiro dessa lista que os fones aceitam.
  - No modo automático, o AAC funciona a 192 kbps e o SBC com bitpool 35. O aptX Adaptive começa na taxa intermediária, com ABR. Os codecs aptX HD, LDAC, LHDC V5, SBC XQ e Opus nunca são escolhidos automaticamente para os fones adicionados.
  - Você pode escolher qualquer codec que os fones aceitem, e o KikuLink o usa sem alterações.
- Se fones no modo automático continuarem perdendo áudio (pelo menos 2% dos pacotes por 15 segundos), o KikuLink os reconecta uma vez com uma taxa menor: AAC a 128 kbps ou SBC com bitpool 29. Eles mantêm essa taxa até a transmissão terminar ou você escolher outro codec.
- Os fones adicionados usam a taxa de amostragem da transmissão se o codec deles a aceitar, até 48 kHz no modo automático. Caso contrário, o KikuLink reamostra o áudio.
- Cada um dos fones adicionados tem a própria fila de envio, o próprio ABR e o próprio descarte de áudio obsoleto (consulte [Áudio obsoleto](#stale-audio)). Exceto em um par TWS, as configurações da transmissão (equalizador, crossfeed, troca E/D, sincronização de volume) valem apenas para os fones da transmissão. Os fones adicionados mantêm o próprio volume.
- **Alinhamento.** Os fones tocam cada pacote um pouco depois de recebê-lo, e muitos informam esse atraso (**Atraso do dispositivo (informado)** em Diagnóstico). O KikuLink envia o áudio mais tarde aos fones com atraso menor, e todos tocam juntos se os valores informados estiverem certos. A ferramenta mostra esse atraso extra como **Atraso de sincronização**. Se alguns fones informarem o atraso errado, use **Deslocamento** para que toquem antes ou depois.
- Se os fones adicionados tiverem um atraso maior que os da transmissão, o KikuLink atrasa os fones da transmissão para igualar. O áudio deles é interrompido uma vez.
- **Tempo de rádio.** Um só adaptador leva todas as transmissões. O Bluetooth clássico transporta cerca de 1 a 1,4 Mbit/s de áudio em uma boa conexão, e menos com interferência.
  - Três ou quatro transmissões de 200 a 380 kbps devem caber. Codecs de taxa de bits alta (LDAC, LHDC V5, aptX HD) em dois ou mais fones podem não caber.
  - Uma transmissão que não dá conta descarta o áudio antigo. Se o codec aceitar ABR, o ABR reduz a taxa de bits. Nos fones adicionados, o ABR está sempre ativado.
  - Adicionar fones não muda o codec da transmissão. Se ele usar uma taxa de bits alta, escolha uma menor no cartão do codec.
- Em **Canais**, você define o que cada um dos fones toca: **Estéreo**, **Esquerdo**, **Direito** ou **Mono**. Por exemplo, duas caixas de som podem tocar um lado cada.
- **Adicionar como TWS** une os fones da transmissão e os que você adiciona em um só par estéreo (**Par TWS**). Os fones da transmissão tocam o lado esquerdo, e os adicionados, o direito. Só é possível ter um par por vez.
  - O equalizador, o crossfeed e a troca E/D da transmissão valem para os dois lados. O lado adicionado usa o codec da transmissão se os fones o aceitarem.
  - **Defasagem do par** corrige um atraso entre os dois lados. Com **Volume em conjunto** ativado, os dois volumes mudam juntos.
  - O modo headset não é iniciado enquanto houver um par adicionado.
- Fones com codecs diferentes ainda podem tocar um pouco fora de sincronia, mesmo informando o atraso certo. Usar o mesmo codec em todos costuma dar a melhor sincronia.
- A ferramenta Receptor A2DP pode funcionar ao mesmo tempo: um celular que se conecta ao PC vai para ela, e os fones que o KikuLink conecta vão para as transmissões.
- Não funciona com transmissões LE Audio. O modo headset (o link de voz) pausa os fones adicionados junto com a transmissão.

Na linha de comando: `kikulink-core.exe --cli -d <endereço> --also <endereço>[,<endereço>]`, com `--also-at`, `--also-for`, `--also-offset`, `--also-codec` e `--also-codec-at` (consulte `--help`).

## Conexão de áudio entre PCs {#pc-audio-link}

Ouça outros PCs nos fones conectados a este PC. Os aplicativos desses PCs também podem usar o microfone dos fones.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    send["PCs de envio<br>(até 4)"] -->|"Áudio pela<br>rede doméstica"| recv["PC receptor"]
    recv -->|"Bluetooth"| hp["Fones de ouvido"]
    hp -.->|"Microfone"| recv
    recv -.->|"Microfone"| send
```

Emparelhe os PCs uma única vez com um código, como um dispositivo Bluetooth:

1. Em cada PC, ative **Configurações > Avançado > Modo de desenvolvedor**. Depois, abra **Ferramentas > Escolher ferramentas** e ative **Conexão de áudio entre PCs**.
2. No PC com os fones, escolha **Reproduzir o áudio de outros PCs** em **Ferramentas > Conexão de áudio entre PCs**. Quando o Windows perguntar, permita o KikuLink no Firewall do Windows.
3. Nesse PC, selecione **Permitir um novo PC** em **PCs emparelhados**. Aparece um código de 6 dígitos, válido por 2 minutos.
4. No PC de envio, escolha **Enviar o áudio deste PC** e selecione **Procurar** em **PCs receptores na rede**.
5. Selecione **Emparelhar** ao lado do PC receptor, digite o código e selecione **Emparelhar** de novo. A ferramenta mostra **Conectado ao PC receptor** quando o áudio começa a chegar.

Mais sobre o emparelhamento:

- O emparelhamento é encerrado após 3 códigos errados ou 2 minutos. Selecione **Permitir um novo PC** de novo para obter outro código.
- O código aparece apenas na janela em que você selecionou **Permitir um novo PC**. Se você fechou essa janela, selecione **Obter um novo código**. O código antigo deixa de funcionar.
- Os dois PCs guardam o emparelhamento. **Remover**, em **PCs emparelhados**, apaga o emparelhamento só no PC em que você o seleciona. Para desemparelhar dois PCs por completo, selecione **Remover** em ambos.
- Um PC emparelhado com vários PCs receptores envia para o escolhido em **Enviar para**.
- O áudio entre PCs emparelhados é criptografado. Um PC não emparelhado não pode enviar áudio nem ouvir o microfone.
- Enquanto um PC estiver com **Reproduzir o áudio de outros PCs** selecionado, outros PCs da rede local veem o nome dele ao procurar.

Algumas redes bloqueiam a busca entre PCs. Se o PC receptor não aparecer na lista, digite o endereço IP ou o nome dele em **Endereço do PC receptor** e selecione **Procurar** de novo. A partir daí, o PC de envio sempre se conecta a esse endereço.

Todos os PCs usam a porta 51210, a menos que você mude **Porta**. Use a mesma porta em todos os PCs.

**Reprodução.**

- No PC receptor, o áudio dos outros PCs toca na saída padrão do Windows e se mistura com o som do próprio PC. Com a fonte de saída habitual, os fones tocam os dois.
- Para enviar o áudio de um PC direto para os fones, escolha **Recebido de outro PC** como fonte de saída do dispositivo em **Dispositivos de áudio**. Nesse caso, só toca o primeiro PC que enviar áudio.
- O PC de envio continua tocando nos próprios alto-falantes, a menos que a saída padrão dele esteja sem som ou seja um dispositivo virtual.
- O áudio chega cerca de 50 a 100 ms depois do som do próprio PC de envio.
- O som surround é convertido em estéreo no PC de envio.

**Microfone.** Os aplicativos do PC de envio podem usar o microfone dos fones, por exemplo em uma chamada:

- No PC de envio, ative **Usar o microfone dos fones neste PC**.
- Em **Microfone para aplicativos**, escolha um cabo virtual. A lista usa os mesmos nomes de cabos que os seus aplicativos. No aplicativo, escolha o mesmo cabo como microfone.
- Com um cabo virtual, o PC de envio usa o microfone só enquanto um aplicativo desse PC grava pelo cabo. Com **Saída padrão**, ele usa o microfone enquanto **Usar o microfone dos fones neste PC** estiver ativado.
- Se o microfone dos fones estiver em **Automático** em **Dispositivos de áudio** no PC receptor, os fones mudam para a qualidade de chamada enquanto um PC de envio usa o microfone. Nesse período, a música perde qualidade.
- Os ajustes de microfone do PC receptor (ganho, supressão de ruído) não se aplicam ao áudio enviado a outros PCs.

## Teste de taxa de bits {#rate-test}

Encontra a taxa de bits mais alta que o seu adaptador e os seus fones transmitem sem perdas. Primeiro, inicie uma transmissão. Depois, abra **Ferramentas > Escolher ferramentas**, ative **Teste de taxa de bits** e escolha **Iniciar** em **Ferramentas > Teste de taxa de bits**.

- **Etapas**: as taxas de bits a testar, em kbps. Deixe o campo vazio para usar as etapas sugeridas. Nos codecs baseados em quadros, elas ficam dos dois lados de cada ponto em que o número de quadros por pacote muda, conforme o tamanho de pacote da transmissão.
- **Tempo por etapa**: quanto tempo cada etapa toca. As perdas nos primeiros 5 segundos após cada mudança contam como **Perdas no início**, e as seguintes, como **Perdas após o início**.
- **Teste longo dos dois melhores**: as duas etapas com menos perdas tocam de novo por esse tempo.

O que muda em cada codec:

| Codec | Etapas |
|---|---|
| LHDC V5, AAC, Opus, Opus 05 | A taxa de bits do codificador, como no campo de taxa de bits das configurações de desenvolvedor do codec |
| LDAC | Os modos de qualidade: 330, 660 e 990 kbps |
| SBC, SBC XQ | O bitpool, dentro do intervalo aceito pelos fones |
| aptX, aptX HD, aptX LL, aptX Adaptive, FastStream, SSC | Nada: não é possível definir a taxa de bits |

Cada etapa muda apenas o codificador. A conexão é mantida e o som continua, com uma breve interrupção a cada mudança. O ABR fica desativado durante o teste. Quando o teste termina ou é interrompido, ou quando a transmissão acaba, as configurações da transmissão são restauradas. O teste não salva nada.

As perdas são os contadores do próprio KikuLink: pacotes descartados da fila de envio, pacotes que o adaptador descartou sem entregar e erros de envio. Elas não medem o que chegou aos seus ouvidos. **Copiar resultados** copia a tabela como texto para um relato de problema. O log tem a mesma tabela.

Na linha de comando, `--rate-test <etapa>[:<longo>[:<etapas>]]` inicia o teste 2 segundos após o começo da transmissão, por exemplo `--rate-test 20:180:400,530,540`.

## Serviços e chaves de pareamento {#shared-pairing}

Com **Desenvolvedor > Depuração > Mostrar serviços** ativado, um dispositivo salvo tem uma etiqueta **Serviços** em **Dispositivos de áudio**.

- Em uma entrada de LE Audio, a etiqueta lista os serviços GATT que o dispositivo tinha na última conexão, sem chaves.
- Em um dispositivo clássico, a etiqueta abre as chaves de pareamento (com **Mostrar chaves de pareamento** ativado) e a lista de serviços.

### Chaves de pareamento {#pairing-keys}

Com **Desenvolvedor > Depuração > Mostrar chaves de pareamento** ativado, a seção **Chaves de pareamento** aparece primeiro, recolhida até você clicar nela. A seção é uma tabela de **Nome** / **Valor**, como a dos serviços:

| Nome | Valor |
|:-----|:------|
| **Chave de conexão** | A chave de conexão que o KikuLink guarda para o dispositivo e o tipo dela |
| **Chave de longo prazo (LTK)** | A chave LE do dispositivo, com o tamanho dela (por exemplo, *Tamanho da chave 16*) |
| **Chave de resolução de identidade (IRK)** | A outra chave LE do dispositivo |

De onde vêm as chaves LE:

- As chaves LE vêm da chave de conexão. O KikuLink solicita essas chaves ao dispositivo logo após o pareamento, ou na próxima conexão se o dispositivo foi pareado antes (uma vez por dispositivo a cada inicialização do Bluetooth).
- Os dois lados derivam a chave de longo prazo a partir da chave de conexão (derivação de chaves entre transportes), e o dispositivo envia a chave de resolução de identidade dele.
- Só os dispositivos compatíveis com esse recurso fornecem as chaves LE, e apenas em uma conexão conduzida pelo KikuLink (normalmente uma que ele abriu). O LE Audio não precisa estar ativado.
- Uma chave que o KikuLink não tem aparece como **Indisponível**, nunca com um valor inventado.
- Se as chaves LE estiverem faltando, uma linha abaixo das chaves explica o motivo: ainda não foram solicitadas (o KikuLink só as solicita em uma conexão que ele abre) ou a resposta do dispositivo (não pode fornecê-las, recusou, não respondeu).

Copiar chaves:

- As chaves são exibidas na ordem de bytes em que o Bluetooth as envia (byte menos significativo primeiro).
- O Windows não armazena o tipo da chave, então uma chave importada do Windows recebe o tipo 4.
- O botão de copiar ao lado de uma chave copia essa chave. Por exemplo, outro sistema no mesmo PC pode usar o mesmo pareamento com o mesmo adaptador.

{: .warning }
Qualquer pessoa com essas chaves pode se passar pelo dispositivo. Não compartilhe as chaves.

### Serviços {#services}

- Abaixo das chaves (ou sem elas, com **Mostrar chaves de pareamento** desativado), a etiqueta lista os serviços que o dispositivo oferece, em uma tabela de **Nome** / **GUID**.
- **Nome** é o nome Bluetooth. Se não houver, é o nome dado pelo próprio dispositivo e, por último, o nome de um fabricante conhecido, como Qualcomm GAIA ou Google Fast Pair. Se não houver nenhum, aparece **Serviço desconhecido**.
- O KikuLink solicita a lista enquanto o dispositivo está conectado. Caso contrário, a etiqueta mostra a lista da última conexão do dispositivo.

## Codificador aptX Adaptive {#aptx-adaptive-encoder}

- O codificador é o codificador aptX Adaptive escrito inteiramente em Rust do [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (MIT).
- O projeto original o descreve como uma reimplementação clean-room cujas tabelas numéricas foram reconstruídas a partir de binários da Qualcomm distribuídos em produtos e obtidos legalmente, e de capturas pelo ar. Nenhum código, SDK ou binário da Qualcomm está incluído (consulte [Licenças](licenses)).
- O aptX Adaptive passa nos testes unitários, no conjunto de testes bit a bit do projeto original e no teste de ponta a ponta com o receptor Bluetooth virtual (`tools/kikulink-emu-test`).
- O teste de ponta a ponta verifica o cabeçalho RTP, o tamanho dos pacotes e os tipos de quadro. O áudio não é decodificado, porque não existe um decodificador de código aberto.
- Segundo o projeto original, o codificador funciona no Linux / PipeWire com o Bose QuietComfort Ultra (1ª geração) e o B&W Px7 S2e a 48 kHz, nos modos Alta qualidade e Baixa latência.

## Notas sobre a implementação dos codecs {#codec-implementation}

- **aptX HD e aptX Low Latency** seguem as implementações do Android / PipeWire. Os dois funcionam em um dispositivo real (consulte [Hardware verificado](hardware)).
- **LHDC V5**: o KikuLink usa uma versão em C do codificador LHDC V5 que o Google adicionou ao Android 17 (AOSP, Apache-2.0). A saída dessa versão é idêntica bit a bit à do codificador em Rust do AOSP, e a sinalização A2DP segue o `a2dp_vendor_lhdcv5` do Android. O LHDC V2/V3 e o modo sem perdas "LHDC-RAW" não têm codificador de código aberto.
- **aptX Adaptive**: consulte [Codificador aptX Adaptive](#aptx-adaptive-encoder). A baixa latência usa 270 kbps em receptores R2. 96 kHz exige um receptor R2 que informe 96 kHz. A baixa latência nunca usa 96 kHz, e o modo Automático transmite a 48 kHz. Na linha de comando, escolha o aptX Adaptive com `-c aptxad`.
- **Opus**: o codec de fabricante Opus A2DP do Android (Android 13+, ID de fabricante 0x000000E0 Google), quadros de 20 ms, libopus 1.6.1. 256 kbps estéreo, como o Android solicita (Padrão 192, Móvel 128 kbps). Passa no teste de ponta a ponta com um receptor virtual.
- **SBC XQ** usa canal duplo, bitpool 43 a 48 kHz (552 kbps), e exige um receptor cujo SBC permita canal duplo com bitpool 29 ou maior.
- **FastStream** passa no teste de ponta a ponta com um receptor virtual.

## Plataformas compatíveis {#platform-support}

| Componente | Windows 10 (x64 / ARM64) | Windows 11 (x64 / ARM64) | Linux (Ubuntu) |
|:----------|:----------------:|:----------------:|:--------------:|
| **KikuLink** (janela, área de notificação) | ✅ (ainda não testado em hardware real) | ✅ | Experimental, ainda sem versão lançada (consulte [Linux](usage#linux)) |
| `kikulink-core --cli` (linha de comando) | ✅ (ainda não testado em hardware real) | ✅ | Experimental, ainda sem versão lançada (consulte [Linux](setup#linux)) |
| [Compilação a partir do código-fonte](building) | ✅ (Rust, Visual Studio 2022+) | ✅ (Rust, Visual Studio 2022+) | ✅ (consulte [Compilar no Linux](building#linux)) |
| `kikulink_decode` (verificador da transmissão) | ✅ | ✅ | ✅ |
| Teste de ponta a ponta `tools/kikulink-emu-test` | ✅ | ✅ | ✅ (alguns casos exigem o Windows) |
| Adaptador virtual `kikulink-emu --controller vhci` | ❌ | ❌ | ✅ |
| [Receptor de medição](#receiver) `tools/kikulink-sink` | ❌ | ❌ | ✅ |

- O `setup.sh` instala o Rust e as bibliotecas de decodificação do receptor de medição. O script é compatível com Ubuntu e Debian. Em outras distribuições, instale os pacotes manualmente.
- Ainda não há uma versão lançada para macOS. Você pode compilar o aplicativo a partir do código-fonte (consulte [Compilação](building#macos)).

## Detalhes dos adaptadores {#adapter-details}

- **Intel AX211**: carregar o firmware a partir do bootloader leva de 1,5 a 1,7 s. `ibt-0180-0041` é a variante 0x1B, e `ibt-1040-0041` é a variante 0x19.
- **Intel 7260 / 3160 / 7265 / 3165 / 3168**: o KikuLink aplica o patch `ibt-hw-*.bseq` correspondente da pasta `intel/` do linux-firmware, quando ele está presente.
- **Broadcom**: o KikuLink também detecta adaptadores que informam a classe de fabricante `FF/01/01` em vez da classe Bluetooth `E0/01/01` (dongles OEM BCM20702).
- **Actions ATS2851**: o adaptador lista comandos que não suporta. O KikuLink oculta esses comandos.
- **Dongle "Realtek Bluetooth 6.0" (0BDA:A760)**: informa a subversão LMP 0x8761.
- **Firmware da Realtek**: se o linux-firmware não tiver um arquivo de configuração para um chip, **Baixar firmware** salva um `_config.bin` vazio, e o chip usa as próprias configurações. O KikuLink verifica cada arquivo com o hash SHA-256 esperado.
- **LE Audio no MediaTek MT7925** reproduziu áudio apenas em alguns testes.

## Equipamento de teste {#test-equipment}

| O quê | Configuração | Codecs | Resultado |
|:--|:--|:--|:--|
| Receptor de medição [`tools/kikulink-sink`](#receiver) (versão anterior em Python) | TP-Link UB500 → Ubuntu 26.04 (Intel AX201) pelo ar | SBC, AAC, aptX, aptX HD, aptX LL, LDAC | ✅ Recebido sem perdas |
| Conexão virtual `tools/kikulink-emu` | Sem rádio | Todos os codecs e LE Audio | ✅ Passa no teste de ponta a ponta |

## Todas as opções {#all-options}

As principais opções de `kikulink-core.exe --cli` (uso básico: [Modo CLI](usage#cli-mode)). `-h` lista todas as opções.

| Opção | Descrição |
|:------|:----------|
| `-d <addr>` | Endereço Bluetooth dos fones / do receptor (`AA:BB:CC:DD:EE:FF`; padrão: o primeiro dispositivo de áudio pareado com o Windows ou o Linux) |
| `--device-name <name>` | O nome do dispositivo, com `-d`, como em um dispositivo salvo |
| `--noise-control <mode>` | Fones com controle de ruído: muda para este modo de controle de ruído (`off`, `anc`, `transparency`, `adaptive`) assim que os fones oferecerem suporte |
| `-l` | Listar os dispositivos Bluetooth pareados com o Windows ou o Linux e sair |
| `-u <adapter>` | O adaptador USB a usar quando vários têm WinUSB: ID da instância, caminho do dispositivo ou `VID:PID` (por exemplo, `0bda:8771`). No Linux, você também pode usar o nome do adaptador no sistema, como `hci0` |
| `-c <codec>` | `ldac`, `aptxhd`, `aptxll`, `aptx`, `aptxad`, `aac`, `sbcxq`, `sbc`, `lhdcv5`, `opus`, `opus05`, `ssc`, `faststream`, `auto` (padrão: `auto`) |
| `-q <mode>` | Qualidade: `hq` (Alta, padrão); LDAC e LHDC V5 também `sq` (Média) e `mq` (Baixa); LHDC V5 também `mhq` (Média-alta); aptX Adaptive também `ll` (Baixa latência). Os outros codecs usam `hq` em qualquer nível |
| `-a` | ABR (LDAC, LHDC V5 e aptX Adaptive; SBC / SBC XQ: bitpool adaptativo) |
| `--fallback` | Se os fones não oferecerem o codec de `-c`, usar o melhor que eles oferecem, como faz o aplicativo, em vez de parar com um erro |
| `-m <mode>` | Modo de captura: `loopback` (padrão), `virtual`, `app`, `bluetooth` (com `--a2dp-sink`), `pc_link` (consulte [Conexão de áudio entre PCs](#pc-audio-link)) |
| `--audio-device <id>` | Dispositivo de reprodução para `-m virtual` |
| `--app <exe>` | Arquivo do programa para `-m app`, como `spotify.exe` no Windows, `firefox` no Linux ou `Music` no macOS |
| `--headset-mic` | Microfone dos fones (consulte [Fonte de entrada](usage#input-source)): reproduz o microfone dos fones em `--mic-output`; enquanto isso, um dispositivo clássico toca com qualidade de chamada. Com `--le-audio`, usa a configuração de LE Audio que também transporta o microfone |
| `--mic-output <name>` | O dispositivo de saída em que o microfone é reproduzido, indicado por parte do nome (por exemplo, `"CABLE Input"`; padrão: a saída padrão do Windows), ou um arquivo `.wav` a ser gravado. No Linux, o padrão é um dispositivo de entrada chamado [KikuLink Microphone](setup#linux-microphone) |
| `--voice-codec <cvsd\|msbc\|lc3_swb>` | Com `--headset-mic` e um dispositivo clássico: o melhor codec de chamada a usar (o próximo inferior se os fones não o suportarem; padrão: o melhor que os dois lados suportam) |
| `--mic-rate <Hz>` | Com `--headset-mic --le-audio`: a taxa de amostragem do microfone (por exemplo, `16000`; se os fones não a suportarem, é usada a primeira taxa que eles suportam) |
| `--mic-gain <dB>` | Com `--headset-mic`: o ganho do microfone (de -12 a 24; padrão 0) |
| `--mic-noise-suppression` | Com `--headset-mic`: suprime o ruído do microfone |
| `--rate <hz>` | Taxa de amostragem da captura (padrão: 48 kHz, ou outra taxa que o dispositivo informe, se ele não tiver 48 kHz) |
| `--bits <16\|24>` | Profundidade de bits (padrão: 24 quando o codec suporta) |
| `--max-packet <bytes>` | Tamanho máximo do pacote de mídia, 679-1679, padrão 1005 (consulte [Tamanho máximo do pacote de mídia](#max-packet)) |
| `--sbc-blocks <n>`, `--sbc-subbands <n>`, `--sbc-alloc <method>`, `--sbc-bitpool <n>` | Configuração de quadros do SBC / SBC XQ: blocos 4/8/12/16 (padrão 16), sub-bandas 4/8 (padrão 8), alocação `loudness` (padrão) ou `snr`, bitpool (padrão: de acordo com a qualidade; acima de 53 requer `--unlisted-options`) |
| `--sbc-mode <mode>` | Modo de canal do SBC: `joint_stereo` (padrão), `stereo`, `mono` (o canal duplo é `-c sbcxq`) |
| `--afh <auto\|off\|6,11>` | Classificação de canais AFH pelo host (consulte [Qualidade da conexão e AFH](usage#link-quality)) |
| `--remote-sink <host[:port]\|auto>` | Mostrar o que o receptor remoto recebe; sem `-d`, transmitir para esse receptor (consulte [Teste com receptor remoto](#receiver)) |
| `--scan [seconds]` | Listar os dispositivos próximos e sair (padrão: 10 segundos) |
| `--probe` | Salvar em `logs\probe\` as respostas do adaptador a comandos de leitura e sair, para adaptadores que o KikuLink ainda não consegue usar (consulte [Adicionar suporte a chips](chip-support)) |
| `--script <file>`, `--allow-writes` | Executar um script do chip no adaptador, salvar o relatório e sair; `--allow-writes` permite executar as linhas que podem alterar o chip (consulte [Adicionar suporte a chips](chip-support#chip-scripts)) |
| `-h` | Mostrar a ajuda |
| `--services` | Listar os serviços que o dispositivo anuncia via SDP depois que a transmissão começa |

### Opções de LE Audio {#le-audio-cli}

`kikulink-core.exe --cli -h` lista todas as opções de LE (consulte [LE Audio](usage#le-audio)):

| Opção | Descrição |
|:------|:----------|
| `--le-audio -d <address>` | Transmitir para um dispositivo LE Audio |
| `--le-device <address>` | Adicionar outro dispositivo do grupo (o segundo fone) |
| `--le-scan` | Listar os dispositivos LE Audio próximos |
| `--le-low-latency` / `--le-preset <name>` | Escolher a configuração |

### Opções para desenvolvimento e testes {#cli-dev-options}

Consulte [Compilação](building#emu).

| Opção | Descrição |
|:------|:----------|
| `--hci-tcp <host:port>` | Um controlador virtual via TCP em vez do adaptador WinUSB |
| `--adapter-way <way>` | Linux: como usar o adaptador: `auto` (padrão), `direct` ou `system`. Consulte [Instalação](setup#linux-choose-adapter) |
| `--hci-socket <hciN>` | Linux: usar este adaptador, como `hci0`, pelo driver do sistema, independentemente das outras opções |
| `--test-tone` | 1 kHz à esquerda / 1,5 kHz à direita em vez do áudio capturado |
| `--duration <s>` | Parar após esse número de segundos |
| `--sessions <n>` | Transmitir n vezes seguidas, como Desconectar / Conectar no aplicativo |
| `--restart` | Com `--sessions`: reiniciar o Bluetooth entre as sessões |
| `--listen-idle` | Antes da primeira sessão, iniciar o Bluetooth e aguardar até que os fones se conectem sozinhos ao PC |
| `--restart-on-link` | Reiniciar a sessão assim que a conexão estiver ativa, como acontece ao alterar uma configuração enquanto o dispositivo conecta |
| `--wait-off` | Desligar os fones não encerra a execução |
| `--eq <Hz>:<dB>[:<Q>[:<type>]],...` | Ativa o equalizador com estes pontos; tipo `peak`, `lowshelf`, `highshelf`, `highpass` ou `lowpass` |
| `--hci-capture <file.pklg>` | Captura HCI de toda a execução |
| `--hci-capture-keep <what>` | O que a captura mantém: `audio`, `private` (endereços, nomes, chaves, entradas) ou `all` |

### Executar sem --cli {#without-cli}

- Sem `--cli`, o `kikulink-core.exe` é executado como programa residente e também abre a janela.
- `--background` inicia apenas o ícone na área de notificação. **Iniciar com o Windows** usa essa opção quando **Iniciar na área de notificação** está ativado.
- `--tray` (Linux) inicia apenas o ícone na área de notificação. Se nenhum ícone aparecer em 20 segundos, a janela é aberta. No Linux, **Iniciar na área de notificação** usa `--tray` em vez de `--background`.
- `kikulink-core.exe --quit` pede a um KikuLink em execução que pare a transmissão e feche. O instalador usa esse comando.
- `kikulink-core.exe --resync` reinicia a transmissão de um KikuLink em execução, como faz **Redefinir atraso de áudio**.

## Arquivos de configuração {#settings-files}

- O KikuLink guarda uma entrada por dispositivo no `profiles.json`: o codec do dispositivo, as configurações de cada codec e a ordem de codecs do dispositivo. Nesse arquivo, a entrada se chama "*dispositivo* | *codec*". A janela e o menu da área de notificação mostram apenas o nome do dispositivo.
- O `settings.json` contém as configurações do aplicativo, por exemplo **Evitar canais Wi-Fi** como `"afh"`.
- **Iniciar com o Windows** é o valor `KikuLink` em `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. Os dados desse valor são `"<folder>\kikulink-core.exe"`, seguidos de `--background` quando **Iniciar na área de notificação** está ativado. Para desativar a configuração manualmente, exclua esse valor.
