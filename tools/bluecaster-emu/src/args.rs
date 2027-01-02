use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use bt_virtual_controller::{BdAddr, LeConfig};

use crate::impairment::Radio;

pub const USAGE: &str = "\
bluecaster-emu --controller [HOST:]PORT|vhci ADDRESS [--capture FILE] [--secure-connections]
               [--le | --le-legacy] [--le-buffers BYTES PACKETS]
               [--le-iso-buffers BYTES PACKETS] [--le-iso-delay MS] [--company ID]
               [--link-quality N] [--sco-buffers BYTES PACKETS] [--sco-clock-ppm N]
               [--first-answer-delay MS]
               [--drop PERCENT] [--stall MS/SECONDS] [--silent-links N] [--detach-after SECONDS]
               [--incoming-rate N]
               [--controller ...] [--control [HOST:]PORT] [--token TOKEN]

  --controller [HOST:]PORT ADDRESS
                              a virtual adapter with this Bluetooth address, served at this address (default: only for
                              this PC; 0: any free port)
  --controller vhci ADDRESS   a virtual adapter for this Linux system itself, which must allow it (/dev/vhci, root)
  --capture FILE              writes the preceding adapter's HCI traffic to a .pklg file, including addresses and keys
  --secure-connections        the preceding adapter supports Secure Connections on BR/EDR
  --le                        the preceding adapter also supports Bluetooth LE, including extended advertising
  --le-legacy                 like --le, but without extended advertising
  --le-buffers BYTES PACKETS  the preceding adapter's buffers for LE data (0 0: shared with BR/EDR; default: 251 8)
  --le-iso-buffers BYTES PACKETS
                              the preceding adapter carries LE Audio streams and has these buffers for them
  --le-iso-delay MS           the preceding adapter frees such a buffer this long after it sent the data (default: 0)
  --company ID                the maker of the preceding adapter's chip, as its Bluetooth company number (default: 0xFFFF)
  --link-quality N            the link quality the preceding adapter reports, 0 to 255 (default: 255)
  --sco-buffers BYTES PACKETS the preceding adapter carries voice (SCO and eSCO) and has these buffers for it
  --sco-clock-ppm N           voice passes this much faster than by this PC's clock, in millionths (default: 0)
  --first-answer-delay MS     the preceding adapter answers the first command of its host this late, and what the host
                              sends meanwhile right after it (default: 0)
  --drop PERCENT              this share of the media packets does not reach the preceding adapter's host
  --stall MS/SECONDS          media packets for it wait for MS milliseconds every SECONDS seconds, then come at once
  --silent-links N            nothing reaches it on the first N connections
  --detach-after SECONDS      the first connection with media ends after this much of it, and only its sender is told
  --incoming-rate N           on connections the other side opened, its host gets rid of only N packets a second
  --control [HOST:]PORT       serves the control channel at this address (0: any free port)
  --token TOKEN               the token control clients must send (or set BLUECASTER_EMU_TOKEN); required unless HOST is
                              this PC

Prints READY and the ports in use once hosts can connect.";

const TOKEN_VARIABLE: &str = "BLUECASTER_EMU_TOKEN";
const MIN_TOKEN: usize = 12;

#[derive(Debug, PartialEq)]
pub struct Args {
    pub controllers: Vec<Controller>,
    pub control: Option<SocketAddr>,
    pub token: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Controller {
    pub place: Place,
    pub address: BdAddr,
    pub capture: Option<PathBuf>,
    pub secure_connections: bool,
    pub le: Option<LeConfig>,
    pub company: Option<u16>,
    pub link_quality: Option<u8>,
    pub sco: Option<(u8, u16)>,
    pub sco_clock_ppm: i32,
    pub first_answer_after: Duration,
    pub radio: Radio,
}

/// Where an adapter's host is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Tcp(SocketAddr),
    /// The Linux system this runs on
    System,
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
                let place = if port == "vhci" { Place::System } else { Place::Tcp(local_address(&port)?) };
                let address = address.parse()?;
                parsed.controllers.push(Controller {
                    place,
                    address,
                    capture: None,
                    secure_connections: false,
                    le: None,
                    company: None,
                    link_quality: None,
                    sco: None,
                    sco_clock_ppm: 0,
                    first_answer_after: Duration::ZERO,
                    radio: Radio::default(),
                });
            }
            "--control" => parsed.control = Some(local_address(&value()?)?),
            "--token" => parsed.token = Some(value()?),
            "--capture"
            | "--secure-connections"
            | "--le"
            | "--le-legacy"
            | "--le-buffers"
            | "--le-iso-buffers"
            | "--le-iso-delay"
            | "--company"
            | "--link-quality"
            | "--sco-buffers"
            | "--sco-clock-ppm"
            | "--first-answer-delay"
            | "--drop"
            | "--stall"
            | "--silent-links"
            | "--detach-after"
            | "--incoming-rate" => {
                let last =
                    parsed.controllers.last_mut().ok_or_else(|| format!("{arg} belongs after a --controller"))?;
                match arg.as_str() {
                    "--capture" => last.capture = Some(value()?.into()),
                    "--secure-connections" => last.secure_connections = true,
                    "--company" => {
                        let id = value()?;
                        let number = match id.strip_prefix("0x") {
                            Some(digits) => u16::from_str_radix(digits, 16).ok(),
                            None => id.parse().ok(),
                        };
                        last.company = Some(number.ok_or_else(|| format!("--company {id}: not a company number"))?);
                    }
                    "--link-quality" => {
                        let quality = value()?;
                        let number = quality.parse().map_err(|_| format!("--link-quality {quality}: not 0 to 255"))?;
                        last.link_quality = Some(number);
                    }
                    "--sco-buffers" => {
                        let (bytes, packets) = (value()?, value()?);
                        let numbers = (bytes.parse().ok(), packets.parse().ok());
                        let (Some(length @ 1..), Some(count @ 1..)) = numbers else {
                            return Err(format!("--sco-buffers {bytes} {packets}: 1 to 255, and a number above 0"));
                        };
                        last.sco = Some((length, count));
                    }
                    "--sco-clock-ppm" => {
                        let text = value()?;
                        let ppm = text.parse().ok().filter(|ppm: &i32| ppm.abs() <= 10_000);
                        last.sco_clock_ppm =
                            ppm.ok_or_else(|| format!("--sco-clock-ppm {text}: not -10000 to 10000"))?;
                    }
                    "--first-answer-delay" => {
                        let ms = value()?;
                        let after = ms.parse().map_err(|_| format!("--first-answer-delay {ms}: not a number"))?;
                        last.first_answer_after = Duration::from_millis(after);
                    }
                    "--drop" => {
                        let percent = value()?;
                        let share = percent.parse::<f64>().ok().filter(|p| (0.0..=100.0).contains(p));
                        last.radio.drop = share.ok_or_else(|| format!("--drop {percent}: not 0 to 100"))? / 100.0;
                    }
                    "--stall" => {
                        let text = value()?;
                        let parts = text.split_once('/').and_then(|(ms, s)| Some((ms.parse().ok()?, seconds(s)?)));
                        let parts = parts.map(|(ms, period)| (Duration::from_millis(ms), period));
                        let parts = parts.filter(|(hold, period)| hold <= period);
                        last.radio.stall =
                            Some(parts.ok_or_else(|| format!("--stall {text}: expected MS/SECONDS, such as 300/5"))?);
                    }
                    "--silent-links" => {
                        let count = value()?;
                        last.radio.silent_links =
                            count.parse().map_err(|_| format!("--silent-links {count}: not a number"))?;
                    }
                    "--detach-after" => {
                        let after = value()?;
                        last.radio.detach_after =
                            Some(seconds(&after).ok_or_else(|| format!("--detach-after {after}: not a time"))?);
                    }
                    "--incoming-rate" => {
                        let rate = value()?;
                        let number = rate.parse().ok().filter(|n| (1..=1000).contains(n));
                        let number: u32 = number.ok_or_else(|| format!("--incoming-rate {rate}: not 1 to 1000"))?;
                        last.radio.incoming_pace = Some(Duration::from_secs(1) / number);
                    }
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

/// A time above 0
fn seconds(text: &str) -> Option<Duration> {
    Duration::try_from_secs_f64(text.parse().ok()?).ok().filter(|time| !time.is_zero())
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

fn local_address(text: &str) -> Result<SocketAddr, String> {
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
    fn the_chip_can_be_named() {
        let args = of("--controller 0 00:A2:D0:00:00:01 --company 0x0094 --link-quality 230").unwrap().unwrap();
        assert_eq!((args.controllers[0].company, args.controllers[0].link_quality), (Some(0x94), Some(230)));
        for wrong in ["--company x", "--link-quality 256", "--company"] {
            assert!(of(&format!("--controller 0 00:A2:D0:00:00:01 {wrong}")).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_slow_start_is_asked_for() {
        let after = |options: &str| {
            let args = of(&format!("--controller 0 00:A2:D0:00:00:01 {options}"))?.unwrap();
            Ok::<_, String>(args.controllers[0].first_answer_after)
        };
        assert_eq!(after(""), Ok(Duration::ZERO));
        assert_eq!(after("--first-answer-delay 250"), Ok(Duration::from_millis(250)));
        assert!(after("--first-answer-delay -1").is_err());
        assert!(after("--first-answer-delay").is_err());
    }

    #[test]
    fn voice_is_asked_for() {
        let sco = |options: &str| Ok::<_, String>(of(options)?.unwrap().controllers[0].sco);
        let one = "--controller 0 00:A2:D0:00:00:01";
        assert_eq!(sco(one), Ok(None));
        assert_eq!(sco(&format!("{one} --sco-buffers 60 8")), Ok(Some((60, 8))));
        for wrong in ["256 8", "60 0", "0 8", "60"] {
            assert!(sco(&format!("{one} --sco-buffers {wrong}")).is_err(), "{wrong}");
        }
        let clock = |ppm: &str| {
            let args = of(&format!("{one} --sco-clock-ppm {ppm}"))?;
            Ok::<_, String>(args.unwrap().controllers[0].sco_clock_ppm)
        };
        assert_eq!(clock("-2000"), Ok(-2000));
        assert!(clock("20000").is_err() && clock("fast").is_err());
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
    fn an_adapter_is_for_a_program_or_the_system() {
        let place = |text: &str| Ok::<_, String>(of(&format!("--controller {text} 00:A2:D0:00:00:03"))?.unwrap());
        let tcp = |text: &str| Place::Tcp(text.parse().unwrap());
        assert_eq!(place("9001").unwrap().controllers[0].place, tcp("127.0.0.1:9001"));
        assert_eq!(place("0.0.0.0:9001").unwrap().controllers[0].place, tcp("0.0.0.0:9001"));
        assert_eq!(place("vhci").unwrap().controllers[0].place, Place::System);
        assert!(place("somewhere").is_err());
    }

    #[test]
    fn the_radio_can_be_bad() {
        let radio = |options: &str| {
            let args = of(&format!("--controller vhci 00:A2:D0:00:00:03 {options}"))?.unwrap();
            Ok::<_, String>(args.controllers[0].radio.clone())
        };
        let ms = Duration::from_millis;
        let all = "--drop 2.5 --stall 400/6 --silent-links 2 --detach-after 1.5 --incoming-rate 80";
        let wanted = Radio {
            drop: 0.025,
            stall: Some((ms(400), ms(6000))),
            silent_links: 2,
            detach_after: Some(ms(1500)),
            incoming_pace: Some(ms(12) + Duration::from_micros(500)),
        };
        assert_eq!(radio(all), Ok(wanted));
        for wrong in [
            "--drop 101",
            "--drop x",
            "--stall 400",
            "--stall 7000/6",
            "--stall 0/0",
            "--detach-after 0",
            "--incoming-rate 0",
        ] {
            assert!(radio(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn wrong_arguments_are_told() {
        for wrong in ["", "--capture x", "--controller 9001", "--controller x 00:A2:D0:00:00:01", "--other"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
        assert_eq!(of("--help"), Ok(None));
    }
}
