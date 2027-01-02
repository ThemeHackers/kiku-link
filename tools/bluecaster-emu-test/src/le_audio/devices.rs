//! The devices of a case and what their adapters do, from their
//! options in the table of cases.

use serde_json::{Value, json};

use super::{Layout, scripts};

/// The adapter of a device
pub const ADAPTER: &str = "--le --le-iso-buffers 960 24";
const ADDRESSES: [&str; 2] = ["00:A2:D0:00:00:12", "00:A2:D0:00:00:13"];
/// "Connection rejected": a stream the adapter does not make
const REJECTED: u8 = 0x1E;
/// How many buffers an adapter has if only their length is given
const BUFFERS: &str = "24";
const LENGTH: &str = "960";

#[derive(Debug, PartialEq)]
pub struct Device {
    pub address: &'static str,
    /// What it says it plays: 1 left, 2 right
    pub locations: u32,
    /// For `bluecaster-emu-le-headset`
    pub args: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Setup {
    /// The options of BlueCaster's adapter
    pub adapter: String,
    /// What goes wrong at BlueCaster's adapter, as commands
    pub faults: Vec<Value>,
    pub devices: Vec<Device>,
}

fn devices(layout: Layout) -> Vec<Device> {
    let device = |address, name: &str, locations: u32, endpoints: &str, channels: &str| {
        let args =
            ["--name", name, "--locations", &locations.to_string(), "--endpoints", endpoints, "--channels", channels];
        Device { address, locations, args: args.map(String::from).into() }
    };
    let [first, second] = ADDRESSES;
    match layout {
        Layout::Stereo => vec![device(first, "BlueCaster LE", 3, "2", "1,2")],
        Layout::TwoAse => vec![device(first, "BlueCaster LE", 3, "2", "1")],
        Layout::Earbuds => {
            vec![device(first, "BlueCaster LE L", 1, "1", "1"), device(second, "BlueCaster LE R", 2, "1", "1")]
        }
        Layout::Mono => vec![device(first, "BlueCaster LE M", 0, "1", "1")],
    }
}

/// `VALUE@N`: for the device N, counted from 0
fn at(text: &str, usual: usize) -> Result<(&str, usize), String> {
    match text.split_once('@') {
        None => Ok((text, usual)),
        Some((value, to)) => to.parse().map(|to| (value, to)).map_err(|_| format!("{text}: no device")),
    }
}

/// An unknown argument is an error: a case must not pass without what it is
/// about
pub fn setup(layout: Layout, args: &[&str]) -> Result<Setup, String> {
    let mut devices = devices(layout);
    let count = devices.len();
    let mut faults = Vec::new();
    let (mut length, mut buffers) = (LENGTH, Some(BUFFERS));
    let mut delay = None;
    // Which devices have a microphone, and its frequencies
    let (mut microphones, mut rates) = (Vec::new(), "16000,32000");
    let (mut media, mut media_again) = (None::<scripts::Media>, false);
    let mut calls = None;
    let mut fault = |kind: &str, more: Value| {
        let mut command = json!({"cmd": "install", "controller": 0, "kind": kind});
        for (name, value) in more.as_object().into_iter().flatten() {
            command[name] = value.clone();
        }
        faults.push(command);
    };
    let mut args = args.iter().peekable();
    while let Some(&arg) = args.next() {
        let mut value = || args.next().copied().ok_or_else(|| format!("{arg}: a value is missing"));
        let number = |text: &str| text.parse::<f64>().map_err(|_| format!("{arg} {text}: not a number"));
        let mut give = |to: usize, more: &[&str]| {
            let device = devices.get_mut(to).ok_or(format!("{arg}: there is no device {}", to + 1))?;
            device.args.extend(more.iter().map(|a| a.to_string()));
            Ok::<(), String>(())
        };

        match arg {
            "--csip-ranks" | "--vcp-volume" | "--bas" => {
                let option = match arg {
                    "--csip-ranks" => "--set-rank",
                    "--vcp-volume" => "--volume",
                    _ => "--battery",
                };
                // One each; the last one for those left over
                let values: Vec<&str> = value()?.split(',').collect();
                for i in 0..count {
                    give(i, &[option, values[i.min(values.len() - 1)]])?;
                }
                continue;
            }
            "--csip-missing" => {
                give(1, &["--out-of-range"])?;
                continue;
            }
            "--csip-lock-deny" => {
                let (times, to) = at(value()?, 1)?;
                give(to, &["--set-lock-denied", times])?;
                continue;
            }
            "--csip-change" => {
                // All of them, unless one is named
                let given = value()?;
                let (change, to) = at(given, usize::MAX)?;
                for i in (0..count).filter(|i| to == usize::MAX || to == *i) {
                    give(i, &["--set-change", change])?;
                }
                continue;
            }
            "--vcp-press" | "--vcp-press-on-write" | "--vcp-press-before-write" => {
                let option = match arg {
                    "--vcp-press" => "--press",
                    "--vcp-press-on-write" => "--press-after-write",
                    _ => "--press-before-write",
                };
                let (press, to) = at(value()?, 0)?;
                give(to, &[option, press])?;
                continue;
            }
            "--mcp-mtu" => {
                give(0, &["--att-mtu", value()?])?;
                continue;
            }
            "--gatt-change" => {
                give(0, &["--services-change"])?;
                continue;
            }
            _ => {}
        }
        let mut every =
            |more: &[&str]| devices.iter_mut().for_each(|d| d.args.extend(more.iter().map(|a| a.to_string())));
        match arg {
            "--csip-set" => {
                every(&["--set", value()?]);
                for (i, device) in devices.iter_mut().enumerate() {
                    device.args.extend(["--set-rank".to_string(), (i + 1).to_string()]);
                }
            }
            "--csip-no-lock" => every(&["--set-no-lock"]),
            "--csip-no-rsi" => every(&["--set-not-shown"]),
            // The volume says it
            "--vcp" => {}
            "--vcp-muted" => every(&["--muted"]),
            "--vcp-bump-counter" => every(&["--volume-counter-jumps", value()?]),
            "--mcp-client" => media = Some(media.unwrap_or_default()),
            "--mcp-check-db-hash" => media.get_or_insert_default().hash = true,
            "--mcp-unsubscribed-write" => media.get_or_insert_default().unsubscribed = true,
            "--mcp-long-read-race" => media.get_or_insert_default().race = true,
            "--mcp-ops" => media.get_or_insert_default().operations = value()?,
            "--mcp-resume" => media_again = true,
            "--ccp" => calls = Some(calls.unwrap_or_default()),
            "--ccp-ops" => calls = Some(value()?),
            "--ccp-mtu" => every(&["--att-mtu", value()?]),
            "--empty-db-hash" => every(&["--no-database-hash"]),
            "--silent-gatt" => every(&["--silent-gatt"]),
            "--sony-quality" => every(&["--sony-quality", value()?]),
            // All of them, unless their numbers follow
            "--mic" => {
                microphones = match args.next_if(|next| !next.starts_with("--")) {
                    None => (0..devices.len()).collect(),
                    Some(numbers) => {
                        numbers.split(',').filter_map(|n| n.parse::<usize>().ok()?.checked_sub(1)).collect()
                    }
                }
            }
            "--mic-rates" => rates = value()?,
            "--tmap-read-peer" => every(&["--read-roles"]),
            "--gmap-role" => every(&["--gmap-role", value()?]),
            "--gmap-ugt-features" => every(&["--game-features", value()?]),
            "--gmap-available-contexts" => every(&["--contexts", value()?]),
            "--no-iso-buffers" => buffers = None,
            "--iso-buffers" => buffers = Some(value()?),
            "--iso-packet-length" => length = value()?,
            "--completion-delay-ms" => delay = Some(value()?),
            "--refuse-cis" => {
                fault("le_stream_refused", json!({"stream": number(value()?)? as u8, "status": REJECTED}))
            }
            "--cis-up-after" => fault("le_stream_told_late", json!({"by": number(value()?)?})),
            "--withhold-completions" => {
                fault("le_stream_never_completes", json!({"stream": number(value()?)? as u8}));
            }
            "--ascs-release-waits-for-cis" => every(&["--release-waits"]),
            "--available-contexts-after" => every(&["--contexts-after", value()?]),
            "--reject-enable" => every(&["--refuse-enable", "all"]),
            "--reject-game-enable" => every(&["--refuse-enable", "game"]),
            "--reject-7500-enable" => every(&["--refuse-enable", "short-frames"]),
            "--targeted-announcement" => every(&["--targeted"]),
            "--game-codec" => every(&["--game-codec"]),
            "--privacy" => every(&["--privacy"]),
            "--reencrypt-fail" => {
                let how = match value()? {
                    "drop" => "ends-link",
                    "key-missing" => "no-key",
                    other => return Err(format!("{arg} {other}: unknown")),
                };
                every(&["--reencryption", how]);
            }
            // These are about the first device
            "--drop-link-after" => {
                let after = value()?.to_string();
                devices[0].args.extend(["--drop-link-after".into(), after]);
            }
            "--bas-change" => {
                let change = value()?.to_string();
                devices[0].args.extend(["--battery-change".into(), change]);
            }

            _ => return Err(format!("{arg}: the headphones have no such option yet")),
        }
    }
    let media = media.map(|media| media.script()).transpose()?;
    let calls = calls.map(scripts::call_script).transpose()?;
    for script in media.into_iter().chain(calls) {
        devices[0].args.extend(["--client".to_string(), script]);
    }
    if media_again {
        devices[0].args.extend(["--client-again".to_string(), scripts::media_again()]);
    }
    for i in microphones {
        let device = devices.get_mut(i).ok_or(format!("--mic {}: there is no such device", i + 1))?;
        device.args.extend(["--microphone".to_string(), rates.into()]);
    }
    let mut adapter = "--le".to_string();
    if let Some(buffers) = buffers {
        adapter.push_str(&format!(" --le-iso-buffers {length} {buffers}"));
    }
    if let Some(delay) = delay {
        adapter.push_str(&format!(" --le-iso-delay {delay}"));
    }
    Ok(Setup { adapter, faults, devices })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_go_where_they_belong() {
        let args = ["--iso-packet-length", "251", "--refuse-cis", "1", "--bas", "90,40", "--drop-link-after", "3"];
        let Setup { adapter, faults, devices } = setup(Layout::Earbuds, &args).unwrap();
        assert_eq!(adapter, "--le --le-iso-buffers 251 24");
        let fault = json!({"cmd": "install", "controller": 0, "kind": "le_stream_refused", "stream": 1, "status": 30});
        assert_eq!(faults, [fault]);
        assert_eq!(devices[0].args[8..], ["--battery", "90", "--drop-link-after", "3"]);
        assert_eq!(devices[1].args[8..], ["--battery", "40"]);
        assert_eq!(setup(Layout::Mono, &["--no-iso-buffers"]).unwrap().adapter, "--le");
        let args =
            |sink: &[&str]| setup(Layout::Earbuds, sink).unwrap().devices.into_iter().map(|d| d.args[8..].to_vec());
        let microphone = ["--microphone", "16000,32000"];
        assert_eq!(args(&["--mic", "1"]).collect::<Vec<_>>(), [&microphone[..], &[]]);
        assert_eq!(args(&["--mic", "--mic-rates", "16000"]).collect::<Vec<_>>(), [["--microphone", "16000"]; 2]);
        assert!(setup(Layout::Mono, &["--mic", "2"]).is_err());
        assert!(setup(Layout::Mono, &["--csip-missing"]).is_err());
        assert!(setup(Layout::Mono, &["--vcp-press", "8:60@1"]).is_err());
        assert!(setup(Layout::Mono, &["--bas"]).is_err());
        assert!(setup(Layout::Mono, &["--teleport"]).is_err());
        let set = ["--csip-set", "encrypted", "--csip-ranks", "2,1", "--csip-lock-deny", "2"];
        assert_eq!(
            args(&set).map(|a| a.join(" ")).collect::<Vec<_>>(),
            [
                "--set encrypted --set-rank 1 --set-rank 2",
                "--set encrypted --set-rank 2 --set-rank 1 --set-lock-denied 2"
            ]
        );
        let changes = ["--csip-change", "3:key", "--csip-change", "3:rank:1@1"];
        assert_eq!(
            args(&changes).map(|a| a.join(" ")).collect::<Vec<_>>(),
            ["--set-change 3:key", "--set-change 3:key --set-change 3:rank:1"]
        );
        let volume = ["--vcp", "--vcp-volume", "100,140", "--vcp-press", "8:60@1"];
        assert_eq!(
            args(&volume).map(|a| a.join(" ")).collect::<Vec<_>>(),
            ["--volume 100", "--volume 140 --press 8:60"]
        );
        let client = setup(Layout::Stereo, &["--mcp-client", "--mcp-mtu", "64", "--mcp-resume"]).unwrap();
        assert_eq!(client.devices[0].args[8..11], ["--att-mtu", "64", "--client"]);
        assert_eq!(client.devices[0].args[12], "--client-again");
    }
}
