# Experimental Blood PCM converter

The optional `blood-pcm` feature of `bluecaster-core-exe` accelerates conversion of interleaved float audio to signed 32-bit PCM. LDAC uses that format for its 24-bit path. The DLL processes eight samples at a time, then handles the tail with the original double-precision scaling. It runs once per eligible block, before encoding. The Bluetooth stack, encoder, bitrate policy and capture remain unchanged.

## Build and test

Use Windows x64 with an x86-64-v3 processor, PowerShell 7, Rust from the repository toolchain, Blood 0.0.28, Clang and lld-link. Use the x64 Visual Studio developer shell with the Windows SDK for standard Windows builds. Run from the repository root.

```powershell
pwsh ./tools/blood-pcm.ps1
pwsh ./tools/blood-pcm.ps1 -BuildCore
```

The first command builds the DLL and a standalone verifier. It requires no adapter or Bluetooth dependencies. It compares output against the Rust conversion, including non-finite inputs, integer boundaries, incomplete frames, concurrent callers, unaligned data, partial writes and a missing DLL. Then it measures both conversion paths with the default Rust target and with the same x86-64-v3 target as Blood. Each number is the median of 11 batches in nanoseconds per block. A 960-sample block is 10 ms of stereo at 48 kHz. This measures conversion alone. Use stream diagnostics to assess dropouts.

The second command also builds the core with the repository's submodules. It puts `bluecaster-core.exe` and `bluecaster-pcm-v1.dll` together under `target/blood-pcm/release`. The normal installer and default builds are unchanged. Only use a DLL built from trusted source. The startup sample check tests compatibility and cannot authenticate a DLL.

## Activation and fallback

The interactive Windows core and CLI load the versioned DLL from their own executable directory during startup. Check the log for `PCM: Blood SIMD enabled` or `PCM: using Rust conversion`. Service and headless modes skip loading. To run the same binary with Rust alone, close it and move the DLL out of its directory before restarting it.

Unsupported CPUs, missing exports and failed startup checks leave Rust active. Blocks under 128 samples, inputs needing channel conversion, misaligned raw input and insufficient spare capacity take the Rust path. If the DLL reports failure, the pipeline discards the partial output, converts the entire block in Rust and stops using the DLL for the rest of the process. The DLL runs in-process, so a native crash cannot be recovered this way.
