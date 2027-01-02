//! What the broker did with each packet, one JSON line per packet that came
//! in, for the emulator tests (docs/debug-peer.md). Never on with a real
//! adapter: only debug builds can start one, on an emulated controller.
//!
//! A line has opcodes, event codes, handles, statuses and lengths. Never add
//! an address, a key or the contents of a packet.

use std::fmt::Write as _;
#[cfg(debug_assertions)]
use std::io::Write;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Instant;

use super::broker::{LINK_COMMANDS, u16_at};

/// The file, written on a thread of its own. The broker is locked while it
/// adds a line, and a disk can hold up a single write for hundreds of
/// milliseconds: every packet of both sides would wait. Dropped, the file is
/// written to its end.
struct Lines {
    queue: Option<Sender<String>>,
    thread: Option<JoinHandle<()>>,
}

impl Lines {
    #[cfg(debug_assertions)]
    fn start(mut file: impl Write + Send + 'static) -> std::io::Result<Self> {
        let (queue, lines) = std::sync::mpsc::channel::<String>();
        let thread = std::thread::Builder::new().name("broker-trace".into()).spawn(move || {
            for line in lines {
                let _ = file.write_all(line.as_bytes());
            }
        })?;
        Ok(Self { queue: Some(queue), thread: Some(thread) })
    }

    /// Never waits for the disk
    fn add(&self, line: String) {
        if let Some(queue) = &self.queue {
            let _ = queue.send(line);
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.queue = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Off by default: every call returns at once then
#[derive(Default)]
pub(crate) struct Trace {
    to: Option<(Lines, Instant)>,
    /// The line being written; empty between two packets
    line: String,
    outputs: usize,
    /// The line is about a packet that came in
    packet: bool,
    /// What the broker decided by itself
    decisions: Vec<&'static str>,
}

impl Trace {
    #[cfg(debug_assertions)]
    pub(crate) fn to_file(path: &std::path::Path) -> std::io::Result<Self> {
        Self::to_writer(std::fs::File::create(path)?)
    }

    #[cfg(debug_assertions)]
    fn to_writer(file: impl Write + Send + 'static) -> std::io::Result<Self> {
        Ok(Self { to: Some((Lines::start(file)?, Instant::now())), ..Self::default() })
    }

    /// `from` sent `packet` (none: the broker acts by itself)
    pub(crate) fn begin(&mut self, from: &str, packet: Option<&[u8]>) {
        let Some((_, started)) = &self.to else { return };
        self.line.clear();
        self.outputs = 0;
        self.packet = packet.is_some();
        self.decisions.clear();
        let _ = write!(self.line, "{{\"ms\":{},\"from\":\"{from}\"", started.elapsed().as_millis());
        if let Some(p) = packet {
            self.line.push(',');
            describe(&mut self.line, p);
        }
        self.line.push_str(",\"out\":[");
    }

    /// ...and because of it, `packet` goes to `to`
    pub(crate) fn out(&mut self, to: &str, packet: &[u8]) {
        if self.to.is_none() || self.line.is_empty() {
            return;
        }
        if self.outputs > 0 {
            self.line.push(',');
        }
        self.outputs += 1;
        let _ = write!(self.line, "{{\"to\":\"{to}\",");
        describe(&mut self.line, packet);
        self.line.push('}');
    }

    /// The broker decided this by itself
    pub(crate) fn decided(&mut self, what: &'static str) {
        if self.to.is_some() {
            self.decisions.push(what);
        }
    }

    /// `answered`: the virtual controller got the packet, and answered it
    /// or not. What the broker does by itself is written only when it sent
    /// something: it looks once a second.
    pub(crate) fn end(&mut self, answered: Option<bool>) {
        let Some((lines, _)) = &self.to else { return };
        if self.outputs == 0 && !self.packet && self.decisions.is_empty() {
            self.line.clear();
            return;
        }
        self.line.push(']');
        if !self.decisions.is_empty() {
            let _ = write!(self.line, ",\"decisions\":{:?}", self.decisions);
        }
        if let Some(answered) = answered {
            let _ =
                write!(self.line, ",\"virtual_controller\":\"{}\"", if answered { "answered" } else { "no answer" });
        }
        self.line.push_str("}\n");
        lines.add(std::mem::take(&mut self.line));
    }
}

/// The JSON fields that describe an H4 packet, without its contents
fn describe(line: &mut String, p: &[u8]) {
    let mut handle = None;
    let kind = match p.first() {
        Some(1) => "command",
        Some(2) => "acl",
        Some(3) => "sco",
        Some(4) => "event",
        Some(5) => "iso",
        _ => "other",
    };
    let _ = write!(line, "\"kind\":\"{kind}\",\"length\":{}", p.len());
    match p.first() {
        Some(1) => {
            let op = u16_at(p, 1);
            let _ = write!(line, ",\"opcode\":\"0x{op:04x}\"");
            if LINK_COMMANDS.contains(&op) || op == 0x0428 {
                handle = Some(4);
            }
        }
        Some(2 | 3 | 5) => handle = Some(1),
        Some(4) if p.len() > 3 => {
            let _ = write!(line, ",\"event\":\"0x{:02x}\"", p[1]);
            let mut status = None;
            match p[1] {
                0x0E if p.len() >= 6 => {
                    let _ = write!(line, ",\"opcode\":\"0x{:04x}\"", u16_at(p, 4));
                    status = p.get(6);
                }
                0x0F if p.len() >= 7 => {
                    let _ = write!(line, ",\"opcode\":\"0x{:04x}\"", u16_at(p, 5));
                    status = p.get(3);
                }
                0x03 | 0x05 | 0x06 | 0x08 | 0x0B | 0x0C | 0x0D | 0x14 | 0x1C | 0x1D | 0x23 | 0x2C | 0x2D | 0x30
                | 0x59 => {
                    (status, handle) = (p.get(3), Some(4));
                }
                0x01 | 0x07 | 0x12 | 0x36 => status = p.get(3),
                0x13 => {
                    handle = Some(4);
                    let items = p.get(4..).unwrap_or_default().as_chunks::<4>().0;
                    let _ = write!(line, ",\"completed\":[");
                    for (i, c) in items.iter().enumerate() {
                        let _ = write!(
                            line,
                            "{}[{},{}]",
                            if i > 0 { "," } else { "" },
                            u16_at(c, 0) & 0x0FFF,
                            u16_at(c, 2)
                        );
                    }
                    line.push(']');
                }
                0x3E => {
                    let _ = write!(line, ",\"subevent\":\"0x{:02x}\"", p[3]);
                    match p[3] {
                        1 | 3 | 4 | 10 | 12 => (status, handle) = (p.get(4), Some(5)),
                        5..=7 => handle = Some(4),
                        _ => {}
                    }
                }
                _ => {}
            }
            if let Some(status) = status {
                let _ = write!(line, ",\"status\":\"0x{status:02x}\"");
            }
        }
        _ => {}
    }
    if let Some(at) = handle.filter(|&at| p.len() >= at + 2) {
        let _ = write!(line, ",\"handle\":{}", u16_at(p, at) & 0x0FFF);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn described(p: &[u8]) -> String {
        let mut line = String::new();
        describe(&mut line, p);
        line
    }

    #[test]
    fn a_packet_is_described_without_its_contents() {
        // LE Create Connection has an address: only the opcode is written
        let mut create = vec![1, 0x0D, 0x20, 25];
        create.extend_from_slice(&[0xAA; 25]);
        assert_eq!(described(&create), "\"kind\":\"command\",\"length\":29,\"opcode\":\"0x200d\"");
        // LE Enable Encryption has a key: the opcode and the handle
        let mut encrypt = vec![1, 0x19, 0x20, 28, 0x41, 0];
        encrypt.extend_from_slice(&[0xBB; 26]);
        assert_eq!(described(&encrypt), "\"kind\":\"command\",\"length\":32,\"opcode\":\"0x2019\",\"handle\":65");
        assert_eq!(described(&[2, 0x41, 0x20, 2, 0, 9, 9]), "\"kind\":\"acl\",\"length\":7,\"handle\":65");
        // Synchronous Connection Complete has an address too
        let mut voice = vec![4, 0x2C, 17, 0, 0x43, 0];
        voice.resize(20, 0xAA);
        assert_eq!(
            described(&voice),
            "\"kind\":\"event\",\"length\":20,\"event\":\"0x2c\",\"status\":\"0x00\",\"handle\":67"
        );
        assert_eq!(
            described(&[4, 0x0F, 4, 0x0C, 1, 0x05, 0x04]),
            "\"kind\":\"event\",\"length\":7,\"event\":\"0x0f\",\"opcode\":\"0x0405\",\"status\":\"0x0c\""
        );
        for cut in 0..8 {
            described(&[4, 0x3E, 10, 1, 0, 0x41, 0, 1][..cut]);
        }
    }

    #[test]
    fn a_line_has_what_came_in_and_where_it_went() {
        let path = std::env::temp_dir().join(format!("bc-broker-trace-{}.jsonl", std::process::id()));
        let mut t = Trace::to_file(&path).unwrap();
        t.begin("windows", Some(&[1, 0x05, 0x04, 0]));
        t.out("windows", &[4, 0x0F, 4, 0x0C, 1, 0x05, 0x04]);
        t.end(None);
        // Outside a packet nothing is written
        t.out("windows", &[4, 0x0F, 4, 0x0C, 1, 0x05, 0x04]);
        t.begin("windows", Some(&[1, 0x01, 0x10, 0]));
        t.end(Some(false));
        // The broker looked, and had nothing to do
        t.begin("broker", None);
        t.end(None);
        drop(t);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"out\":[{\"to\":\"windows\",\"kind\":\"event\""));
        assert!(lines[1].ends_with("\"out\":[],\"virtual_controller\":\"no answer\"}"));
    }

    /// A disk whose first write waits until it is let go
    struct Stuck {
        go: std::sync::mpsc::Receiver<()>,
        file: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }

    impl Write for Stuck {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            // Let go for good once the sender is dropped
            let _ = self.go.recv();
            self.file.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The test would hang if a packet waited for the disk
    #[test]
    fn a_stuck_disk_holds_up_no_packet() {
        let (let_go, go) = std::sync::mpsc::channel();
        let file = std::sync::Arc::<std::sync::Mutex<Vec<u8>>>::default();
        let mut t = Trace::to_writer(Stuck { go, file: file.clone() }).unwrap();
        for _ in 0..100 {
            t.begin("windows", Some(&[1, 3, 0x0C, 0]));
            t.end(None);
        }
        assert!(file.lock().unwrap().is_empty());
        drop(let_go);
        drop(t);
        assert_eq!(file.lock().unwrap().iter().filter(|&&b| b == b'\n').count(), 100);
    }

    #[test]
    fn off_unless_started() {
        let mut t = Trace::default();
        t.begin("windows", Some(&[1, 3, 0x0C, 0]));
        t.out("controller", &[1, 3, 0x0C, 0]);
        t.end(None);
        assert!(t.line.is_empty());
    }
}
