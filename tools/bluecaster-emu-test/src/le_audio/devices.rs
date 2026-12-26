//! The devices of a case and what their adapters do, from the arguments of
//! `emu_le_audio_sink.py`.

use serde_json::{Value, json};

use super::Layout;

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

/// An unknown argument is an error: a case must not pass without what it is
/// about
pub fn setup(layout: Layout, args: &[&str]) -> Result<Setup, String> {
    let mut devices = devices(layout);
    let mut faults = Vec::new();
    let (mut length, mut buffers) = (LENGTH, Some(BUFFERS));
    let mut delay = None;
    let mut fault = |kind: &str, more: Value| {
        let mut command = json!({"cmd": "install", "controller": 0, "kind": kind});
        for (name, value) in more.as_object().into_iter().flatten() {
            command[name] = value.clone();
        }
        faults.push(command);
    };
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        let mut value = || args.next().copied().ok_or_else(|| format!("{arg}: a value is missing"));
        let number = |text: &str| text.parse::<f64>().map_err(|_| format!("{arg} {text}: not a number"));
        let mut every =
            |more: &[&str]| devices.iter_mut().for_each(|d| d.args.extend(more.iter().map(|a| a.to_string())));
        match arg {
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
            "--bas" => {
                // One level each; the last one for those left over
                let levels: Vec<&str> = value()?.split(',').collect();
                for (i, device) in devices.iter_mut().enumerate() {
                    device.args.extend(["--battery".to_string(), levels[i.min(levels.len() - 1)].into()]);
                }
            }
            _ => return Err(format!("{arg}: the headphones have no such option yet")),
        }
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
        assert!(setup(Layout::Mono, &["--csip-set", "plaintext"]).is_err());
        assert!(setup(Layout::Mono, &["--bas"]).is_err());
    }
}
