---
title: Funciona com
layout: default
parent: Início
nav_order: 2.6
---

# Funciona com
{: .no_toc }

Aplicativos de terceiros que funcionam com o KikuLink, segundo relatos dos usuários ou dos autores dos aplicativos.

{: .warning }
Essas ferramentas **não fazem parte do KikuLink**. O projeto KikuLink não desenvolve, não testa nem oferece suporte a elas, e não assume nenhuma responsabilidade por elas. Relate os problemas ao projeto da própria ferramenta.

## Conteúdo
{: .no_toc .text-delta }

1. TOC
{:toc}

## Aplicativos e ferramentas {#apps-and-tools}

| Ferramenta | O que faz com o KikuLink | Requisitos | Licença | Relatado por |
|:--|:--|:--|:--|:--|
| [EncoDeck](https://github.com/TIANLI0/EncoDeck) | Controle de fones de ouvido para OPPO, Sony, HUAWEI, Xiaomi e outros ([detalhes](#encodeck)) | EncoDeck 1.11.0 ou posterior | GPL-3.0 | O autor do EncoDeck, [#194](https://github.com/ThemeHackers/kiku-link/issues/194) |

### EncoDeck {#encodeck}

- Mostra a bateria e ajusta o controle de ruído, o equalizador e os gestos pela conexão Bluetooth do KikuLink.
- Mostra o estado da transmissão e o codec, inicia e para perfis, ajusta o volume e ajuda a atribuir o WinUSB.
- Até agora, as configurações dos fones só foram testadas no emulador.

## Adicionar uma ferramenta {#adding-a-tool}

Conhece uma ferramenta que funciona com o KikuLink? Conte para nós em uma [issue](https://github.com/ThemeHackers/kiku-link/issues) com o nome, o link, a licença, o que a ferramenta faz e as versões que você testou. Constar nesta lista não significa que a recomendamos.

## Para autores de ferramentas {#for-tool-authors}

As ferramentas se comunicam com o núcleo pelo mesmo pipe nomeado que a janela do KikuLink usa. A página [Integração (IPC)](integration) descreve o protocolo, os métodos para ferramentas, a passagem direta de RFCOMM e as regras de compatibilidade. O protocolo ainda pode mudar entre versões.
