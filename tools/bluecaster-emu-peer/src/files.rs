//! Object Push: receiving files, and sending one.

use std::time::{Duration, Instant};

use bluecaster_emu_host::sdp::{rfcomm_channel, uuid};
use bluecaster_emu_host::{Failure, Reply, StreamId};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::arguments::{Arguments, parse_base64};
use crate::commands::{Commands, Outcome};
use crate::inbox::{Inbox, checksum, inside, rounded};
use crate::obex::{Answers, Connection, DEFAULT_MAX_PACKET, MIN_PACKET, ObexClient};
use crate::record::Direction;

const DEFAULT_MAX_SIZE: usize = 64 << 20;
const STEP: Duration = Duration::from_secs(20);
const CLOSING: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(30);

fn max_packet(a: &mut Arguments) -> Result<usize, String> {
    let size = a.count("max_packet")?.unwrap_or(DEFAULT_MAX_PACKET);
    let good = (MIN_PACKET..=0xFFFF).contains(&size);
    if good { Ok(size) } else { Err(format!("max_packet must be from {MIN_PACKET} to 65535")) }
}

/// Bytes that look random and are the same every time for a size
fn made_up(size: usize) -> Vec<u8> {
    let mut state = size as u64 ^ 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        // SplitMix64
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (state ^ state >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ z >> 31).to_le_bytes()
    };
    let mut bytes: Vec<u8> = (0..size.div_ceil(8)).flat_map(|_| next()).collect();
    bytes.truncate(size);
    bytes
}

/// A file to send
struct Parcel {
    name: String,
    data: Vec<u8>,
    kind: Option<String>,
    abort_after: Option<usize>,
    max_packet: usize,
}

/// How far a transfer came
#[derive(Default)]
struct Progress {
    packet_size: Option<usize>,
    requests: Option<usize>,
}

struct Stream<'a> {
    commands: &'a Commands,
    stream: StreamId,
}

impl Connection for Stream<'_> {
    fn ask(&mut self, request: Vec<u8>, max_packet: usize) -> Result<Vec<u8>, String> {
        let runtime = &self.commands.runtime;
        runtime.with(|_, host| host.write(self.stream, &request));
        let answer = runtime.wait_until(ANSWER, |peer, _| match peer.answers.get_mut(&self.stream) {
            Some(answers) => answers.next(max_packet),
            None => Some(Err("the connection closed".into())),
        });
        answer.unwrap_or_else(|| Err(format!("no answer in {} s", ANSWER.as_secs())))
    }
}

impl Commands {
    pub fn serve(&self, mut a: Arguments) -> Outcome {
        let folder = a.text("dir")?.unwrap_or_else(|| "received".into());
        let max_size = a.count("max_size")?.unwrap_or(DEFAULT_MAX_SIZE);
        let max_packet = max_packet(&mut a)?;
        a.end()?;
        let folder = self.inside(&folder)?;
        let inbox = Inbox::new(folder, max_size as u64).map_err(|e| e.to_string())?;
        Ok(self.runtime.with(|peer, host| {
            peer.stop_serving(host);
            let mut result = peer.start_serving(host, inbox, max_packet).json();
            result["address"] = host.address().to_string().into();
            result
        }))
    }

    pub fn stop_serve(&self, a: Arguments) -> Outcome {
        a.end()?;
        self.runtime.with(|peer, host| peer.stop_serving(host));
        Ok(json!({}))
    }

    pub fn received_files(&self, a: Arguments) -> Outcome {
        a.end()?;
        let files = self.runtime.with(|peer, _| peer.inbox.as_ref().map(|i| i.files.clone()));
        Ok(json!({"files": files.unwrap_or_default()}))
    }

    fn inside(&self, path: &str) -> Result<std::path::PathBuf, String> {
        inside(&self.files, path).ok_or_else(|| "the path is outside the --files directory".into())
    }

    fn parcel(&self, a: &mut Arguments) -> Result<Parcel, String> {
        let (path, text) = (a.text("path")?, a.text("text")?);
        let (base64, size) = (a.text("base64")?, a.count("size")?);
        let file_name = path.as_deref().and_then(|p| std::path::Path::new(p).file_name());
        let default = file_name.map_or("debug-peer.bin".into(), |n| n.to_string_lossy().into_owned());
        let data = match (path, text, base64, size) {
            (Some(path), None, None, None) => std::fs::read(self.inside(&path)?).map_err(|e| format!("{path}: {e}"))?,
            (None, Some(text), None, None) => text.into_bytes(),
            (None, None, Some(base64), None) => parse_base64(&base64)?,
            (None, None, None, Some(size)) if size <= DEFAULT_MAX_SIZE => made_up(size),
            (None, None, None, Some(_)) => return Err(format!("size must be from 0 to {DEFAULT_MAX_SIZE}")),
            _ => return Err("give one of path, text, base64 and size".into()),
        };
        let kind = a.text("type")?;
        if kind.as_ref().is_some_and(|k| !k.is_ascii()) {
            return Err("type must be a MIME type".into());
        }
        Ok(Parcel {
            name: a.text("name")?.filter(|n| !n.is_empty()).unwrap_or(default),
            data,
            kind,
            abort_after: a.count("abort_after")?,
            max_packet: max_packet(a)?,
        })
    }

    pub fn push(&self, mut a: Arguments) -> Outcome {
        let parcel = self.parcel(&mut a)?;
        let address = a.text("address")?;
        let encrypt = a.flag("encrypt")?.unwrap_or(true);
        let channel = a.count("channel")?;
        let channel = channel.map(|c| u8::try_from(c).ok().filter(|c| (1..=30).contains(c)));
        let channel = channel.map(|c| c.ok_or("channel must be from 1 to 30")).transpose()?;
        let timeout = a.seconds("connect_timeout")?.unwrap_or(STEP);
        a.end()?;
        let mut hash = Sha256::new();
        hash.update(&parcel.data);
        let mut about = json!({"name": parcel.name, "size": parcel.data.len(), "sha256": checksum(hash)});

        let (link, new) = self.connect_classic(address.as_deref(), timeout)?;
        if let Some(link) = self.runtime.with(|_, host| host.link(link)) {
            about["address"] = link.address.to_string().into();
        }
        let started = Instant::now();
        let mut progress = Progress::default();
        let mut result = self.transfer(link, &parcel, encrypt, channel, &mut progress);
        if result.is_err() && self.runtime.with(|_, host| host.link(link)).is_none() {
            result = Err("the link went down".into());
        }
        let _ = self.runtime.ask(CLOSING, |host| host.close_rfcomm(link));
        if new {
            let _ = self.runtime.ask(CLOSING, |host| host.close_link(link));
        }
        if let Some(size) = progress.packet_size {
            about["packet_size"] = size.into();
        }
        if let Some(requests) = progress.requests {
            about["requests"] = requests.into();
        }
        let kind = if let Err(error) = &result {
            about["error"] = error.as_str().into();
            "file_not_sent"
        } else {
            about["seconds"] = rounded(started.elapsed().as_secs_f64()).into();
            about["aborted"] = parcel.abort_after.is_some().into();
            "file_sent"
        };
        self.runtime.with(|peer, _| peer.record.event(Direction::Sent, kind, about.clone()));
        result.map(|()| about)
    }

    fn transfer(
        &self,
        link: u16,
        parcel: &Parcel,
        encrypt: bool,
        channel: Option<u8>,
        progress: &mut Progress,
    ) -> Result<(), String> {
        let told = |e: Failure| e.to_string();
        if encrypt {
            self.secure(link).map_err(told)?;
        }
        let channel = match channel {
            Some(channel) => channel,
            None => match self.runtime.ask(STEP, |host| host.find_services(link, uuid::OBJECT_PUSH)).map_err(told)? {
                Reply::Records(records) => records.iter().find_map(rfcomm_channel),
                _ => None,
            }
            .ok_or("the other device does not take files (no Object Push service)")?,
        };
        let Reply::Stream(stream) = self.runtime.ask(STEP, |host| host.open_stream(link, channel)).map_err(told)?
        else {
            return Err("no stream was opened".into());
        };
        self.runtime.with(|peer, _| peer.answers.insert(stream, Answers::default()));
        let mut client = ObexClient::new(Stream { commands: self, stream }, parcel.max_packet);
        let result = (|| {
            progress.packet_size = Some(client.connect()?);
            let kind = parcel.kind.as_deref();
            progress.requests = Some(client.put(&parcel.name, &parcel.data, kind, parcel.abort_after)?);
            // The file is there, whatever becomes of the rest
            let _ = client.disconnect();
            Ok(())
        })();
        let _ = self.runtime.ask(CLOSING, |host| host.close_stream(stream));
        self.runtime.with(|peer, _| peer.answers.remove(&stream));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_up_data_is_the_same_every_time() {
        assert_eq!(made_up(1001), made_up(1001));
        assert_eq!(made_up(1001).len(), 1001);
        assert_eq!(made_up(0), Vec::<u8>::new());
        assert_ne!(made_up(16)[..8], made_up(16)[8..]);
    }
}
