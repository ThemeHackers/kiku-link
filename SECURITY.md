# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it privately
instead:

1. Open the [Security tab](https://github.com/SeiyaFunaokaJP/BlueCaster/security)
   of this repository.
2. Select **Report a vulnerability** and fill in the form.

Only the maintainers can see your report. We'll reply there, and we'll agree
with you on when to make the problem public.

A useful report includes:

- the BlueCaster version (shown on the **About** screen) and your Windows version
- what an attacker can do, and what access they need (for example, a local
  account or a Bluetooth device in range)
- steps to reproduce, or a proof of concept

## What to report

Examples of what we want to hear about:

- a way for another program or user on the PC to control the BlueCaster
  service, which runs with administrator rights
- a Bluetooth device in range that can crash BlueCaster or run code through it
- a way to make the updater install something we did not sign
- a problem in the installer, or in the drivers it sets up

An antivirus warning about the installer is not a vulnerability. Please
report it in [issue #239](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/239).

## Supported versions

Fixes ship in the next release. Before you report, please check that the
problem still happens in the latest stable release (or the latest
pre-release, if you use those).
