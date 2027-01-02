//! The control commands, and how the link's state looks in JSON.

use std::time::Duration;

use bt_virtual_controller::{
    Controller, ControllerId, Counters, Fault, FaultId, LeLinkState, LeStreamState, Link, LinkState, Mode, Note, Role,
    Rule, SyncLinkState, What,
};
use serde_json::{Value, json};

use crate::control::Message;

pub fn seconds(t: Duration) -> Value {
    ((t.as_secs_f64() * 1e4).round() / 1e4).into()
}

/// The arguments of a command. What no command asked for is an error, so
/// that a misspelled one does not go unnoticed.
struct Arguments<'a> {
    message: &'a Message,
    known: Vec<&'static str>,
}

impl<'a> Arguments<'a> {
    fn get(&mut self, name: &'static str) -> Option<&'a Value> {
        self.known.push(name);
        self.message.get(name).filter(|v| !v.is_null())
    }

    fn optional<T>(
        &mut self,
        name: &'static str,
        what: &str,
        read: impl Fn(&Value) -> Option<T>,
    ) -> Result<Option<T>, String> {
        let Some(value) = self.get(name) else { return Ok(None) };
        read(value).map(Some).ok_or_else(|| format!("{name}: expected {what}"))
    }

    fn required<T>(&mut self, name: &'static str, what: &str, read: impl Fn(&Value) -> Option<T>) -> Result<T, String> {
        self.optional(name, what, read)?.ok_or_else(|| format!("{name} is missing: {what}"))
    }

    fn number<T: TryFrom<u64>>(&mut self, name: &'static str) -> Result<T, String> {
        self.required(name, "a number, or text like \"0x0405\"", number)
    }

    fn time(&mut self, name: &'static str) -> Result<Option<Duration>, String> {
        self.optional(name, "seconds", |v| Duration::try_from_secs_f64(v.as_f64()?).ok())
    }

    fn needed_time(&mut self, name: &'static str) -> Result<Duration, String> {
        self.time(name)?.ok_or_else(|| format!("{name} is missing: seconds"))
    }

    /// By its number, or by its address
    fn controller(&mut self, link: &Link) -> Result<ControllerId, String> {
        let find = |v: &Value| {
            let i = match v {
                Value::String(text) => {
                    let address = text.parse().ok()?;
                    link.controllers().iter().position(|c| c.address() == address)?
                }
                _ => usize::try_from(v.as_u64()?).ok()?,
            };
            (i < link.controllers().len()).then_some(ControllerId(i))
        };
        self.required("controller", "the number or the address of a controller there is", find)
    }

    fn done(&self) -> Result<(), String> {
        let unknown =
            self.message.keys().find(|k| !matches!(k.as_str(), "id" | "cmd") && !self.known.contains(&k.as_str()));
        unknown.map_or(Ok(()), |k| Err(format!("{k}: unknown argument")))
    }
}

fn number<T: TryFrom<u64>>(value: &Value) -> Option<T> {
    let n = match value {
        Value::String(text) => u64::from_str_radix(text.strip_prefix("0x")?, 16).ok()?,
        _ => value.as_u64()?,
    };
    T::try_from(n).ok()
}

pub fn run(link: &mut Link, cmd: &str, message: &Message) -> Result<Value, String> {
    let mut arguments = Arguments { message, known: Vec::new() };
    match cmd {
        "controllers" => {
            arguments.done()?;
            Ok((0..link.controllers().len()).map(|i| controller(link, ControllerId(i))).collect())
        }
        "state" => {
            let id = arguments.controller(link)?;
            arguments.done()?;
            Ok(controller(link, id))
        }
        "faults" => {
            arguments.done()?;
            Ok(link.faults().into_iter().map(|(c, id, rule)| rule_json(c, id, &rule)).collect())
        }
        "install" => {
            let id = arguments.controller(link)?;
            let fault = fault(&mut arguments)?;
            let hangs = matches!(fault, Fault::Hang { .. });
            let times = arguments.optional("times", "a number from 1", |v| number(v).filter(|&n| n > 0))?;
            // Of a hang, "lasts" is its own length
            let lasts = if hangs { None } else { arguments.time("lasts")? };
            arguments.done()?;
            Ok(json!({"fault": link.install(id, Rule { fault, times, lasts }).0}))
        }
        "remove" => {
            let id = FaultId(arguments.number("fault")?);
            arguments.done()?;
            Ok(json!({"removed": link.remove(id)}))
        }
        _ => Err(format!("{cmd}: unknown command")),
    }
}

fn fault(a: &mut Arguments<'_>) -> Result<Fault, String> {
    let kind = a.required("kind", "the name of a fault", |v| v.as_str().map(str::to_owned))?;
    let address = |v: &Value| v.as_str()?.parse().ok();
    Ok(match kind.as_str() {
        "no_answer" => Fault::NoAnswer { opcode: a.number("opcode")? },
        "no_outcome" => Fault::NoOutcome { opcode: a.number("opcode")? },
        "late_answer" => Fault::LateAnswer { opcode: a.number("opcode")?, by: a.needed_time("by")? },
        "late_outcome" => Fault::LateOutcome { opcode: a.number("opcode")?, by: a.needed_time("by")? },
        "refused" => Fault::Refused { opcode: a.number("opcode")?, status: a.number("status")? },
        "late_event" => Fault::LateEvent { event: a.number("event")?, by: a.needed_time("by")? },
        "pages_unanswered" => Fault::PagesUnanswered { reported_after: a.time("reported_after")? },
        "authentication_collision" => {
            Fault::AuthenticationCollision { peer: a.optional("peer", "an address", address)? }
        }
        "encryption_collision" => Fault::EncryptionCollision {
            peer: a.optional("peer", "an address", address)?,
            peer_encrypts_after: a.time("peer_encrypts_after")?,
        },
        "late_le_event" => Fault::LateLeEvent { subevent: a.number("subevent")?, by: a.needed_time("by")? },
        "le_connects_unheard" => Fault::LeConnectsUnheard,
        "le_connection_lost" => Fault::LeConnectionLost { after: a.needed_time("after")?, reason: a.number("reason")? },
        "le_encryption_fails" => Fault::LeEncryptionFails {
            reason: a.number("reason")?,
            ends_link: a.optional("ends_link", "true or false", Value::as_bool)?.unwrap_or(false),
        },
        "le_update_refused" => Fault::LeUpdateRefused { status: a.number("status")? },
        "le_stream_refused" => Fault::LeStreamRefused { stream: a.number("stream")?, status: a.number("status")? },
        "le_stream_told_late" => Fault::LeStreamToldLate { by: a.needed_time("by")? },
        "le_stream_never_completes" => Fault::LeStreamNeverCompletes { stream: a.number("stream")? },
        "hang" => Fault::Hang {
            lasts: a.needed_time("lasts")?,
            ends_links: a.optional("ends_links", "true or false", Value::as_bool)?.unwrap_or(false),
        },
        _ => return Err(format!("{kind}: unknown fault")),
    })
}

fn rule_json(controller: ControllerId, id: FaultId, rule: &Rule) -> Value {
    json!({"controller": controller.0, "fault": id.0, "kind": rule.fault.name(), "times": rule.times})
}

fn role(role: Role) -> &'static str {
    match role {
        Role::Central => "central",
        Role::Peripheral => "peripheral",
    }
}

fn controller(link: &Link, id: ControllerId) -> Value {
    let c = &link.controllers()[id.0];
    let (discoverable, connectable) = c.scans();
    json!({
        "controller": id.0,
        "address": c.address().to_string(),
        "host": c.has_host(),
        "discoverable": discoverable,
        "connectable": connectable,
        "links": c.links().map(|l| link_json(&l)).collect::<Vec<_>>(),
        "voice": c.sync_links().map(|l| sync_link_json(&l)).collect::<Vec<_>>(),
        "le": le(c),
        "counters": counters(c.counters()),
    })
}

/// null: the controller has no LE
fn le(controller: &Controller) -> Value {
    let Some(activity) = controller.le_activity() else { return Value::Null };
    json!({
        "advertising": activity.advertising,
        "scanning": activity.scanning,
        "connecting": activity.connecting,
        "links": controller.le_links().map(|l| le_link_json(&l)).collect::<Vec<_>>(),
        "streams": controller.le_streams().map(|s| le_stream_json(&s)).collect::<Vec<_>>(),
    })
}

fn le_stream_json(stream: &LeStreamState) -> Value {
    json!({
        "handle": stream.handle,
        "peer": stream.peer.map(|p| p.to_string()),
        "group": stream.group,
        "stream": stream.stream,
        "role": role(stream.role),
        "up": stream.up,
        "buffers_used": stream.buffers_used,
    })
}

fn le_link_json(link: &LeLinkState) -> Value {
    json!({
        "peer": link.peer.to_string(),
        "address": link.address.addr.to_string(),
        "random_address": link.address.random,
        "handle": link.handle,
        "role": role(link.role),
        "interval": link.parameters.interval,
        "latency": link.parameters.latency,
        "timeout": link.parameters.timeout,
        "encrypted": link.encrypted,
        "buffers_used": link.buffers_used,
    })
}

fn link_json(link: &LinkState) -> Value {
    let (mode, interval) = match link.mode {
        Mode::Active => ("active", 0),
        Mode::Sniff(interval) => ("sniff", interval),
    };
    json!({
        "peer": link.peer.to_string(),
        "handle": link.handle,
        "role": role(link.role),
        "mode": mode,
        "sniff_interval": interval,
        "opened_by_peer": link.opened_by_peer,
        "encrypted": link.key_size.is_some(),
        "key_size": link.key_size,
        "buffers_used": link.buffers_used,
    })
}

fn sync_link_json(link: &SyncLinkState) -> Value {
    json!({
        "peer": link.peer.to_string(),
        "handle": link.handle,
        "type": if link.extended { "esco" } else { "sco" },
        "air_mode": link.air_mode,
        "interval": link.interval,
        "buffers_used": link.buffers_used,
    })
}

fn counters(c: Counters) -> Value {
    json!({
        "commands": c.commands,
        "unknown_commands": c.unknown_commands,
        "events": c.events,
        "acl_from_host": c.acl_from_host,
        "acl_to_host": c.acl_to_host,
        "acl_dropped": c.acl_dropped,
        "acl_completed": c.acl_completed,
        "sco_from_host": c.sco_from_host,
        "sco_to_host": c.sco_to_host,
        "sco_dropped": c.sco_dropped,
        "sco_completed": c.sco_completed,
        "iso_from_host": c.iso_from_host,
        "iso_to_host": c.iso_to_host,
        "iso_dropped": c.iso_dropped,
        "iso_completed": c.iso_completed,
        "iso_late": c.iso_late,
        "pages_unanswered": c.pages_unanswered,
        "host_mistakes": c.host_mistakes,
    })
}

/// What an event says of a note, besides its name
pub fn note(note: &Note) -> Value {
    let mut fields = match &note.what {
        What::Reset => json!({}),
        What::Paging { peer } | What::Paired { peer } => json!({"peer": peer.to_string()}),
        What::PageFailed { peer, status } | What::Authenticated { peer, status } => {
            json!({"peer": peer.to_string(), "status": status})
        }
        What::Connected { peer, handle, role: r } | What::LeConnected { peer, handle, role: r } => {
            json!({"peer": peer.to_string(), "handle": handle, "role": role(*r)})
        }
        What::Disconnected { peer, handle, reason }
        | What::SyncDown { peer, handle, reason }
        | What::LeDisconnected { peer, handle, reason }
        | What::LeStreamDown { peer, handle, reason } => {
            json!({"peer": peer.to_string(), "handle": handle, "reason": reason})
        }
        What::SyncUp { peer, handle, extended, air_mode } => {
            let kind = if *extended { "esco" } else { "sco" };
            json!({"peer": peer.to_string(), "handle": handle, "type": kind, "air_mode": air_mode})
        }
        What::Encryption { peer, on } | What::LeEncryption { peer, on } => {
            json!({"peer": peer.to_string(), "on": on})
        }
        What::LeParameters { peer, parameters: p } => {
            json!({"peer": peer.to_string(), "interval": p.interval, "latency": p.latency, "timeout": p.timeout})
        }
        What::LeStreamUp { peer, handle, group, stream } => {
            json!({"peer": peer.to_string(), "handle": handle, "group": group, "stream": stream})
        }
        What::BigCreated { big, set, streams, sdu_interval, max_sdu, retransmissions, encrypted } => json!({
            "big": big,
            "set": set,
            "streams": streams,
            "sdu_interval": seconds(*sdu_interval),
            "max_sdu": max_sdu,
            "retransmissions": retransmissions,
            "encrypted": encrypted,
        }),
        What::BigEnded { big, reason } => json!({"big": big, "reason": reason}),
        What::LeSduLate { handle, sequence, by, count } => {
            json!({"handle": handle, "sequence": sequence, "by": seconds(*by), "count": count})
        }
        What::LeScanning { on } => json!({"on": on}),
        What::RoleChanged { peer, role: r } => json!({"peer": peer.to_string(), "role": role(*r)}),
        What::Fault { id, name } => json!({"fault": id.0, "kind": name}),
        What::HostMistake(what) => json!({"what": what}),
    };
    fields["controller"] = note.controller.0.into();
    fields["time"] = seconds(note.at);
    fields
}

#[cfg(test)]
mod tests {
    use bt_virtual_controller::Config;

    use super::*;

    fn link() -> Link {
        let mut link = Link::new();
        for address in ["00:A2:D0:00:00:01", "00:A2:D0:00:00:02"] {
            link.add(Config::new(address.parse().unwrap())).unwrap();
        }
        link
    }

    fn say(link: &mut Link, message: Value) -> Result<Value, String> {
        let Value::Object(message) = message else { panic!("not an object") };
        run(link, message["cmd"].as_str().unwrap(), &message)
    }

    #[test]
    fn rules_are_installed_listed_and_removed() {
        let mut l = link();
        let rules = [
            json!({"kind": "no_answer", "opcode": "0x041D"}),
            json!({"kind": "no_outcome", "opcode": 0x080B}),
            json!({"kind": "late_answer", "opcode": "0x080D", "by": 0.5}),
            json!({"kind": "late_outcome", "opcode": "0x0406", "by": 2}),
            json!({"kind": "refused", "opcode": "0x0405", "status": 11, "times": 1}),
            json!({"kind": "late_event", "event": 8, "by": 0.2}),
            json!({"kind": "pages_unanswered", "reported_after": 1, "lasts": 8}),
            json!({"kind": "authentication_collision", "peer": "00:A2:D0:00:00:02"}),
            json!({"kind": "encryption_collision", "peer_encrypts_after": 0.3}),
            json!({"kind": "late_le_event", "subevent": 1, "by": 0.2}),
            json!({"kind": "le_connects_unheard", "times": 2}),
            json!({"kind": "le_connection_lost", "after": 0.05, "reason": "0x3E"}),
            json!({"kind": "le_encryption_fails", "reason": 6, "ends_link": true}),
            json!({"kind": "le_update_refused", "status": "0x3B"}),
            json!({"kind": "le_stream_refused", "stream": 1, "status": "0x1E"}),
            json!({"kind": "le_stream_told_late", "by": 0.5}),
            json!({"kind": "le_stream_never_completes", "stream": 0}),
            json!({"kind": "hang", "lasts": 5, "ends_links": true}),
        ];
        for mut rule in rules {
            rule["cmd"] = "install".into();
            rule["controller"] = "00:A2:D0:00:00:02".into();
            let id = say(&mut l, rule.clone()).unwrap_or_else(|e| panic!("{rule}: {e}"))["fault"].clone();
            let listed = say(&mut l, json!({"cmd": "faults"})).unwrap();
            assert_eq!((&listed[0]["kind"], &listed[0]["controller"]), (&rule["kind"], &json!(1)));
            assert_eq!(say(&mut l, json!({"cmd": "remove", "fault": id})), Ok(json!({"removed": true})));
            assert_eq!(say(&mut l, json!({"cmd": "remove", "fault": id})), Ok(json!({"removed": false})));
        }
    }

    #[test]
    fn wrong_commands_say_what_is_wrong() {
        let mut l = link();
        for (message, error) in [
            (json!({"cmd": "dance"}), "dance: unknown command"),
            (json!({"cmd": "controllers", "all": 1}), "all: unknown argument"),
            (json!({"cmd": "state", "controller": 2}), "controller: expected"),
            (json!({"cmd": "install", "controller": 0, "kind": "tired"}), "tired: unknown fault"),
            (json!({"cmd": "install", "controller": 0, "kind": "no_answer"}), "opcode is missing"),
            (json!({"cmd": "install", "controller": 0, "kind": "hang", "lasts": -1}), "lasts: expected seconds"),
            (json!({"cmd": "install", "controller": 0, "kind": "no_answer", "opcode": 65536}), "opcode: expected"),
        ] {
            let told = say(&mut l, message.clone()).unwrap_err();
            assert!(told.starts_with(error), "{message}: {told}");
        }
    }

    #[test]
    fn the_state_names_the_controllers() {
        let state = say(&mut link(), json!({"cmd": "controllers"})).unwrap();
        assert_eq!(state[1]["address"], "00:A2:D0:00:00:02");
        assert_eq!(state[1]["host"], false);
        assert_eq!((&state[1]["links"], &state[1]["le"]), (&json!([]), &Value::Null));
    }
}
