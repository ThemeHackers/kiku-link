//! The headphones of a case, as `bluecaster-emu-headset` takes them. While
//! `emu_sink.py` exists, the table of cases has its options, and this turns
//! them into a description.

use bluecaster_emu_headset::codecs::Codec;
use bluecaster_emu_headset::description::{
    Airpods, AirpodsModel, Description, DeviceId, Earfun, Huawei, LeKeyAnswer, LeKeys, LePairing, LowEnergy, Maker,
    Nothing, Oppo, PagesFirst, Sony, Soundcore, SoundcoreModel, Vivo,
};

use crate::BLUECASTER_ADDRESS;

/// The options with their values, which follow until the next option
fn options(args: &[String]) -> Result<Vec<(&str, Vec<&str>)>, String> {
    let mut options: Vec<(&str, Vec<&str>)> = Vec::new();
    for arg in args {
        match (arg.starts_with("--"), options.last_mut()) {
            (true, _) => options.push((arg, Vec::new())),
            (false, Some((_, values))) => values.push(arg),
            (false, None) => return Err(format!("{arg}: a value without an option")),
        }
    }
    Ok(options)
}

fn hex(text: &str) -> Result<u32, String> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| format!("{text}: not a hexadecimal number"))
}

fn small<T: TryFrom<u32>>(number: u32) -> Result<T, String> {
    T::try_from(number).map_err(|_| format!("{number}: too large"))
}

/// 0x… or decimal
fn number<T: TryFrom<u32>>(text: &str) -> Result<T, String> {
    let number =
        if text.starts_with("0x") { hex(text) } else { text.parse().map_err(|_| format!("{text}: no number")) };
    small(number?)
}

fn codecs(names: &[&str]) -> Result<Vec<Codec>, String> {
    let codec =
        |name: &&str| Codec::ALL.into_iter().find(|c| c.name() == *name).ok_or(format!("{name}: no such codec"));
    names.iter().map(codec).collect()
}

fn on(value: &str) -> Result<bool, String> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("{value}: neither on nor off")),
    }
}

fn soundcore_model(name: &str) -> Result<SoundcoreModel, String> {
    Ok(match name {
        "b3947" => SoundcoreModel::B3947,
        "b3035" => SoundcoreModel::B3035,
        "b3959" => SoundcoreModel::B3959,
        "b3999" => SoundcoreModel::B3999,
        _ => return Err(format!("{name}: no such Soundcore model")),
    })
}

fn device_id(text: &str) -> Result<DeviceId, String> {
    let parts = text.split(':').map(|p| small(hex(p)?)).collect::<Result<Vec<u16>, String>>()?;
    let [source, vendor, product] = parts[..] else { return Err(format!("{text}: expected SOURCE:VENDOR:PRODUCT")) };
    Ok(DeviceId { source, vendor, product })
}

/// The option that names the maker comes first of its options
fn maker(option: &str, value: &str) -> Result<Maker, String> {
    Ok(match option {
        "--huawei" => Maker::Huawei(Huawei { quality: on(value)?, ..Huawei::default() }),
        "--oppo" => Maker::Oppo(Oppo { hi_res: on(value)?, ..Oppo::default() }),
        "--vivo" => Maker::Vivo(Vivo { game_mode: on(value)?, ..Vivo::default() }),
        "--sony" => Maker::Sony(Sony { quality: on(value)?, ..Sony::default() }),
        "--soundcore" => Maker::Soundcore(Soundcore { ldac: on(value)?, ..Soundcore::default() }),
        "--nothing" => {
            let setting = match value {
                "standard" => 0,
                "lhdc" => 1,
                "ldac" => 2,
                _ => return Err(format!("{value}: no such codec setting")),
            };
            Maker::Nothing(Nothing { setting, ..Nothing::default() })
        }
        "--earfun" => {
            let setting = match value {
                "stable" => 0x00,
                "aptx" => 0x01,
                "aptxad" => 0x03,
                "ldac" => 0x08,
                _ => return Err(format!("{value}: no such codec setting")),
            };
            Maker::Earfun(Earfun { setting, ..Earfun::default() })
        }
        _ => {
            let model = match value {
                "pro2" => AirpodsModel::Pro2,
                "pro" => AirpodsModel::Pro,
                "plain" => AirpodsModel::Plain,
                "new" => AirpodsModel::New,
                _ => return Err(format!("{value}: no such AirPods")),
            };
            Maker::Airpods(Airpods { model, ..Airpods::default() })
        }
    })
}

/// A further option of the maker's; false: there is no such option
fn maker_option(maker: &mut Maker, option: &str, values: &[&str]) -> Result<bool, String> {
    let flag = match (maker, option, values) {
        (Maker::Huawei(m), "--huawei-channel", [channel]) => {
            m.unlisted_channel = Some(number(channel)?);
            return Ok(true);
        }
        (Maker::Oppo(m), "--oppo-product", [product]) => {
            m.product = hex(product)?;
            return Ok(true);
        }
        (Maker::Sony(m), "--sony-generation", [generation]) => {
            m.first_generation = match *generation {
                "v1" => true,
                "v2" => false,
                _ => return Err(format!("{generation}: no such generation")),
            };
            return Ok(true);
        }
        (Maker::Nothing(m), "--nothing-model", [model]) => {
            m.model = small(hex(model)?)?;
            return Ok(true);
        }
        (Maker::Soundcore(m), "--soundcore-model", [model]) => {
            m.model = soundcore_model(model)?;
            return Ok(true);
        }
        (Maker::Huawei(m), "--huawei-drop", []) => &mut m.drops_link,
        (Maker::Huawei(m), "--huawei-silent", []) => &mut m.silent,
        (Maker::Huawei(m), "--huawei-no-ldac", []) => &mut m.no_ldac,
        (Maker::Huawei(m), "--huawei-control", []) => &mut m.all_settings,
        (Maker::Oppo(m), "--oppo-drop", []) => &mut m.drops_link,
        (Maker::Oppo(m), "--oppo-no-change", []) => &mut m.keeps_limit,
        (Maker::Oppo(m), "--oppo-spatial", []) => &mut m.spatial_audio,
        (Maker::Oppo(m), "--oppo-codec-write", []) => &mut m.codec_write,
        (Maker::Oppo(m), "--oppo-no-write", []) => &mut m.no_write,
        (Maker::Oppo(m), "--oppo-control", []) => &mut m.all_settings,
        (Maker::Vivo(m), "--vivo-drop", []) => &mut m.drops_link,
        (Maker::Vivo(m), "--vivo-game-lost", []) => &mut m.forgets_game_mode,
        (Maker::Vivo(m), "--vivo-le-audio-adv", []) => &mut m.advertises_le_audio,
        (Maker::Sony(m), "--sony-silent", []) => &mut m.silent,
        (Maker::Sony(m), "--sony-no-ldac", []) => &mut m.no_ldac,
        (Maker::Sony(m), "--sony-restart", []) => &mut m.restarts,
        (Maker::Nothing(m), "--nothing-silent", []) => &mut m.silent,
        (Maker::Nothing(m), "--nothing-no-codec", []) => &mut m.no_codec,
        (Maker::Nothing(m), "--nothing-restart", []) => &mut m.restarts,
        (Maker::Soundcore(m), "--soundcore-silent", []) => &mut m.silent,
        (Maker::Soundcore(m), "--soundcore-refuse", []) => &mut m.refuses_read,
        (Maker::Soundcore(m), "--soundcore-no-ldac", []) => &mut m.no_ldac,
        (Maker::Soundcore(m), "--soundcore-restart", []) => &mut m.restarts,
        (Maker::Earfun(m), "--earfun-silent", []) => &mut m.silent,
        (Maker::Earfun(m), "--earfun-no-ldac", []) => &mut m.no_ldac,
        (Maker::Earfun(m), "--earfun-restart", []) => &mut m.restarts,
        (Maker::Airpods(m), "--airpods-opens", []) => &mut m.opens_channel,
        (Maker::Airpods(m), "--airpods-silent-connect", []) => &mut m.silent_connect,
        (Maker::Airpods(m), "--airpods-no-adaptive", []) => &mut m.refuses_adaptive,
        _ => return Ok(false),
    };
    *flag = true;
    Ok(true)
}

/// The options about what a pairing over LE leaves; false: it is none of them
fn pairing_option(d: &mut Description, option: &str, values: &[&str]) -> Result<bool, String> {
    let Some(pairing) = &mut d.le_pairing else { return Ok(false) };
    match (option, values) {
        ("--le-link-key", [value]) => pairing.link_key = on(value)?,
        ("--le-ct2", []) => pairing.h7 = true,
        ("--keeps-classic-key", [key]) => pairing.keeps_link_key = Some(key.to_string()),
        ("--no-smp-br-edr", []) => d.le_keys = None,
        _ => return Ok(false),
    }
    Ok(true)
}

/// Describes the headphones that these options of `emu_sink.py` stand for.
/// An option it does not know is an error: nothing is left out silently
pub fn describe(args: &[String]) -> Result<Description, String> {
    let options = options(args)?;
    let mut d = Description::default();
    // The maker and the LE keys first: their other options need them
    for (option, values) in &options {
        if let (
            "--huawei" | "--oppo" | "--vivo" | "--sony" | "--nothing" | "--soundcore" | "--earfun" | "--airpods",
            [v],
        ) = (*option, &values[..])
        {
            if d.maker.replace(maker(option, v)?).is_some() {
                return Err(format!("{option}: headphones have one maker"));
            }
        } else if *option == "--ctkd" {
            d.le_keys = Some(LeKeys::default());
        } else if *option == "--le-link-key" {
            // Bumble makes LE keys over BR/EDR unless it is told not to
            d.le_keys = Some(LeKeys { public_identity: true, ..LeKeys::default() });
            d.le_pairing = Some(LePairing::default());
        }
    }
    for (option, values) in &options {
        match (*option, &values[..], &mut d.le_keys) {
            ("--huawei" | "--oppo" | "--vivo" | "--sony" | "--nothing" | "--soundcore", [_], _) => {}
            ("--earfun" | "--airpods", [_], _) | ("--ctkd", [], _) => {}
            // How much the Python program tells, and that BlueCaster's adapter
            // has LE, which it always has here
            ("--log-level", [_], _) | ("--dual-mode", [], _) => {}
            ("--name", [name], _) => d.name = name.to_string(),
            ("--codecs", names, _) => d.codecs = Some(codecs(names)?),
            ("--in-use", names, _) => d.in_use = codecs(names)?,
            ("--extra-seps", [count], _) => d.unknown_endpoints = number(count)?,
            ("--sbc-no-dual", [], _) => d.sbc.dual_channel = false,
            ("--sbc-reject-dual", [], _) => d.sbc.refuses_dual_channel = true,
            ("--sbc-max-bitpool", [most], _) => d.sbc.max_bitpool = number(most)?,
            ("--aptxll-ext", [], _) => d.aptx_ll_extended = true,
            ("--aptxad-r2", [], _) => d.aptx_adaptive.second = true,
            ("--aptxad-rates", [rates], _) => d.aptx_adaptive.rates = Some(number(rates)?),
            ("--ssc-flags", [flags], _) => d.ssc_flags = number(flags)?,
            ("--device-id", ["none"], _) => d.no_device_id = true,
            ("--device-id", [id], _) => d.device_id = Some(device_id(id)?),
            ("--device-id-without-protocols", [], _) => d.device_id_without_protocols = true,
            ("--ctkd-from", [first], Some(keys)) => keys.from_connection = number(first)?,
            ("--ctkd-refuse", [], Some(keys)) => keys.answer = LeKeyAnswer::Refuse,
            ("--ctkd-silent", [], Some(keys)) => keys.answer = LeKeyAnswer::Ignore,
            ("--ctkd-public-identity", [], Some(keys)) => keys.public_identity = true,
            ("--le-audio-gatt", ["on"], _) => d.low_energy = Some(LowEnergy::LeAudio),
            ("--le-audio-gatt", ["no-ascs"], _) => d.low_energy = Some(LowEnergy::Battery),
            ("--le-audio-adv", [], _) => d.low_energy = Some(LowEnergy::Announced),
            // They always look at the link key here
            ("--check-link-key", [], _) => {}
            ("--le-drop-first", [reason], _) => d.drops_first_le_link = Some(small(hex(reason)?)?),
            ("--pages-first", [seconds], _) => {
                let after = seconds.parse().map_err(|_| format!("{seconds}: no number"))?;
                d.pages_first = Some(PagesFirst { pc: BLUECASTER_ADDRESS.into(), after });
            }
            (option, values, _) => {
                let known = pairing_option(&mut d, option, values)?
                    || match &mut d.maker {
                        Some(maker) => maker_option(maker, option, values)?,
                        None => false,
                    };
                if !known {
                    return Err(format!("{option} {values:?}: not an option of these headphones"));
                }
            }
        }
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suites::codec_table::ROWS;
    use crate::suites::codecs::strings;

    fn of(text: &str) -> Result<Description, String> {
        describe(&text.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn every_case_has_its_headphones() {
        for row in ROWS {
            let args = strings(row.sink);
            let described = describe(&args).unwrap_or_else(|e| panic!("{}: {e}", row.name));
            // Nothing got lost: other options, other headphones
            let telling = args.iter().any(|a| a.starts_with("--") && a != "--log-level" && a != "--dual-mode");
            assert_eq!(telling, described != Description::default(), "{}", row.name);
        }
    }

    #[test]
    fn options_become_a_description() {
        let sony = of("--codecs sbc aac --sony-restart --sony off --sony-generation v1 --name XM").unwrap();
        assert_eq!(sony.codecs, Some(vec![Codec::Sbc, Codec::Aac]));
        assert_eq!(sony.maker, Some(Maker::Sony(Sony { first_generation: true, restarts: true, ..Sony::default() })));
        let keys = of("--ctkd-from 2 --ctkd --device-id 1:000A:0001 --le-drop-first 3e").unwrap();
        assert_eq!(keys.le_keys.unwrap().from_connection, 2);
        assert_eq!(keys.device_id, Some(DeviceId { source: 1, vendor: 10, product: 1 }));
        assert_eq!(keys.drops_first_le_link, Some(0x3E));
        assert_eq!(of("--pages-first 2.5").unwrap().pages_first.map(|p| p.after), Some(2.5));
    }

    #[test]
    fn what_is_unknown_is_an_error() {
        for wrong in [
            "sbc",
            "--codec sbc",
            "--codecs mp3",
            "--sony maybe",
            "--sony on --oppo on",
            "--sony-restart",
            "--sony on --oppo-drop",
            "--ctkd-from 2",
            "--in-use",
            "--sbc-max-bitpool 256",
            "--device-id 1:2",
        ] {
            let empty = wrong == "--in-use";
            assert_eq!(of(wrong).is_ok(), empty, "{wrong}");
        }
    }
}
