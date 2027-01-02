//! The apps that play, from what PipeWire says of their streams and of the
//! programs behind them. One entry per program, as in Windows' volume mixer:
//! a browser's streams move together. No PipeWire types, so the tests run on
//! every system.

use std::collections::{BTreeMap, HashMap};

use crate::volumes::{Held, Level, Write};
use crate::{MixerApp, SYSTEM_SOUNDS};

/// Who a node or a client says it is
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct App {
    /// application.process.binary
    pub binary: Option<String>,
    /// application.name
    pub name: Option<String>,
    /// application.process.id, as the program itself sees it: in a sandbox
    /// it is another one than outside
    pub process: Option<u32>,
}

/// A program that has a stream
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayingApp {
    /// As [`MixerApp::key`]
    pub key: String,
    /// The program's file name; None if neither the stream nor its client
    /// tells it
    pub binary: Option<String>,
    pub name: String,
    pub process_ids: Vec<u32>,
}

/// What a playing stream's properties say
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stream {
    /// PipeWire's own programs name the binary only on the client; those that
    /// play through its PulseAudio server also on the stream
    pub app: App,
    /// The client's global ID
    pub client: Option<u32>,
    /// node.name
    pub node: String,
    /// media.role
    pub role: Option<String>,
}

/// Who plays a stream
#[derive(Default)]
struct Owner {
    key: String,
    name: String,
    binary: Option<String>,
    process: Option<u32>,
}

/// By PipeWire's global IDs
#[derive(Debug, Default)]
pub(crate) struct Streams {
    streams: HashMap<u32, (Stream, Held)>,
    /// None: PipeWire has not said yet who it is
    clients: HashMap<u32, Option<App>>,
}

impl Streams {
    pub fn put_stream(&mut self, id: u32, stream: Stream) {
        match self.streams.get_mut(&id) {
            Some((s, _)) => *s = stream,
            None => drop(self.streams.insert(id, (stream, Held::default()))),
        }
    }

    pub fn put_level(&mut self, id: u32, level: Level) {
        if let Some((_, held)) = self.streams.get_mut(&id) {
            held.put(level);
        }
    }

    pub fn put_client(&mut self, id: u32, app: Option<App>) {
        self.clients.insert(id, app);
    }

    pub fn remove(&mut self, id: u32) {
        self.streams.remove(&id);
        self.clients.remove(&id);
    }

    /// Who plays a stream; None while its client is not known, so that an app
    /// does not change its key
    fn owner_of(&self, stream: &Stream) -> Option<Owner> {
        if stream.role.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("event") || r == "Notification") {
            return Some(Owner { key: SYSTEM_SOUNDS.to_owned(), ..Owner::default() });
        }
        let client = match stream.client.and_then(|c| self.clients.get(&c)) {
            Some(None) => return None,
            Some(Some(app)) => app.clone(),
            None => App::default(),
        };
        let given = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
        let binary = given(stream.app.binary.clone()).or(given(client.binary));
        let binary = binary.and_then(|b| b.rsplit('/').next().map(str::to_owned));
        let name = given(stream.app.name.clone()).or(given(client.name)).or(binary.clone());
        let name = name.unwrap_or_else(|| stream.node.clone());
        let key = binary.as_ref().unwrap_or(&name).to_lowercase();
        Some(Owner { key, name, binary, process: stream.app.process.or(client.process) })
    }

    /// The key and the name of a stream's app
    fn key_of(&self, stream: &Stream) -> Option<(String, String)> {
        self.owner_of(stream).map(|o| (o.key, o.name))
    }

    /// The programs that have a stream, by key. No system sounds.
    pub fn playing(&self) -> Vec<PlayingApp> {
        let mut ids: Vec<_> = self.streams.keys().copied().collect();
        ids.sort_unstable();
        let mut by_key: BTreeMap<String, PlayingApp> = BTreeMap::new();
        for owner in ids.iter().filter_map(|id| self.owner_of(&self.streams.get(id)?.0)) {
            let Owner { key, name, binary, process } = owner;
            if key == SYSTEM_SOUNDS {
                continue;
            }
            let new = PlayingApp { key: key.clone(), binary, name, process_ids: Vec::new() };
            let app = by_key.entry(key).or_insert(new);
            app.process_ids.extend(process.filter(|p| !app.process_ids.contains(p)));
        }
        by_key.into_values().collect()
    }

    /// The streams of an app: their nodes' global IDs, sorted
    pub fn nodes_of(&self, key: &str) -> Vec<u32> {
        let of_app = self.streams.iter().filter(|(_, (s, _))| self.key_of(s).is_some_and(|(k, _)| k == key));
        let mut ids: Vec<u32> = of_app.map(|(&id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

    /// The apps by name (case-insensitive), the system sounds last
    pub fn apps(&self) -> Vec<MixerApp> {
        let mut streams: Vec<_> = self.streams.iter().collect();
        // An app shows its oldest stream
        streams.sort_by_key(|(id, _)| **id);
        let mut by_key: BTreeMap<String, MixerApp> = BTreeMap::new();
        for (_, (stream, held)) in streams {
            let (Some((key, name)), Some(volume)) = (self.key_of(stream), held.volume()) else { continue };
            by_key.entry(key.clone()).or_insert(MixerApp {
                key,
                name,
                volume: (volume * 100.0).round() as u8,
                muted: held.level.mute.unwrap_or(false),
            });
        }
        let mut out: Vec<MixerApp> = by_key.into_values().collect();
        out.sort_by_key(|a| (a.key == SYSTEM_SOUNDS, a.name.to_lowercase()));
        out
    }

    /// What to write to which node to give an app this volume (the slider's
    /// position) or mute
    pub fn change(&self, key: &str, volume: Option<f32>, mute: Option<bool>) -> Vec<(u32, Write)> {
        let of_app = self.streams.iter().filter(|(_, (s, _))| self.key_of(s).is_some_and(|(k, _)| k == key));
        of_app
            .filter(|(_, (_, held))| held.volume().is_some())
            .map(|(&id, (_, held))| (id, Write { channels: volume.and_then(|v| held.at(v)), mute }))
            .collect()
    }

    /// Takes a change as made, so that a list asked for right after it has it
    pub fn changed(&mut self, id: u32, write: &Write) {
        if let Some((_, held)) = self.streams.get_mut(&id) {
            let mut level = held.level.clone();
            if let Some(channels) = &write.channels {
                level.channels.clone_from(channels);
            }
            level.mute = write.mute.or(level.mute);
            held.put(level);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(binary: &str, name: &str) -> App {
        let given = |v: &str| (!v.is_empty()).then(|| v.to_owned());
        App { binary: given(binary), name: given(name), process: None }
    }

    fn stream(own: App, client: u32) -> Stream {
        Stream { app: own, client: Some(client), node: "node".into(), role: Some("Music".into()) }
    }

    fn level(channels: &[f32], mute: bool) -> Level {
        Level { channels: channels.to_vec(), mute: Some(mute), captured: false }
    }

    fn keys(s: &Streams) -> Vec<(String, String)> {
        s.apps().into_iter().map(|a| (a.key, a.name)).collect()
    }

    #[test]
    fn an_app_is_named_by_its_stream_or_its_client() {
        let mut s = Streams::default();
        for (id, own) in [
            (1, app("/usr/lib/Firefox/Firefox-bin", "Firefox")),
            (2, app("", "mpv")),
            (3, app("", "")),
            (4, app("", "")),
        ] {
            s.put_stream(id, stream(own, id + 10));
            s.put_level(id, level(&[1.0], false));
        }
        s.put_client(12, Some(app("MPV", "mpv client")));
        s.put_client(13, Some(app("", "Some Player")));
        // 11 and 14 are not to be seen
        let expected = [("firefox-bin", "Firefox"), ("mpv", "mpv"), ("node", "node"), ("some player", "Some Player")];
        assert_eq!(keys(&s), expected.map(|(k, n)| (k.to_owned(), n.to_owned())));
        // One that has not said yet who it is waits
        s.put_client(14, None);
        assert_eq!(s.apps().len(), 3);
        s.put_client(14, Some(app("x", "")));
        assert_eq!(keys(&s)[3], ("x".into(), "x".into()));
    }

    #[test]
    fn the_streams_of_an_app_move_together() {
        let mut s = Streams::default();
        s.put_stream(5, stream(app("web", "Web"), 1));
        s.put_stream(3, stream(app("web", "Web"), 1));
        s.put_stream(4, stream(app("other", "Other"), 2));
        s.put_stream(6, stream(app("web", "Web"), 1));
        s.put_level(5, level(&[1.0, 1.0], false));
        s.put_level(3, level(&[0.125, 0.0625], true));
        s.put_level(4, level(&[3.0], false));
        // 6 has no volume yet
        let apps = s.apps();
        assert_eq!((apps[0].volume, apps[0].muted, apps.len()), (100, false, 2), "above 100% is 100%");
        assert_eq!((apps[1].volume, apps[1].muted), (50, true));

        let mut change = s.change("web", Some(1.0), Some(false));
        change.sort_by_key(|c| c.0);
        let to = |channels: &[f32]| Write { channels: Some(channels.to_vec()), mute: Some(false) };
        assert_eq!(change, [(3, to(&[1.0, 0.5])), (5, to(&[1.0, 1.0]))]);
        for (id, write) in &change {
            s.changed(*id, write);
        }
        assert_eq!((s.apps()[1].volume, s.apps()[1].muted), (100, false));
        // Only the mute
        for (id, write) in s.change("web", None, Some(true)) {
            assert_eq!(write.channels, None);
            s.changed(id, &write);
        }
        assert_eq!((s.apps()[1].volume, s.apps()[1].muted), (100, true));

        assert!(s.change("nobody", Some(1.0), None).is_empty());
        s.remove(3);
        s.remove(5);
        assert_eq!(s.apps().len(), 1);
    }

    #[test]
    fn a_program_is_listed_with_all_its_streams() {
        let mut s = Streams::default();
        s.put_stream(8, stream(app("/usr/bin/Web", "Web"), 1));
        s.put_stream(3, stream(app("", ""), 2));
        s.put_stream(5, stream(app("", "No program"), 3));
        s.put_stream(6, Stream { role: Some("event".into()), ..stream(app("web", ""), 1) });
        s.put_client(1, Some(App { process: Some(70), ..app("Web", "Web") }));
        s.put_client(2, Some(App { process: Some(71), ..app("web", "Web 2") }));
        let playing = |key: &str, binary: Option<&str>, name: &str, process_ids: &[u32]| PlayingApp {
            key: key.into(),
            binary: binary.map(str::to_owned),
            name: name.into(),
            process_ids: process_ids.to_vec(),
        };
        // Without a volume, too: a capture needs none
        let expected =
            [playing("no program", None, "No program", &[]), playing("web", Some("web"), "Web 2", &[71, 70])];
        assert_eq!(s.playing(), expected);
        assert_eq!((s.nodes_of("web"), s.nodes_of("nobody")), (vec![3, 8], vec![]));
        s.remove(3);
        assert_eq!(s.nodes_of("web"), [8]);
    }

    #[test]
    fn the_system_sounds_are_one_entry_at_the_end() {
        let mut s = Streams::default();
        for (id, role) in [(1, "event"), (2, "Notification"), (3, "Music")] {
            s.put_stream(id, Stream { role: Some(role.into()), ..stream(app("zz", "ZZ"), 9) });
            s.put_level(id, level(&[1.0], false));
        }
        assert_eq!(keys(&s), [("zz".into(), "ZZ".into()), (SYSTEM_SOUNDS.into(), String::new())]);
        assert_eq!(s.change(SYSTEM_SOUNDS, None, Some(true)).len(), 2);
    }
}
