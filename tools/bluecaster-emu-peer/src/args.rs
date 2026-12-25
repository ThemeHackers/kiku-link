use std::path::PathBuf;

use bluecaster_emu_host::{Address, IoCapability, PairingRules};

pub const USAGE: &str = "\
bluecaster-emu-peer --transport tcp:HOST:PORT|usbip:HOST:PORT [options]

  --transport tcp:HOST:PORT    a virtual adapter of bluecaster-emu
  --transport usbip:HOST:PORT  the virtual adapter BlueCaster shares its own through (--shared-radio-emu); the peer
                               stands in for the operating system
  --pc ADDRESS                 the device under test, for commands that name no address
  --name NAME                  the name others see
  --le-name NAME               the name in LE advertisements
  --pairing just-works|keyboard|passkey
                               no keys and no display (default), a keyboard, or a keyboard that asks for a passkey
  --listen ADDRESS             address for commands (default: 127.0.0.1); any other than this PC needs a token
  --control-port PORT          port for commands (default: 9021; 0: any free port)
  --token TOKEN                the token clients must send (or set BLUECASTER_PEER_TOKEN)
  --files DIR                  the only directory files are received into and sent from
                               (default: tools/emu/out/debug-peer)
  --keys FILE                  keeps the pairing keys in this file (default: forgets them)
  --capture FILE               writes the peer's HCI traffic to a .pklg file, including addresses and keys
  --broker-trace FILE          BlueCaster's --shared-radio-trace file, for the command \"broker\"

Prints READY once it takes commands, then one line per event. docs/debug-peer.md describes the commands.";

pub const TOKEN_VARIABLE: &str = "BLUECASTER_PEER_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Tcp(String),
    UsbIp(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub transport: String,
    pub link: Link,
    pub pc: Option<Address>,
    pub name: String,
    pub le_name: String,
    pub pairing: PairingRules,
    pub listen: String,
    pub control_port: u16,
    pub token: Option<String>,
    pub files: PathBuf,
    pub keys: Option<PathBuf>,
    pub capture: Option<PathBuf>,
    pub broker_trace: Option<PathBuf>,
}

/// None: the usage was asked for
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        transport: String::new(),
        link: Link::Tcp(String::new()),
        pc: None,
        name: "BlueCaster Debug Peer".into(),
        le_name: "BC Debug Peer".into(),
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        listen: "127.0.0.1".into(),
        control_port: 9021,
        token: std::env::var(TOKEN_VARIABLE).ok(),
        files: ["tools", "emu", "out", "debug-peer"].iter().collect(),
        keys: None,
        capture: None,
        broker_trace: None,
    };
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--help" | "-h") {
            return Ok(None);
        }
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--transport" => {
                parsed.transport = value()?;
                parsed.link = match parsed.transport.split_once(':') {
                    // As the Python peer calls it
                    Some(("tcp" | "tcp-client", address)) => Link::Tcp(address.into()),
                    Some(("usbip", address)) => Link::UsbIp(address.into()),
                    _ => return Err(format!("{}: expected tcp:HOST:PORT or usbip:HOST:PORT", parsed.transport)),
                };
            }
            "--pc" => parsed.pc = Some(value()?.parse()?),
            "--name" => parsed.name = name(value()?, 200)?,
            // What fits into an advertisement beside the rest
            "--le-name" => parsed.le_name = name(value()?, 18)?,
            "--pairing" => {
                let (io, protected) = match value()?.as_str() {
                    "just-works" => (IoCapability::NoInputNoOutput, false),
                    "keyboard" => (IoCapability::KeyboardOnly, false),
                    "passkey" => (IoCapability::KeyboardOnly, true),
                    other => return Err(format!("--pairing {other}: expected just-works, keyboard or passkey")),
                };
                parsed.pairing = PairingRules { io, protected, bonding: true };
            }
            "--listen" => parsed.listen = value()?,
            "--control-port" => {
                let port = value()?;
                parsed.control_port = port.parse().map_err(|_| format!("{port}: not a port"))?;
            }
            "--token" => parsed.token = Some(value()?),
            "--files" => parsed.files = value()?.into(),
            "--keys" => parsed.keys = Some(value()?.into()),
            "--capture" => parsed.capture = Some(value()?.into()),
            "--broker-trace" => parsed.broker_trace = Some(value()?.into()),
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if parsed.transport.is_empty() {
        return Err("no --transport given".into());
    }
    crate::control::check_listen(&parsed.listen, parsed.token.as_deref())?;
    Ok(Some(parsed))
}

fn name(name: String, most: usize) -> Result<String, String> {
    if name.len() <= most { Ok(name) } else { Err(format!("{name}: longer than {most} bytes")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Result<Option<Args>, String> {
        parse(text.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn transports_are_told_apart() {
        let link = |text: &str| of(text).map(|a| a.unwrap().link);
        assert_eq!(link("--transport tcp:127.0.0.1:9002"), Ok(Link::Tcp("127.0.0.1:9002".into())));
        assert_eq!(link("--transport tcp-client:[::1]:1"), Ok(Link::Tcp("[::1]:1".into())));
        assert_eq!(link("--transport usbip:127.0.0.1:3240"), Ok(Link::UsbIp("127.0.0.1:3240".into())));
        assert!(link("--transport usb:0").is_err());
        assert!(of("").is_err());
        assert_eq!(of("--help"), Ok(None));
    }

    #[test]
    fn options_are_read() {
        let args =
            of("--transport tcp:x:1 --pairing passkey --pc 00:A2:D0:00:00:01 --control-port 0").unwrap().unwrap();
        assert!(args.pairing.protected);
        assert_eq!(args.pc.unwrap().to_string(), "00:A2:D0:00:00:01");
        assert_eq!(args.control_port, 0);
        for wrong in ["--pairing pin", "--pc 1", "--control-port x", "--listen 0.0.0.0", "--other", "--files"] {
            assert!(of(&format!("--transport tcp:x:1 {wrong}")).is_err(), "{wrong}");
        }
    }
}
