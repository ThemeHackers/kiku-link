use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use bt_virtual_controller::{BdAddr, LeConfig};

pub const USAGE: &str = "\
bluecaster-emu --controller PORT ADDRESS [--capture FILE] [--secure-connections]
               [--le | --le-legacy] [--le-buffers BYTES PACKETS]
               [--le-iso-buffers BYTES PACKETS] [--le-iso-delay MS] [--controller ...]
               [--control [HOST:]PORT] [--token TOKEN]

  --controller PORT ADDRESS   a virtual adapter with this Bluetooth address, served on 127.0.0.1:PORT (0: any free port)
  --capture FILE              writes the preceding adapter's HCI traffic to a .pklg file, including addresses and keys
  --secure-connections        the preceding adapter supports Secure Connections on BR/EDR
  --le                        the preceding adapter also supports Bluetooth LE, including extended advertising
  --le-legacy                 like --le, but without extended advertising
  --le-buffers BYTES PACKETS  the preceding adapter's buffers for LE data (0 0: shared with BR/EDR; default: 251 8)
  --le-iso-buffers BYTES PACKETS
                              the preceding adapter carries LE Audio streams and has these buffers for them
  --le-iso-delay MS           the preceding adapter frees such a buffer this long after it sent the data (default: 0)
  --control [HOST:]PORT       serves the control channel at this address (0: any free port)
  --token TOKEN               the token control clients must send (or set BLUECASTER_EMU_TOKEN); required unless HOST is
                              this PC

Prints READY and the ports in use once hosts can connect.";

const TOKEN_VARIABLE: &str = "BLUECASTER_EMU_TOKEN";
const MIN_TOKEN: usize = 12;

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub controllers: Vec<Controller>,
    pub control: Option<SocketAddr>,
    pub token: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Controller {
    pub port: u16,
    pub address: BdAddr,
    pub capture: Option<PathBuf>,
    pub secure_connections: bool,
    pub le: Option<LeConfig>,
}

/// None: the usage was asked for
pub fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut args = args;
    let mut parsed = Args { controllers: Vec::new(), control: None, token: std::env::var(TOKEN_VARIABLE).ok() };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--controller" => {
                let (port, address) = (value()?, value()?);
                let port = port.parse().map_err(|_| format!("{port}: not a port"))?;
                let address = address.parse()?;
                parsed.controllers.push(Controller {
                    port,
                    address,
                    capture: None,
                    secure_connections: false,
                    le: None,
                });
            }
            "--control" => parsed.control = Some(control_address(&value()?)?),
            "--token" => parsed.token = Some(value()?),
            "--capture"
            | "--secure-connections"
            | "--le"
            | "--le-legacy"
            | "--le-buffers"
            | "--le-iso-buffers"
            | "--le-iso-delay" => {
                let last =
                    parsed.controllers.last_mut().ok_or_else(|| format!("{arg} belongs after a --controller"))?;
                match arg.as_str() {
                    "--capture" => last.capture = Some(value()?.into()),
                    "--secure-connections" => last.secure_connections = true,
                    "--le" => _ = last.le.get_or_insert_default(),
                    "--le-legacy" => last.le.get_or_insert_default().extended_advertising = false,
                    "--le-iso-buffers" => {
                        let (bytes, packets) = (value()?, value()?);
                        let numbers = (bytes.parse().ok(), packets.parse().ok());
                        let (Some(length @ 1..), Some(count @ 1..)) = numbers else {
                            return Err(format!("--le-iso-buffers {bytes} {packets}: two numbers above 0"));
                        };
                        last.le.get_or_insert_default().iso_buffers = Some((length, count));
                    }
                    "--le-iso-delay" => {
                        let ms = value()?;
                        let after = ms.parse().map_err(|_| format!("--le-iso-delay {ms}: not a number"))?;
                        last.le.get_or_insert_default().iso_completes_after = Duration::from_millis(after);
                    }
                    _ => {
                        let (bytes, packets) = (value()?, value()?);
                        last.le.get_or_insert_default().buffers = le_buffers(&bytes, &packets)?;
                    }
                }
            }
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if parsed.controllers.is_empty() {
        return Err("no --controller given".into());
    }
    if parsed.token.as_ref().is_some_and(|t| t.len() < MIN_TOKEN) {
        return Err(format!("the token is too short: use {MIN_TOKEN} characters or more"));
    }
    match parsed.control {
        Some(address) if !address.ip().is_loopback() && parsed.token.is_none() => {
            Err(format!("a control channel on {} needs a token (--token or {TOKEN_VARIABLE})", address.ip()))
        }
        _ => Ok(Some(parsed)),
    }
}

/// None: shared with BR/EDR
fn le_buffers(bytes: &str, packets: &str) -> Result<Option<(u16, u8)>, String> {
    match (bytes.parse(), packets.parse()) {
        (Ok(0), Ok(0)) => Ok(None),
        // The shortest an LE controller may have (Core Vol 4 Part E, 7.8.2)
        (Ok(bytes), Ok(packets)) if bytes >= 27 && packets > 0 => Ok(Some((bytes, packets))),
        _ => Err(format!("--le-buffers {bytes} {packets}: 27 bytes and 1 packet at least, or 0 0")),
    }
}

fn control_address(text: &str) -> Result<SocketAddr, String> {
    if let Ok(port) = text.parse() {
        return Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }
    let text = text.replacen("localhost:", "127.0.0.1:", 1);
    text.parse().map_err(|_| format!("{text}: neither a port nor an IP address and a port"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Result<Option<Args>, String> {
        parse(text.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_belong_to_the_controller_before_them() {
        let args = of("--controller 9001 00:A2:D0:00:00:01 --controller 0 00:A2:D0:00:00:04 --capture b.pklg \
                       --secure-connections --control 9100")
        .unwrap()
        .unwrap();
        assert_eq!(args.controllers[0].capture, None);
        assert!(!args.controllers[0].secure_connections);
        assert_eq!(args.controllers[1].capture, Some("b.pklg".into()));
        assert!(args.controllers[1].secure_connections);
        assert_eq!(args.control, Some("127.0.0.1:9100".parse().unwrap()));
    }

    #[test]
    fn le_is_asked_for() {
        let le = |options: &str| {
            let args = of(&format!("--controller 0 00:A2:D0:00:00:01 {options}"))?.unwrap();
            Ok::<_, String>(args.controllers[0].le.clone())
        };
        assert_eq!(le(""), Ok(None));
        assert_eq!(le("--le"), Ok(Some(LeConfig::default())));
        let legacy = LeConfig { extended_advertising: false, buffers: Some((27, 4)), ..LeConfig::default() };
        assert_eq!(le("--le-legacy --le-buffers 27 4"), Ok(Some(legacy)));
        assert_eq!(le("--le --le-buffers 0 0").unwrap().unwrap().buffers, None);
        assert_eq!(le("--le --le-iso-buffers 960 24").unwrap().unwrap().iso_buffers, Some((960, 24)));
        assert_eq!(le("--le --le-iso-delay 40").unwrap().unwrap().iso_completes_after, Duration::from_millis(40));
        assert!(le("--le-iso-delay -1").is_err());
        assert!(le("--le-iso-buffers 0 24").is_err());
        assert!(le("--le-buffers 26 1").is_err());
        assert!(le("--le-buffers 27").is_err());
    }

    #[test]
    fn only_this_pc_controls_it_without_a_token() {
        let begin = "--controller 0 00:A2:D0:00:00:01 --control";
        assert!(of(&format!("{begin} localhost:0")).is_ok());
        assert!(of(&format!("{begin} [::1]:0")).is_ok());
        assert!(of(&format!("{begin} 0.0.0.0:0")).is_err());
        assert!(of(&format!("{begin} 0.0.0.0:0 --token short")).is_err());
        assert!(of(&format!("{begin} 0.0.0.0:0 --token long-enough-token")).is_ok());
    }

    #[test]
    fn wrong_arguments_are_told() {
        for wrong in ["", "--capture x", "--controller 9001", "--controller x 00:A2:D0:00:00:01", "--other"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
        assert_eq!(of("--help"), Ok(None));
    }
}
