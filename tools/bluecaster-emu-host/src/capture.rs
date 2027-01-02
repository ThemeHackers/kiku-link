//! Writes the HCI traffic in the PacketLogger format (`.pklg`): 4 bytes
//! length, 8 bytes time, 1 byte type, then the packet, all numbers with the
//! highest byte first. A thread of its own writes the file: a busy disk must
//! not hold up the device, which has to answer and to send in time.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::hci::h4;

/// The times of the records: the wall clock's when the capture began, and from
/// then on the monotonic clock's. The system may set the wall clock while the
/// capture runs, by seconds and again and again, and the pace of a stream is
/// taken from these times.
struct Clock {
    /// Since 1970
    wall: Duration,
    began: Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock { wall: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default(), began: Instant::now() }
    }

    fn at(&self, now: Instant) -> Duration {
        self.wall + now.saturating_duration_since(self.began)
    }
}

/// The file is complete once this is dropped
pub struct Capture {
    clock: Clock,
    records: Option<Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    /// LE links that come up before anything is written
    links_to_skip: u32,
}

impl Capture {
    pub fn create(path: &Path) -> io::Result<Capture> {
        File::create(path).map(Capture::to)
    }

    fn to(mut file: impl Write + Send + 'static) -> Capture {
        let (records, waiting) = channel::<Vec<u8>>();
        let writer = std::thread::spawn(move || {
            for record in waiting {
                if file.write_all(&record).is_err() {
                    break; // a full disk must not end the test it is only a record of
                }
            }
        });
        Capture { clock: Clock::start(), records: Some(records), writer: Some(writer), links_to_skip: 0 }
    }

    /// Leaves out what comes before the LE link after `links` others
    pub fn after_links(mut self, links: u32) -> Capture {
        self.links_to_skip = links + u32::from(links > 0);
        self
    }

    /// One packet, H4 type first, with the time of this call
    pub fn write(&mut self, packet: &[u8], from_controller: bool) {
        if self.links_to_skip > 0 {
            use crate::hci::{event::LE_META, le_event::*};
            let up =
                matches!(packet, [h4::EVENT, LE_META, _, CONNECTION_COMPLETE | ENHANCED_CONNECTION_COMPLETE, 0, ..]);
            self.links_to_skip -= u32::from(up);
            if self.links_to_skip > 0 {
                return;
            }
        }
        let Some((&kind, packet)) = packet.split_first() else { return };
        let kind = match (kind, from_controller) {
            (h4::COMMAND, _) => 0,
            (h4::EVENT, _) => 1,
            (h4::ACL, false) => 2,
            (h4::ACL, true) => 3,
            (h4::SCO, false) => 8,
            (h4::SCO, true) => 9,
            (h4::ISO, false) => 0x0C,
            (h4::ISO, true) => 0x0D,
            _ => return,
        };
        let now = self.clock.at(Instant::now());
        let length = (packet.len() as u32 + 9).to_be_bytes();
        let seconds = (now.as_secs() as u32).to_be_bytes();
        // One write: a reader never sees half a record
        let record = [&length, &seconds, &now.subsec_micros().to_be_bytes(), &[kind][..], packet].concat();
        if let Some(records) = &self.records {
            let _ = records.send(record);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.records = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Takes 50 ms for each record
    struct Slow(Arc<Mutex<Vec<u8>>>);

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(50));
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_wall_clock_only_says_when_a_capture_began() {
        let began = Instant::now();
        // The wall clock may be anywhere by the time of a record
        let clock = Clock { wall: Duration::from_secs(1_000), began };
        assert_eq!(clock.at(began), Duration::from_secs(1_000));
        assert_eq!(clock.at(began + Duration::from_micros(10_007)), Duration::from_micros(1_000_010_007));
        let started = Clock::start();
        let off = started.wall.abs_diff(SystemTime::now().duration_since(UNIX_EPOCH).unwrap());
        assert!(off < Duration::from_secs(60), "{off:?}");
    }

    #[test]
    fn a_slow_disk_holds_nothing_up_and_loses_nothing() {
        let file = Arc::new(Mutex::new(Vec::new()));
        let mut capture = Capture::to(Slow(file.clone()));
        let began = Instant::now();
        (0..10).for_each(|i| capture.write(&[h4::EVENT, i], true));
        assert!(began.elapsed() < Duration::from_millis(250), "{:?}", began.elapsed());
        drop(capture);
        let file = file.lock().unwrap();
        let packets: Vec<u8> = file.chunks(14).map(|record| record[13]).collect();
        assert_eq!(packets, (0..10).collect::<Vec<u8>>());
    }
}
