# Comparing LDAC adaptive bitrate modes

The default mode samples the queue every 100 ms. A queue can fill up and lose packets between two samples. Set `BLUECASTER_LDAC_ABR_WINDOW=1` in the core process to try an alternative. It only applies to LDAC with adaptive bitrate enabled. It leaves fixed 990 kbps and the existing slow-link protection unchanged.

During each 100 ms interval, the experiment remembers the largest backlog seen before an encoding round while the oldest queued packet had waited at least 50 ms. If the send queue dropped at least two packets, LDAC receives the larger of that backlog and the current depth. A capture discontinuity, dropped capture frames, a gap of at least 50 ms between rounds or a new stream cancels the extra signal. The normal depth sample still applies. Controller flush counts arrive too infrequently to assign them to one interval.

## Reproduce the comparison

Run the tests with LDAC explicitly enabled from the repository root.

```powershell
cargo test --locked -p pipeline --features codec/ldac --lib abr_window
cargo test --locked -p pipeline --features codec/ldac --test a2dp_no_alloc ldac_fixed
```

The tests replay queue losses and processing delays, check the resulting bitrate with libldac at 48 kHz and count Rust allocations during encoding and packetization. Native allocations require a separate profiler.

For listening tests, use the same source, adapter, headphone position, sample rate and workload for each run. Start the interactive core from a fresh PowerShell session for the baseline. Exit that core, set `$env:BLUECASTER_LDAC_ABR_WINDOW = '1'` and launch it again from that shell. A running service does not inherit this setting. Check for `LDAC: tracking delayed queue losses for ABR` in the log. Close the shell to discard the setting.

Compare idle and CPU-heavy playback separately. Record audible interruptions per minute, queue losses, capture discontinuities, controller flushes, queue wait time, CPU use and time at 990 kbps. Repeat with fixed 990 kbps as a control. The thresholds are experimental and require measurements on real links.
