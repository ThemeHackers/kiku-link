---
title: Clean-room policy (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Clean-room policy

BlueCaster is licensed under Apache-2.0 / MIT. Sometimes the only description of what a
chip expects is someone else's work: GPL-licensed source, source under another
licence BlueCaster cannot take code from, or a vendor's driver that exists
only as a binary. This page sets the rules for learning from such sources
without letting anything from them into BlueCaster.

In short: code is never copied, and facts may be used.

## What may be learned

Only observable facts about the hardware or the wire:

- which interface or endpoint carries what
- command codes, register addresses, offsets, sizes and other values
- identifiers and file names
- the order of steps the hardware needs
- what the chip answers

For each fact:

1. Write it down in our own words.
2. Note its source.
3. Mark it as one of: a fact, a design choice of that source, or our own hypothesis.

## What may never be taken

- code, in any language, including a translation
- code obtained by decompiling or disassembling a vendor's binary, including a
  rewrite of it in another language
- structure: function layout, state machines, names, the split into files
- comments or other text, pasted or paraphrased line by line

Facts read out of a decompiled or disassembled binary are still facts. They go
through a fact sheet like any other.

## Fact sheets stay outside the repository

- Fact sheets are kept privately, outside this repository, and are never committed.
- Nothing in the repository describes or cites such a source. This covers code,
  comments, documentation, commit messages, pull requests and release notes.
- The code is written from the fact sheet, never from the source. Whoever
  writes the code has not read the source.

## Vendor values

Vendor-specific values may appear in the code: command codes, register
addresses, magic values, identifiers and file names. A value is a fact, not
code.

The values still come from a fact sheet, and the code around them is our own
design.

## Undocumented commands

This rule is about safety, not licences: a wrong register write can leave an
adapter unusable until it is unplugged or the PC restarts.

- An undocumented command or register write stays in its own module. That module is:
  - **limited to its vendor**: it runs only for the chips it was written for
  - **reversible**: unplugging the adapter or restarting undoes what it did
- A command that is still an experiment is **opt-in**. The tester enters its
  values under Adapters > Developer, and the command is off while the field is
  empty. Once the command is known to work, its values may move into the code.
- Logs carry only results and counts, never addresses, keys or device paths.

Headphone control messages follow the same rule. They are the messages the
headphones' own app sends, such as a request for the battery level or a change
to noise control. The feature:

- lives in its own module
- works only with that vendor's headphones
- can be turned off

## Recording it

Whoever works from a fact sheet says so in the pull request. The pull request
names the topic but not the source, so that reviewers know the change was
written under these rules.
