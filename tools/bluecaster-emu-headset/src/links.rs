//! What the headphones do with links and A2DP by themselves: they switch off
//! and on, connect to the PC, open A2DP and streams, hang. What the PC's
//! adapter does wrong meanwhile are faults of the virtual adapters.

use std::collections::BTreeSet;
use std::thread::sleep;
use std::time::Duration;

use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Address, ChannelId, CloseRequest, Host, Reply, Ticket};
use serde_json::{Value, json};

use crate::avdtp::{self, signal};
use crate::buttons;
use crate::codecs::Codec;
use crate::description::{Description, Links, Pc};
use crate::headset::{AVDTP, Headset, say};
use crate::jobs::Adapters;

/// For what the other side answers at once
const ANSWER: Duration = Duration::from_secs(5);
/// A page that nobody answers fails before that
const PAGE: Duration = Duration::from_secs(7);
/// Longer than any case
const LONG: Duration = Duration::from_secs(120);
/// Headphones that were just connected open A2DP after this time
const BEFORE_A2DP: Duration = Duration::from_millis(500);
const POWERED_OFF: u8 = 0x15;

const DISCONNECT: u16 = 0x0406;
const CREATE_CONNECTION: u16 = 0x0405;
const SWITCH_ROLE: u16 = 0x080B;
const WRITE_LINK_POLICY: u16 = 0x080D;
const READ_REMOTE_VERSION: u16 = 0x041D;
const READ_FAILED_CONTACT_COUNTER: u16 = 0x1401;
const ENCRYPTION_CHANGE: u8 = 0x08;

#[derive(Debug)]
pub enum OwnJob {
    TurnOffAndOn {
        link: u16,
    },
    PageFirst,
    PageBack,
    /// The PC's page was refused: theirs comes
    PageCrossing,
    OpenA2dp {
        link: u16,
        after: Duration,
    },
    /// The PC's DISCOVER waits for the stream they set up
    OpenStreamThenAnswer {
        link: u16,
        discover: Vec<u8>,
    },
    /// The PC may close its SDP channel at last
    ConfirmClose,
    Hang {
        link: u16,
    },
    /// What came of RFCOMM's channel
    AwaitRfcomm(Ticket),
    PressButtons {
        channel: ChannelId,
    },
    TozoMode(u8),
}

/// What happened so far
#[derive(Debug, Default)]
pub struct State {
    pub turned_off: bool,
    pub paged_back: bool,
    /// The next A2DP connection of the PC meets headphones that set up the
    /// stream themselves
    pub resumes_stream: bool,
    /// Links whose A2DP connection was theirs, and which the PC closed
    pub replaced: BTreeSet<u16>,
    /// Links on which the PC closed its own A2DP connection
    pub released: BTreeSet<u16>,
    /// They opened A2DP after a refusal, or are about to
    pub opens_after_refusal: bool,
    pub refuses_no_more: bool,
    pub left_unconfigured: bool,
    pub hung: bool,
    pub searched: bool,
    pub told_capabilities: bool,
    pub held_close: Option<CloseRequest>,
    /// Links on which RFCOMM's channel was opened
    pub rfcomm_opened: BTreeSet<u16>,
    /// The codec and the services the PC configured last
    pub last_stream: Option<(Codec, Vec<u8>)>,
    /// The rule that refuses the PC's page
    pub crossing: Option<u64>,
    /// The PC's encryption collided with theirs
    pub encryption_collided: bool,
    pub encrypted_itself: bool,
}

impl State {
    /// A link ended: its number may come again
    pub fn forget(&mut self, link: u16) {
        self.replaced.remove(&link);
        self.released.remove(&link);
        self.rfcomm_opened.remove(&link);
        self.encryption_collided = false;
    }
}

pub fn seconds(time: f32) -> Duration {
    Duration::from_secs_f64(f64::from(time))
}

/// Whether the application has to decide on each channel
pub fn asks_about_channels(links: &Links) -> bool {
    links.ignores_channels_until_encrypted
        || links.leaves_first_channel_unconfigured
        || links.refuses_a2dp_then_opens.is_some()
        || links.ends_link.is_some()
}

/// Tells the PC's adapter what it does wrong from the start
pub fn prepare(runtime: &Runtime<Headset>, adapters: &Adapters) -> Result<(), String> {
    let pc = runtime.with(|headset, _| headset.description().pc.clone());
    let rule =
        |wanted: bool, rule: Value| if wanted { adapters.install(&pc.address, rule).map(Some) } else { Ok(None) };
    rule(pc.role_switch_silent, json!({"kind": "no_outcome", "opcode": SWITCH_ROLE}))?;
    rule(pc.remote_version_silent, json!({"kind": "no_answer", "opcode": READ_REMOTE_VERSION}))?;
    let unknown_command = 1;
    let counter = json!({"kind": "refused", "opcode": READ_FAILED_CONTACT_COUNTER, "status": unknown_command});
    rule(pc.no_contact_counter, counter)?;
    let late = pc.disconnects_late.unwrap_or_default();
    rule(late > 0.0, json!({"kind": "late_outcome", "opcode": DISCONNECT, "by": late}))?;
    let late = pc.encryption_told_late.unwrap_or_default();
    rule(late > 0.0, json!({"kind": "late_event", "event": ENCRYPTION_CHANGE, "by": late}))?;
    let late = pc.link_policy_late.unwrap_or_default();
    rule(late > 0.0, json!({"kind": "late_answer", "opcode": WRITE_LINK_POLICY, "by": late}))?;
    let already_exists = 0x0B;
    let crossing = json!({"kind": "refused", "opcode": CREATE_CONNECTION, "status": already_exists, "times": 1});
    let crossing = rule(pc.pages_cross, crossing)?;
    runtime.with(|headset, _| headset.own.crossing = crossing);
    Ok(())
}

pub fn work(job: OwnJob, runtime: &Runtime<Headset>, adapters: &Adapters) -> Result<(), String> {
    let description = runtime.with(|headset, _| headset.description().clone());
    let own = Own { runtime, adapters, description };
    match job {
        OwnJob::TurnOffAndOn { link } => own.turn_off_and_on(link),
        OwnJob::PageFirst => own.page_first(),
        OwnJob::PageBack => own.page_back(),
        OwnJob::PageCrossing => {
            // Their request comes a moment after the refused page
            sleep(Duration::from_millis(10));
            own.page()?;
            say("paged the PC");
            Ok(())
        }
        OwnJob::OpenA2dp { link, after } => {
            sleep(after);
            runtime.with(|headset, _| headset.own.refuses_no_more = true);
            own.open_a2dp(link)
        }
        OwnJob::OpenStreamThenAnswer { link, discover } => {
            let opened = own.open_last_stream(link);
            runtime.with(|headset, host| headset.on_signal(host, link, &discover));
            opened
        }
        OwnJob::ConfirmClose => own.confirm_close(),
        OwnJob::Hang { link } => own.hang(link),
        OwnJob::AwaitRfcomm(ticket) => {
            match runtime.wait(ticket, ANSWER) {
                Ok(_) => say("RFCOMM L2CAP channel opened right after encryption"),
                Err(e) => say(&format!("RFCOMM L2CAP channel after encryption failed: {e}")),
            }
            Ok(())
        }
        OwnJob::PressButtons { channel } => own.press_buttons(channel),
        OwnJob::TozoMode(mode) => {
            const DELAY: Duration = Duration::from_millis(300);
            sleep(DELAY);
            runtime.with(|headset, _| headset.set_tozo_mode(mode));
            Ok(())
        }
    }
}

struct Own<'a> {
    runtime: &'a Runtime<Headset>,
    adapters: &'a Adapters,
    description: Description,
}

impl Own<'_> {
    fn links(&self) -> &Links {
        &self.description.links
    }

    fn pc(&self) -> &Pc {
        &self.description.pc
    }

    /// Connects to the PC
    fn page(&self) -> Result<u16, String> {
        let pc: Address = self.pc().address.parse()?;
        match self.runtime.ask(PAGE, |host| host.connect(pc)) {
            Ok(Reply::Link(link)) => Ok(link),
            Ok(other) => Err(format!("paging the PC: {other:?}")),
            Err(e) => {
                self.runtime.with(|_, host| host.cancel_connect(pc));
                Err(format!("paging the PC failed: {e}"))
            }
        }
    }

    /// The next encryption by the PC on a link to these headphones collides
    fn expect_encryption_collision(&self) -> Result<(), String> {
        let Some(after) = self.pc().encryption_collides else { return Ok(()) };
        let peer = self.runtime.with(|_, host| host.address()).to_string();
        let rule = json!({"kind": "encryption_collision", "peer": peer, "peer_encrypts_after": after, "times": 1});
        self.adapters.install(&self.pc().address, rule).map(|_| ())
    }

    fn turn_off_and_on(&self, link: u16) -> Result<(), String> {
        const OFF: Duration = Duration::from_secs(2);
        sleep(seconds(self.links().turns_off_after.unwrap_or_default()));
        say("turned off");
        // If the PC has ended the link already, that is as good
        let _ = self.runtime.ask(ANSWER, |host| host.disconnect(link, POWERED_OFF));
        sleep(OFF);
        let collision = if self.pc().authentication_collides {
            let peer = self.runtime.with(|_, host| host.address()).to_string();
            let rule = json!({"kind": "authentication_collision", "peer": peer});
            Some(self.adapters.install(&self.pc().address, rule)?)
        } else {
            None
        };
        self.expect_encryption_collision()?;
        let link = self.page()?;
        say("turned on");
        if self.links().opens_stream_on_discover {
            self.runtime.with(|headset, _| headset.own.resumes_stream = true);
        }
        if let Some(rule) = collision {
            // Only on this link
            self.runtime.wait_until(LONG, |_, host| host.link(link).is_none().then_some(()));
            return self.adapters.remove(rule);
        }
        if self.links().opens_a2dp {
            sleep(BEFORE_A2DP);
            self.open_a2dp(link)?;
        }
        Ok(())
    }

    fn page_first(&self) -> Result<(), String> {
        const AGAIN: Duration = Duration::from_secs(1);
        sleep(seconds(self.links().pages_first.unwrap_or_default()));
        while self.page().is_err() {
            if self.runtime.lost().is_some() {
                return Ok(());
            }
            sleep(AGAIN);
        }
        say("paged the PC by itself");
        Ok(())
    }

    fn page_back(&self) -> Result<(), String> {
        sleep(seconds(self.links().pages_after_disconnect.unwrap_or_default()));
        self.expect_encryption_collision()?;
        let link = self.page()?;
        say("paged the PC after its disconnect");
        if self.pc().encryption_collides.is_some() {
            self.runtime.wait_until(LONG, |headset, _| headset.own.encrypted_itself.then_some(()));
        }
        sleep(BEFORE_A2DP);
        self.open_a2dp(link)
    }

    fn open_channel(&self, link: u16) -> Result<ChannelId, String> {
        match self.runtime.ask(ANSWER, |host| host.open_channel(link, AVDTP)) {
            Ok(Reply::Channel(channel)) => Ok(channel),
            Ok(other) => Err(format!("opening an A2DP channel: {other:?}")),
            Err(e) => Err(format!("opening an A2DP channel failed: {e}")),
        }
    }

    /// With Secure Simple Pairing the side that opens a channel encrypts the
    /// link first (Core 5.4, vol 3, part C, 5.2.2.1); BlueCaster ends one
    /// where that did not happen
    fn encrypt(&self, link: u16) -> Result<(), String> {
        if self.runtime.with(|_, host| host.link(link).is_some_and(|l| l.encrypted)) {
            return Ok(());
        }
        let answer = self.runtime.ask(ANSWER, |host| host.authenticate(link));
        answer.map_err(|e| format!("authenticating the PC failed: {e}"))?;
        let answer = self.runtime.ask(ANSWER, |host| host.encrypt(link));
        answer.map(|_| ()).map_err(|e| format!("encrypting the link failed: {e}"))
    }

    fn open_a2dp(&self, link: u16) -> Result<(), String> {
        self.encrypt(link)?;
        let channel = self.open_channel(link)?;
        self.runtime.with(|headset, host| {
            say("A2DP opened");
            headset.own_a2dp_opened(host, link, channel);
        });
        if self.links().opens_stream { self.open_last_stream(link) } else { Ok(()) }
    }

    /// Asks the PC something on the A2DP connection of a link
    fn command(&self, link: u16, signal: u8, parameters: &[u8]) -> Result<Vec<u8>, String> {
        let label = self.runtime.with(|headset, host| headset.ask_pc(host, link, signal, parameters));
        let label = label.ok_or("no A2DP connection to ask on")?;
        let answer = self.runtime.wait_until(ANSWER, |headset, _| headset.answer_of_pc(link, label));
        let answer = answer.ok_or_else(|| format!("AVDTP signal 0x{signal:02X} got no answer"))?;
        answer.map_err(|e| format!("AVDTP signal 0x{signal:02X} was rejected: {e:02x?}"))
    }

    /// Sets up the stream the PC had last, and leaves it to the PC to start it
    fn open_last_stream(&self, link: u16) -> Result<(), String> {
        let last = self.runtime.with(|headset, _| headset.own.last_stream.clone());
        let Some((codec, configuration)) = last else {
            say("no earlier stream to open");
            return Ok(());
        };
        let listed = self.runtime.with(|headset, _| headset.endpoint_of(link, codec));
        let own = listed.ok_or_else(|| format!("no {} endpoint of their own", codec.name()))?;
        let mut source = None;
        for (number, sink) in avdtp::endpoints(&self.command(link, signal::DISCOVER, &[])?) {
            let told = self.command(link, signal::GET_ALL_CAPABILITIES, &[number << 2])?;
            if !sink && source.is_none() && avdtp::codec_of(&told).and_then(Codec::of) == Some(codec) {
                source = Some(number);
            }
        }
        let source = source.ok_or_else(|| format!("BlueCaster has no {} endpoint", codec.name()))?;
        let own_number = own as u8 + 1;
        let parameters = [&[source << 2, own_number << 2][..], &configuration].concat();
        self.command(link, signal::SET_CONFIGURATION, &parameters)?;
        self.runtime.with(|headset, _| headset.stream_configured(link, own, source, &configuration));
        self.command(link, signal::OPEN, &[source << 2])?;
        self.runtime.with(|headset, _| headset.stream_opened(link, own));
        let channel = self.open_channel(link)?;
        self.runtime.with(|headset, _| headset.media_opened(link, channel));
        say(&format!("stream opened ({})", codec.name()));
        Ok(())
    }

    fn confirm_close(&self) -> Result<(), String> {
        let held = self.runtime.wait_until(ANSWER, |headset, _| headset.own.held_close.take());
        let held = held.ok_or("the PC did not close its SDP channel")?;
        sleep(seconds(self.links().opens_a2dp_during_sdp.unwrap_or_default()));
        say("SDP: channel close confirmed late, after the first capabilities");
        self.runtime.with(|_, host| host.confirm_close(held));
        Ok(())
    }

    fn hang(&self, link: u16) -> Result<(), String> {
        const AFTER: Duration = Duration::from_millis(200);
        let lasts = self.links().hangs_after_suspend.unwrap_or_default();
        // The answer to SUSPEND still gets out
        self.runtime.wait_until(ANSWER, |_, host| host.all_sent(link).then_some(()));
        let own = self.runtime.with(|_, host| host.address()).to_string();
        self.adapters.install(&own, json!({"kind": "hang", "lasts": lasts, "ends_links": true}))?;
        sleep(seconds(lasts) + AFTER);
        if self.runtime.with(|_, host| host.links().next().is_some()) {
            say("the PC connected first after the hang");
            return Ok(());
        }
        self.page()?;
        say("paged the PC after the hang");
        Ok(())
    }

    fn press_buttons(&self, channel: ChannelId) -> Result<(), String> {
        // On a busy PC it takes BlueCaster more than a second to serve the
        // clients that are to hear of it
        const FIRST: Duration = Duration::from_secs(3);
        let Some(plan) = self.description.buttons else { return Ok(()) };
        sleep(FIRST);
        let (count, mut matched) = (2 * plan.presses, 0);
        for i in 0..count {
            let (label, pressed) = ((i & 0x0F) as u8, i % 2 == 0);
            self.runtime.with(|_, host| host.send(channel, &buttons::press(label, plan.button, pressed)));
            let answer = self.runtime.wait_until(ANSWER, |headset, _| headset.button_answers.remove(&label));
            let answer = answer.ok_or("avrcp keys failed: no answer")?;
            let (name, sent) = (plan.button.name(), buttons::state(pressed));
            say(&format!("avrcp key: {name} {sent} answered {}", answer.describe()));
            matched += u32::from(answer.matches(plan.button, pressed));
        }
        say(&format!("avrcp keys: {matched} of {count} answers carry the state flag sent"));
        Ok(())
    }
}

/// Ends a link without waiting for it
pub fn end_link(host: &mut Host, link: u16) {
    const USER_ENDED: u8 = 0x13;
    let ticket = host.disconnect(link, USER_ENDED);
    host.forget(ticket);
}
