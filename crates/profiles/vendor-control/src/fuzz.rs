//! Property tests' shared part: earbuds that answer anything.
//!
//! Everything a maker's module reads comes over the air, so nothing the
//! other side sends may panic, hang or make it keep more and more bytes.
//! [`earbuds_that_answer_anything`] drives a maker's [`Protocol`] with
//! well-framed answers whose contents are arbitrary, with arbitrary bytes
//! and with the user's own changes in between. The contents start from the
//! byte strings the module's own source holds ([`byte_strings`]), so the
//! readers behind the first checks are reached too.
//!
//! More cases than CI runs: PROPTEST_CASES=100000.

use std::collections::{HashSet, VecDeque};
use std::time::Instant;

use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::{TestCaseError, TestRunner};

use crate::control::{Out, Protocol, fit_gains};
use crate::status::BudsStatus;

/// A frame from the earbuds: the last frame sent to them (empty: none yet),
/// the command and sequence of a frame they send on their own (None: the
/// answer to the one sent), its payload
pub(crate) type Reply<'a> = &'a dyn Fn(&[u8], Option<(u16, u8)>, &[u8]) -> Vec<u8>;

/// Requests one piece of data may bring about at most, besides one per 3
/// bytes received
const MOST_SENT: usize = 32;

#[derive(Debug, Clone)]
enum Step {
    Answer(Vec<u8>),
    Report(u16, u8, Vec<u8>),
    Bytes(Vec<u8>),
    /// The time of the next [`Protocol::deadline`] comes
    Timer,
    Noise(Index),
    Preset(Index),
    Gains(Vec<i16>),
    Multipoint(bool),
    LowLatency(bool),
}

pub(crate) fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

/// Byte `at` of a frame, 0 when it is shorter
pub(crate) fn byte(frame: &[u8], at: usize) -> u8 {
    frame.get(at).copied().unwrap_or(0)
}

/// The byte strings in a source file: string literals of hex pairs and
/// lists of byte literals
pub(crate) fn byte_strings(source: &str) -> Vec<Vec<u8>> {
    let hex = |s: &str| {
        s.split_whitespace()
            .map(|b| (b.len() == 2).then(|| u8::from_str_radix(b, 16).ok()).flatten())
            .collect::<Option<Vec<u8>>>()
    };
    let list = |s: &str| {
        s.split(',')
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(|b| b.strip_prefix("0x").map_or_else(|| b.parse().ok(), |h| u8::from_str_radix(h, 16).ok()))
            .collect::<Option<Vec<u8>>>()
    };
    let strings = source.split('"').filter_map(hex);
    let lists = source.split('[').skip(1).filter_map(|s| list(s.split(']').next()?));
    let mut all: Vec<Vec<u8>> = strings.chain(lists).filter(|b| !b.is_empty()).collect();
    all.sort();
    all.dedup();
    all
}

/// One of `known`, whole or with some bytes changed, cut or added, or
/// arbitrary bytes (often after a 0, most makers' "done")
pub(crate) fn payload(known: Vec<Vec<u8>>) -> BoxedStrategy<Vec<u8>> {
    let known = if known.is_empty() { vec![vec![0]] } else { known };
    let changes = prop::collection::vec((any::<Index>(), any::<u8>()), 0..4);
    let changed = (prop::sample::select(known.clone()), changes, prop::option::of(any::<Index>()), short()).prop_map(
        |(mut b, changes, cut, more)| {
            for (at, v) in changes {
                let i = at.index(b.len());
                b[i] = v;
            }
            match cut {
                Some(at) => b.truncate(at.index(b.len() + 1)),
                None => b.extend(more),
            }
            b
        },
    );
    let done = short().prop_map(|b| [&[0], &b[..]].concat());
    let long = prop::collection::vec(any::<u8>(), 0..240);
    prop_oneof![3 => prop::sample::select(known), 5 => changed, 2 => done, 2 => short(), 1 => long].boxed()
}

fn short() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(prop_oneof![any::<u8>(), 0u8..8], 0..16)
}

fn step(known: &[Vec<u8>]) -> impl Strategy<Value = Step> + use<> {
    let bytes = || payload(known.to_vec());
    prop_oneof![
        10 => bytes().prop_map(Step::Answer),
        3 => (any::<u16>(), any::<u8>(), bytes()).prop_map(|(c, s, p)| Step::Report(c, s, p)),
        3 => bytes().prop_map(Step::Bytes),
        3 => Just(Step::Timer),
        1 => any::<Index>().prop_map(Step::Noise),
        1 => any::<Index>().prop_map(Step::Preset),
        1 => prop::collection::vec(any::<i16>(), 0..12).prop_map(Step::Gains),
        1 => any::<bool>().prop_map(Step::Multipoint),
        1 => any::<bool>().prop_map(Step::LowLatency),
    ]
}

/// What the window takes for granted about a status
fn sound(s: &BudsStatus) -> Result<(), TestCaseError> {
    for b in [s.left, s.right, s.case].into_iter().flatten() {
        prop_assert!(b.percent <= 100, "{b:?}");
    }
    if let Some(e) = &s.eq {
        prop_assert!(e.preset.is_none_or(|p| (p as usize) < e.presets.len()), "{e:?}");
        prop_assert!(e.gains.is_empty() || e.gains.len() == e.bands.len(), "{e:?}");
        prop_assert!(e.bands.iter().all(|b| b.min <= b.max), "{e:?}");
    }
    Ok(())
}

/// A protocol with earbuds, step by step
struct Talk<'a> {
    protocol: Box<dyn Protocol>,
    out: Out,
    /// Sent and not answered yet, oldest first
    unanswered: VecDeque<Vec<u8>>,
    last: Vec<u8>,
    /// Every frame sent
    different: HashSet<Vec<u8>>,
    reply: Reply<'a>,
}

impl<'a> Talk<'a> {
    fn new(mut protocol: Box<dyn Protocol>, probe: bool, reply: Reply<'a>) -> Talk<'a> {
        protocol.local_address([1, 2, 3, 4, 5, 6]);
        if probe {
            protocol.probe();
        }
        let mut talk = Talk {
            protocol,
            out: Out::default(),
            unanswered: VecDeque::new(),
            last: Vec::new(),
            different: HashSet::new(),
            reply,
        };
        talk.protocol.start(&mut talk.out);
        talk.sent();
        talk
    }

    /// Takes in the frames the protocol sent; how many
    fn sent(&mut self) -> usize {
        let frames = self.out.take_sent();
        let n = frames.len();
        if let Some(f) = frames.last() {
            self.last.clone_from(f);
        }
        for f in frames {
            self.different.insert(f.clone());
            // Sent again: one answer is enough
            if !self.unanswered.contains(&f) {
                self.unanswered.push_back(f);
            }
        }
        n
    }

    /// The bytes `step` brings from the earbuds
    fn bytes(&mut self, step: &Step) -> Option<Vec<u8>> {
        match step {
            Step::Answer(payload) => {
                let asked = self.unanswered.pop_front().unwrap_or_else(|| self.last.clone());
                Some((self.reply)(&asked, None, payload))
            }
            Step::Report(command, sequence, payload) => {
                Some((self.reply)(&self.last, Some((*command, *sequence)), payload))
            }
            Step::Bytes(b) => Some(b.clone()),
            _ => None,
        }
    }

    fn received(&mut self, bytes: &[u8]) {
        // Often in two pieces: frames are cut anywhere. Not always, as some
        // protocols take each notification for itself.
        let (a, b) = bytes.split_at(if bytes.len().is_multiple_of(2) { bytes.len() / 2 } else { 0 });
        self.protocol.received(a, &mut self.out);
        self.protocol.received(b, &mut self.out);
    }

    /// The steps that are not the earbuds', each behind the session's own
    /// checks
    fn act(&mut self, step: &Step) {
        let (p, out) = (&mut self.protocol, &mut self.out);
        match step {
            Step::Timer => {
                if let Some(at) = p.deadline() {
                    p.timer(at.max(Instant::now()), out);
                }
            }
            Step::Noise(i) => {
                let modes = out.status.noise_modes.clone();
                if !modes.is_empty() {
                    p.set_noise(modes[i.index(modes.len())], out);
                }
            }
            Step::Preset(i) => {
                let presets = out.status.eq.as_ref().map_or(0, |e| e.presets.len());
                if presets > 0 {
                    p.set_eq_preset(i.index(presets), out);
                }
            }
            Step::Gains(gains) => {
                let bands = out.status.eq.as_ref().map(|e| e.bands.clone()).unwrap_or_default();
                let gains: Vec<i16> = gains.iter().copied().cycle().take(bands.len()).collect();
                if let Some(gains) = fit_gains(&bands, &gains) {
                    p.set_eq_gains(&gains, out);
                }
            }
            Step::Multipoint(on) if out.status.multipoint.is_some() => p.set_multipoint(*on, out),
            Step::LowLatency(on) if out.status.low_latency.is_some() => p.set_low_latency(*on, out),
            _ => {}
        }
    }

    fn step(&mut self, step: &Step) -> Result<Option<Vec<u8>>, TestCaseError> {
        let bytes = self.bytes(step);
        match &bytes {
            Some(b) => self.received(b),
            None => self.act(step),
        }
        sound(&self.out.status)?;
        let (sent, got) = (self.sent(), bytes.as_ref().map_or(0, Vec::len));
        prop_assert!(sent <= MOST_SENT + got / 3, "{sent} frames sent for {got} bytes");
        Ok(bytes)
    }

    /// Roughly where the conversation is: what is known of the earbuds and
    /// what is asked
    fn state(&self) -> String {
        let s = &self.out.status;
        let eq = s.eq.as_ref().map(|e| (e.presets.len(), e.bands.len()));
        let batteries = [s.left, s.right, s.case].map(|b| b.is_some());
        format!(
            "{:?} {:?} {eq:?} {batteries:?} {:?} {:?}",
            s.noise_modes,
            s.noise.is_some(),
            s.multipoint.is_some(),
            self.unanswered
        )
    }
}

/// Conversations that get somewhere, found by trying each of `known` as the
/// answer at every turn: random answers alone rarely pass the first checks
/// (a model, a list of functions)
fn openings(make: &dyn Fn() -> Box<dyn Protocol>, known: &[Vec<u8>], reply: Reply<'_>) -> Vec<Vec<Step>> {
    /// Conversations followed from one turn to the next
    const KEPT: usize = 12;
    const TURNS: usize = 9;
    const SHORT: [&[u8]; 4] = [&[0], &[1], &[0, 0], &[0, 1]];
    let tries: Vec<Step> =
        known.iter().cloned().chain(SHORT.map(<[u8]>::to_vec)).map(Step::Answer).chain([Step::Timer]).collect();
    let mut found = vec![Vec::new()];
    let mut turn: Vec<Vec<Step>> = vec![Vec::new()];
    let mut seen = HashSet::new();
    for _ in 0..TURNS {
        let mut next: Vec<((usize, usize), Vec<Step>)> = Vec::new();
        for (so_far, step) in turn.iter().flat_map(|t| tries.iter().map(move |s| (t, s))) {
            let mut talk = Talk::new(make(), false, reply);
            let steps = [so_far, std::slice::from_ref(step)].concat();
            let fine = steps.iter().all(|s| talk.step(s).is_ok());
            // Many answers only show once the next request is due
            let mut steps = steps;
            let mut new = fine && seen.insert(talk.state());
            if fine && !new && talk.step(&Step::Timer).is_ok() {
                steps.push(Step::Timer);
                new = seen.insert(talk.state());
            }
            if new && !talk.protocol.wrong_place() {
                let s = &talk.out.status;
                let known = [!s.noise_modes.is_empty(), s.noise.is_some(), s.eq.is_some(), s.multipoint.is_some()];
                next.push(((known.iter().filter(|&&k| k).count(), talk.different.len()), steps));
            }
        }
        // Those that know the most first, then those that asked the most
        next.sort_by_key(|(known, _)| std::cmp::Reverse(*known));
        next.truncate(KEPT);
        turn = next.into_iter().map(|(_, steps)| steps).collect();
        found.extend(turn.iter().cloned());
    }
    found
}

/// The protocol `make` gives against earbuds whose answers are framed by
/// `reply` and otherwise arbitrary; `known`: payloads to start from, the
/// module's own [`byte_strings`] and others
pub(crate) fn earbuds_that_answer_anything(
    make: impl Fn() -> Box<dyn Protocol>,
    known: Vec<Vec<u8>>,
    reply: Reply<'_>,
) {
    one_of_many_that_answer_anything(1, make, known, reply);
}

/// [`earbuds_that_answer_anything`] for one of `models` earbuds the same
/// module is tried with: they share the cases
pub(crate) fn one_of_many_that_answer_anything(
    models: u32,
    make: impl Fn() -> Box<dyn Protocol>,
    known: Vec<Vec<u8>>,
    reply: Reply<'_>,
) {
    let config = config();
    let cases = config.cases.div_ceil(models);
    let config = ProptestConfig { cases, ..config };
    let openings = openings(&make, &known, reply);
    let steps = prop::collection::vec(step(&known), 1..30);
    let run = |(probe, opening, steps): (bool, Vec<Step>, Vec<Step>)| {
        let mut talk = Talk::new(make(), probe, reply);
        let mut watch = make();
        let mut watched = Out::default();
        for step in opening.iter().chain(&steps) {
            watch.observe(&talk.last, false, &mut watched);
            if let Some(bytes) = talk.step(step)? {
                watch.observe(&bytes, true, &mut watched);
                watch.observe(&bytes, false, &mut watched);
            }
            watched.take_sent();
            sound(&watched.status)?;
            if talk.protocol.wrong_place() {
                break;
            }
        }
        Ok(())
    };
    let input = (any::<bool>(), prop::sample::select(openings), steps);
    if let Err(e) = TestRunner::new(config).run(&input, run) {
        panic!("{e}");
    }
}

/// Bytes cut into pieces anywhere give what they give whole: `read` feeds
/// the pieces to a fresh reader and returns what came out. `reply` as for
/// [`earbuds_that_answer_anything`].
pub(crate) fn pieces_read_as_the_whole<T: std::fmt::Debug>(
    source: &str,
    reply: Reply<'_>,
    read: impl Fn(&[&[u8]]) -> Vec<T>,
) {
    let known = byte_strings(source);
    let frame = (any::<u16>(), any::<u8>(), payload(known.clone())).prop_map(|(c, s, p)| reply(&[], Some((c, s)), &p));
    let part = prop_oneof![4 => frame, 1 => payload(known)];
    let input = (prop::collection::vec(part, 1..4), prop::collection::vec(any::<Index>(), 0..6));
    let run = |(parts, cuts): (Vec<Vec<u8>>, Vec<Index>)| {
        let whole = parts.concat();
        let mut at: Vec<usize> = cuts.iter().map(|i| i.index(whole.len() + 1)).collect();
        at.extend([0, whole.len()]);
        at.sort_unstable();
        let pieces: Vec<&[u8]> = at.windows(2).map(|w| &whole[w[0]..w[1]]).collect();
        prop_assert_eq!(format!("{:?}", read(&pieces)), format!("{:?}", read(&[&whole])));
        Ok(())
    };
    if let Err(e) = TestRunner::new(config()).run(&input, run) {
        panic!("{e}");
    }
}

#[test]
fn byte_strings_of_a_source() {
    let source = "hex(\"AA 01 ff\"); \"not hex\"; &[0x10, 2]; [a, 3]; [u8; 4]";
    assert_eq!(byte_strings(source), [vec![0x10, 2], vec![0xAA, 1, 0xFF]]);
}
