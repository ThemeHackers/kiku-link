//! The command line.

use std::path::PathBuf;

use crate::codecs::{Codec, SBC_XQ_LEAST_BITPOOL, offered};

pub const USAGE: &str = "\
bluecaster-sink [options]

Measures the audio stream BlueCaster sends over Bluetooth. Run it on a second
PC with Linux, as root. That PC cannot use the adapter for anything else
until you stop the receiver with Ctrl+C.

  --adapter hciN        the Bluetooth adapter to use (default: the first one)
  --codecs CODEC ...    the codecs to offer (default: all): ldac aptxhd aptxll
                        aptx opus aac sbcxq sbc faststream
  --mtu BYTES           the L2CAP MTU for audio, 48-65535 (default 1005; LDAC
                        needs 679)
  --packet-types all|br br: basic rate only, no EDR (default: all)
  --sbc-max-bitpool N   the highest SBC bitpool, 2-250 (default 53)
  --buffer MS           the playout buffer of the modelled headphones (default 200)
  --bind ADDRESS        the network address for statistics and discovery
                        (default 0.0.0.0)
  --port N              the TCP and UDP port to use (default 51201)
  --csv FILE            adds a row of statistics to this file every second
  --wav PREFIX          writes the decoded audio to PREFIX_<stream>_<codec>.wav
  --capture FILE.pklg   records the HCI traffic, including addresses and keys
  --name NAME           the Bluetooth name (default: BlueCaster Sink (<host name>))
  --keys FILE           where pairings are kept (default: bluecaster_sink_keys.json
                        next to this program)
  --no-discoverable     hides the receiver from Bluetooth searches
  --transport tcp:HOST:PORT
                        uses a virtual adapter of bluecaster-emu (for tests)
  --verbose             also shows Bluetooth problems";

pub const DEFAULT_PORT: u16 = 51201;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub adapter: Option<String>,
    /// The address of a virtual adapter
    pub transport: Option<String>,
    pub codecs: Vec<Codec>,
    pub mtu: u16,
    pub basic_rate: bool,
    pub sbc_max_bitpool: u8,
    pub buffer_ms: u32,
    pub bind: String,
    pub port: u16,
    pub csv: Option<PathBuf>,
    pub wav: Option<PathBuf>,
    pub capture: Option<PathBuf>,
    pub name: Option<String>,
    pub keys: Option<PathBuf>,
    pub discoverable: bool,
    pub verbose: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            adapter: None,
            transport: None,
            codecs: Codec::ALL.into(),
            mtu: 1005,
            basic_rate: false,
            sbc_max_bitpool: 53,
            buffer_ms: 200,
            bind: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            csv: None,
            wav: None,
            capture: None,
            name: None,
            keys: None,
            discoverable: true,
            verbose: false,
        }
    }
}

fn number<T: TryFrom<u32>>(name: &str, value: &str, least: u32, most: u32) -> Result<T, String> {
    let wrong = || format!("{name}: expected a number from {least} to {most}, got {value}");
    let number = value.parse().ok().filter(|n| (least..=most).contains(n)).ok_or_else(wrong)?;
    T::try_from(number).map_err(|_| wrong())
}

/// None: the usage was asked for
pub fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut parsed = Args::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        // --name VALUE or --name=VALUE
        let (name, mut given) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name.to_string(), Some(value.to_string())),
            _ => (arg, None),
        };
        let mut value = || given.take().or_else(|| args.next()).ok_or_else(|| format!("{name}: missing value"));
        match name.as_str() {
            "--help" | "-h" => return Ok(None),
            "--adapter" => parsed.adapter = Some(value()?),
            "--transport" => {
                let transport = value()?;
                let address = transport.strip_prefix("tcp:").or_else(|| transport.strip_prefix("tcp-client:"));
                parsed.transport = Some(address.ok_or(format!("{transport}: expected tcp:HOST:PORT"))?.into());
            }
            "--codecs" => {
                let mut names = vec![value()?];
                while let Some(more) = args.next_if(|a| !a.starts_with('-')) {
                    names.push(more);
                }
                let codec = |n: &String| Codec::named(n).ok_or_else(|| format!("--codecs: unknown codec {n}"));
                parsed.codecs = names.iter().map(codec).collect::<Result<_, _>>()?;
            }
            "--mtu" => parsed.mtu = number(&name, &value()?, 48, 65535)?,
            "--packet-types" => {
                parsed.basic_rate = match value()?.as_str() {
                    "all" => false,
                    "br" => true,
                    other => return Err(format!("--packet-types: expected all or br, got {other}")),
                }
            }
            "--sbc-max-bitpool" => parsed.sbc_max_bitpool = number(&name, &value()?, 2, 250)?,
            "--buffer" => parsed.buffer_ms = number(&name, &value()?, 1, 60_000)?,
            "--bind" => parsed.bind = value()?,
            "--port" => parsed.port = number(&name, &value()?, 0, 65535)?,
            "--csv" => parsed.csv = Some(value()?.into()),
            "--wav" => parsed.wav = Some(value()?.into()),
            "--capture" => parsed.capture = Some(value()?.into()),
            "--name" => parsed.name = Some(value()?),
            "--keys" => parsed.keys = Some(value()?.into()),
            "--no-discoverable" => parsed.discoverable = false,
            "--verbose" => parsed.verbose = true,
            _ => return Err(format!("{name}: unknown option")),
        }
        if given.is_some() {
            return Err(format!("{name} does not take a value"));
        }
    }
    let offered = offered(&parsed.codecs, parsed.sbc_max_bitpool);
    if parsed.codecs.contains(&Codec::SbcXq) && !offered.contains(&Codec::SbcXq) {
        eprintln!("SBC XQ is not offered: it needs --sbc-max-bitpool {SBC_XQ_LEAST_BITPOOL} or more");
    }
    parsed.codecs = offered;
    if parsed.codecs.is_empty() { Err("no codec left to offer".into()) } else { Ok(Some(parsed)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Result<Option<Args>, String> {
        parse(text.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_are_read() {
        assert_eq!(of(""), Ok(Some(Args::default())));
        assert_eq!(of("--mtu 679 --help"), Ok(None));
        let args = of("--codecs sbc LDAC --mtu=679 --packet-types br --port 0 --no-discoverable").unwrap().unwrap();
        assert_eq!((args.codecs, args.mtu, args.basic_rate), (vec![Codec::Sbc, Codec::Ldac], 679, true));
        assert_eq!((args.port, args.discoverable), (0, false));
        for transport in ["tcp:127.0.0.1:9002", "tcp-client:127.0.0.1:9002"] {
            let args = of(&format!("--transport {transport}")).unwrap().unwrap();
            assert_eq!(args.transport.as_deref(), Some("127.0.0.1:9002"));
        }
    }

    #[test]
    fn wrong_options_are_told() {
        for wrong in [
            "--mtu 47",
            "--mtu 65536",
            "--sbc-max-bitpool 1",
            "--codecs lc3",
            "--codecs",
            "--transport usb:0",
            "--verbose=1",
            "--packet-types edr",
            "--mto 1",
            "stray",
            "--codecs sbcxq --sbc-max-bitpool 42",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_low_bitpool_leaves_out_sbc_xq() {
        let args = of("--sbc-max-bitpool 42").unwrap().unwrap();
        assert!(!args.codecs.contains(&Codec::SbcXq) && args.codecs.contains(&Codec::Sbc));
    }
}
