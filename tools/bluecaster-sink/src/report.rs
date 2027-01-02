//! What the user sees: lines with the time, and the CSV file.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use crate::stats::Snapshot;

/// A line for the user. Nobody may read it: that is no error
pub fn log(line: &str) {
    let time = jiff::ZonedDateTime::now().strftime("%H:%M:%S");
    let _ = writeln!(io::stdout().lock(), "{time} {line}");
}

fn kbps(snapshot: &Snapshot) -> f64 {
    snapshot.interval.bytes as f64 * 8.0 / 1000.0
}

/// The line of one second
pub fn line(s: &Snapshot, rssi: Option<i8>, afh_channels: Option<u32>) -> String {
    let buffer = s.buffer_ms.map_or_else(|| "-".to_string(), |b| format!("{b:.0}"));
    let mut line = format!(
        "{:<7} {:7.1} kbps {:4} pkt/s  lost {}  late {}  jitter {:.1} ms  gap {:.0} ms  buffer {buffer} ms  dropouts {}",
        s.codec,
        kbps(s),
        s.interval.packets,
        s.lost,
        s.late,
        s.jitter_ms,
        s.interval.max_gap_ms,
        s.underruns
    );
    if s.overflows > 0 {
        line += &format!("  skips {}", s.overflows);
    }
    let errors = s.frame_errors + s.decode_errors + s.ts_errors;
    if errors > 0 {
        line += &format!("  errors {errors}");
    }
    if let Some(rssi) = rssi {
        line += &format!("  RSSI {rssi:+} dB vs. golden range");
    }
    if let Some(channels) = afh_channels {
        line += &format!("  AFH {channels} ch");
    }
    line
}

/// The lines at the end of a stream
pub fn summary(s: &Snapshot) -> Vec<String> {
    let mut lines = vec![
        format!("summary of stream {}: {}", s.id, s.config),
        format!(
            "  {} packets, {:.1} s of audio, lost {}, late {}, max gap {:.0} ms, gaps over 40 ms {}, \
             dropouts {} ({:.0} ms), skips {} ({:.0} ms), pauses {} ({:.1} s)",
            s.packets,
            s.audio_ms / 1000.0,
            s.lost,
            s.late,
            s.max_gap_ms,
            s.long_gaps,
            s.underruns,
            s.underrun_ms,
            s.overflows,
            s.overflow_ms,
            s.pauses,
            s.pause_ms / 1000.0
        ),
    ];
    lines.extend(s.issues.iter().map(|(what, count)| format!("  - {what}: {count}")));
    lines
}

const COLUMNS: &str = "time,codec,kbps,packets,lost,late,ts_errors,frame_errors,decode_errors,jitter_ms,max_gap_ms,\
                       buffer_ms,underruns,underrun_ms,overflows,overflow_ms,rssi,long_gaps";

fn row(time: &str, s: &Snapshot, rssi: Option<i8>) -> String {
    let buffer = s.buffer_ms.map(|b| format!("{b:?}")).unwrap_or_default();
    let rssi = rssi.map(|r| r.to_string()).unwrap_or_default();
    format!(
        "{time},{},{:.1},{},{},{},{},{},{},{:?},{:?},{buffer},{},{:?},{},{:?},{rssi},{}",
        s.codec,
        kbps(s),
        s.interval.packets,
        s.lost,
        s.late,
        s.ts_errors,
        s.frame_errors,
        s.decode_errors,
        s.jitter_ms,
        s.interval.max_gap_ms,
        s.underruns,
        s.underrun_ms,
        s.overflows,
        s.overflow_ms,
        s.long_gaps
    )
}

/// A row for every second of a stream, added to what the file has
pub struct CsvFile(File);

impl CsvFile {
    pub fn open(path: &Path) -> io::Result<CsvFile> {
        let mut file = File::options().append(true).create(true).open(path)?;
        if file.metadata()?.len() == 0 {
            writeln!(file, "{COLUMNS}")?;
        }
        Ok(CsvFile(file))
    }

    pub fn write(&mut self, s: &Snapshot, rssi: Option<i8>) -> io::Result<()> {
        let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
        // One write: a reader never sees half a row
        self.0.write_all(format!("{}\n", row(&time, s, rssi)).as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs::{Codec, Configuration};
    use crate::stats::StreamStats;

    #[test]
    fn a_second_and_a_stream_are_told() {
        let configuration = Configuration::new(Codec::Aptx, &[0x4F, 0, 0, 0, 1, 0, 0x22]);
        let mut stats = StreamStats::new(3, configuration, 200, None);
        stats.on_start(1005);
        stats.on_packet(10.0, &[0; 6]);
        let mut s = stats.snapshot(10.0);
        (s.decode_errors, s.decoding) = (0, false);
        s.issues.retain(|what, _| what.contains("multiple"));
        assert_eq!(
            line(&s, Some(-3), Some(40)),
            "aptX        0.0 kbps    1 pkt/s  lost 0  late 0  jitter 0.0 ms  gap 0 ms  buffer 200 ms  dropouts 0  \
             errors 1  RSSI -3 dB vs. golden range  AFH 40 ch"
        );
        assert_eq!(
            summary(&s),
            [
                "summary of stream 3: aptX 44100 Hz, 2 ch",
                "  1 packets, 0.0 s of audio, lost 0, late 0, max gap 0 ms, gaps over 40 ms 0, dropouts 0 (0 ms), \
                 skips 0 (0 ms), pauses 0 (0.0 s)",
                "  - aptX: payload size is not a multiple of 4 bytes: 1",
            ]
        );
        assert_eq!(row("T", &s, None), "T,aptX,0.0,1,0,0,0,1,0,0.0,0.0,200.1,0,0.0,0,0.0,,0");
        assert_eq!(COLUMNS.split(',').count(), row("T", &s, None).split(',').count());
    }
}
