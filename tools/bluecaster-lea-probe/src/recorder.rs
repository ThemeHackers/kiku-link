//! What arrives on one stream: counted, and the start of it in a file that
//! BlueCaster can replay (`--le-replay`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use bluecaster_emu_host::Sdu;

use crate::log::{hex, log, warn};

pub struct Recorder {
    name: String,
    path: PathBuf,
    file: Option<BufWriter<File>>,
    /// How many SDUs the file gets
    keep: u32,
    saved: u32,
    count: u32,
    empty: u32,
    lost: u32,
    /// How many there were of each length
    lengths: BTreeMap<usize, u32>,
    started: Instant,
}

impl Recorder {
    /// Handles are used again: the file's name has the time, too
    pub fn new(folder: &Path, stream: u16, keep: u32) -> Recorder {
        let time = jiff::ZonedDateTime::now().strftime("%H%M%S");
        let path = folder.join(format!("sdus-{time}-{stream:04x}-rx.bin"));
        let file = (keep > 0)
            .then(|| File::create(&path))
            .and_then(|file| file.map_err(|e| warn(&format!("{}: {e}", path.display()))).ok());
        Recorder {
            name: format!("CIS 0x{stream:04X} rx"),
            path,
            file: file.map(BufWriter::new),
            keep,
            saved: 0,
            count: 0,
            empty: 0,
            lost: 0,
            lengths: BTreeMap::new(),
            started: Instant::now(),
        }
    }

    pub fn add(&mut self, sdu: &Sdu) {
        self.count += 1;
        // Lost, or with errors
        self.lost += u32::from(sdu.status != 0);
        self.empty += u32::from(sdu.status == 0 && sdu.data.is_empty());
        *self.lengths.entry(sdu.data.len()).or_default() += 1;
        if let Some(file) = &mut self.file {
            let head = [&(sdu.data.len() as u16).to_le_bytes()[..], &sdu.time_stamp.unwrap_or(0).to_le_bytes()];
            let record = [&head.concat(), &sdu.data[..]].concat();
            match file.write_all(&record) {
                Ok(()) => self.saved += 1,
                Err(e) => {
                    warn(&format!("{}: {e}", self.path.display()));
                    self.file = None;
                }
            }
            if self.saved == self.keep {
                self.close();
            }
        }
        if self.count == 1 {
            let start = hex(&sdu.data[..sdu.data.len().min(64)]);
            log(&format!("{}: first SDU, {} bytes, status {}: {start}", self.name, sdu.data.len(), sdu.status));
        }
    }

    /// The file gets no more
    pub fn close(&mut self) {
        let Some(mut file) = self.file.take() else { return };
        match file.flush() {
            Ok(()) => log(&format!("{}: first {} SDUs saved to {}", self.name, self.saved, self.path.display())),
            Err(e) => warn(&format!("{}: {e}", self.path.display())),
        }
    }

    pub fn summary(&self) -> String {
        const SHOWN: usize = 6;
        let seconds = self.started.elapsed().as_secs_f64().max(1e-6);
        let mut lengths: Vec<_> = self.lengths.iter().collect();
        lengths.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
        let lengths: Vec<_> = lengths.iter().take(SHOWN).map(|(length, n)| format!("{length} B x{n}")).collect();
        let lengths = if lengths.is_empty() { "-".into() } else { lengths.join(", ") };
        format!(
            "{}: {} SDUs in {seconds:.1} s ({:.1}/s), {} empty, {} lost; sizes {lengths}",
            self.name,
            self.count,
            f64::from(self.count) / seconds,
            self.empty,
            self.lost
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sdus_are_kept() {
        let folder = std::env::temp_dir().join(format!("bluecaster-lea-probe-sdus-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut recorder = Recorder::new(&folder, 0x60, 3);
        let sdu = |time_stamp, status, data: &[u8]| Sdu {
            stream: 0x60,
            sequence: 0,
            time_stamp,
            status,
            data: data.to_vec(),
        };
        for sdu in [sdu(Some(258), 0, &[7, 8]), sdu(None, 2, &[]), sdu(None, 0, &[]), sdu(None, 0, &[9, 9])] {
            recorder.add(&sdu);
        }
        let summary = recorder.summary();
        assert!(summary.starts_with("CIS 0x0060 rx: 4 SDUs in 0.0 s"), "{summary}");
        assert!(summary.ends_with("1 empty, 1 lost; sizes 0 B x2, 2 B x2"), "{summary}");
        let saved = std::fs::read(&recorder.path).unwrap();
        assert_eq!(saved, [&[2, 0, 2, 1, 0, 0, 7, 8][..], &[0; 12]].concat());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn nothing_is_kept_if_not_wanted() {
        let mut recorder = Recorder::new(Path::new("no such folder"), 1, 0);
        recorder.add(&Sdu { stream: 1, sequence: 0, time_stamp: None, status: 0, data: vec![1] });
        assert!(recorder.file.is_none() && !recorder.path.exists());
    }
}
