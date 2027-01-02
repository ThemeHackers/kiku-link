//! Web pages the UI opens (the same ones v1 opened)

use crate::format::js_space;

macro_rules! repo {
    () => {
        "https://github.com/ThemeHackers/kiku-link"
    };
}

const REPO: &str = repo!();

/// The pages
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Links {
    pub repo: &'static str,
    /// The project this modified build comes from
    pub original: &'static str,
    pub setup_guide: &'static str,
    /// The chip script format (docs/chip-support.md, published)
    pub chip_scripts: &'static str,
    /// Realtek firmware: linux-firmware rtl_bt (v1 wx_firmware_dialog.cpp)
    pub firmware_realtek: &'static str,
    pub firmware_intel: &'static str,
    /// MediaTek: read from its Windows driver; linux-firmware has the same files
    pub firmware_media_tek: &'static str,
    /// Qualcomm: read from its Windows driver; linux-firmware has the same files
    pub firmware_qualcomm: &'static str,
    /// linux-firmware has no Broadcom .hcd; this collects them from the Windows drivers
    pub firmware_broadcom: &'static str,
    pub portal: &'static str,
    pub releases: &'static str,
    pub changelog: &'static str,
    pub issues: &'static str,
    pub sponsor: &'static str,
    pub vb_cable: &'static str,
    /// VB-CABLE's origin, which VB-Audio asks to be named where it is
    /// installed with another application
    pub vb_cable_home: &'static str,
    /// usbip-win2's setups
    pub usbip_releases: &'static str,
    pub vb_audio_home: &'static str,
    /// VB-Audio's terms for its donationware
    pub vb_audio_licensing: &'static str,
    /// Its download on VB-CABLE's page (HiFi-Cable & ASIO-Bridge)
    pub hifi_cable: &'static str,
}

pub const LINKS: Links = Links {
    repo: REPO,
    original: "https://github.com/SeiyaFunaokaJP/BlueCaster",
    setup_guide: concat!(repo!(), "/blob/main/docs/setup.md"),
    chip_scripts: "https://github.com/ThemeHackers/kiku-link/blob/main/docs/chip-support.md#chip-scripts",
    firmware_realtek: "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt",
    firmware_intel: "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/intel",
    firmware_media_tek: "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/mediatek",
    firmware_qualcomm: "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/qca",
    firmware_broadcom: "https://github.com/winterheart/broadcom-bt-firmware",
    portal: ipc::RELEASE_PORTAL_URL,
    releases: ipc::RELEASE_PORTAL_URL,
    changelog: "https://dashsecurity.kpltgroup.com/kikulink#changelog",
    issues: concat!(repo!(), "/issues/new/choose"),
    // Sponsorships go to this build's maintainer; the original project is `original` above
    sponsor: "https://github.com/sponsors/ThemeHackers",
    vb_cable: "https://vb-audio.com/Cable/",
    vb_cable_home: "https://vb-cable.com/",
    usbip_releases: "https://github.com/vadimgrn/usbip-win2/releases",
    vb_audio_home: "https://vb-audio.com/",
    vb_audio_licensing: "https://vb-audio.com/Services/licensing.htm",
    hifi_cable: "https://vb-audio.com/Cable/#DownloadASIOBridge",
};

pub use ipc::portal_download_url;

/// The third-party licences online (a development build has no licenses
/// folder next to it): points to `main` so beta or untagged builds (such as
/// `0.2.1-beta`) do not hit a 404 on a non-existent release tag
pub fn third_party_url(_version: &str) -> String {
    format!("{REPO}/blob/main/THIRD_PARTY_LICENSES.md")
}

/// Languages with translated documentation under `docs/<lang>/` on `main`
const DOCS_LANGS: &[&str] = &["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "tr", "uk", "zh-CN", "zh-TW"];

/// Dropouts and connection problems checklist on `main`
/// (`docs/[<lang>/]wireless.md#checklist`): falls back to English when the
/// UI language has no translated `docs/` folder (such as `th`)
pub fn wireless_docs_url(lang: &str) -> String {
    if DOCS_LANGS.contains(&lang) {
        format!("{REPO}/blob/main/docs/{lang}/wireless.md#checklist")
    } else {
        format!("{REPO}/blob/main/docs/wireless.md#checklist")
    }
}

/// A query string as URLSearchParams builds it (keys in the order first set)
#[derive(Debug, Clone, Default)]
struct Query(Vec<(String, String)>);

impl Query {
    fn new(pairs: &[(&str, &str)]) -> Query {
        Query(pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect())
    }

    /// URLSearchParams.set: replaces the first, drops the others, else appends
    fn set(&mut self, key: &str, value: &str) {
        match self.0.iter().position(|(k, _)| k == key) {
            Some(i) => {
                self.0[i].1 = value.to_owned();
                let mut n = 0;
                self.0.retain(|(k, _)| {
                    n += usize::from(k == key);
                    k != key || n == 1
                });
            }
            None => self.0.push((key.to_owned(), value.to_owned())),
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// application/x-www-form-urlencoded, as URLSearchParams.toString
    fn to_query(&self) -> String {
        let enc = |s: &str| {
            let mut out = String::with_capacity(s.len());
            for &b in s.as_bytes() {
                match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
                    b' ' => out.push('+'),
                    _ => out.push_str(&format!("%{b:02X}")),
                }
            }
            out
        };
        self.0.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
    }
}

/// The length of encodeURIComponent(s)
fn uri_component_len(s: &str) -> usize {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) { 1 } else { 3 * c.len_utf8() }).sum()
}

/// "Windows build 26100 (x86_64)" from the diagnostic info's
/// "OS : Windows build 26100 (x86_64)" line
fn windows_line(info: &str) -> Option<String> {
    let skip_space = |s: &str| -> usize { s.char_indices().find(|(_, c)| !js_space(*c)).map_or(s.len(), |(i, _)| i) };
    for (at, _) in info.match_indices("OS") {
        let mut rest = &info[at + 2..];
        rest = &rest[skip_space(rest)..];
        let Some(r) = rest.strip_prefix(':') else { continue };
        rest = &r[skip_space(r)..];
        let Some(r) = rest.strip_prefix("Windows build ") else { continue };
        let digits = r.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let Some(r2) = r[digits..].strip_prefix(" (") else { continue };
        let Some(close) = r2.find(')').filter(|&c| c > 0) else { continue };
        return Some(format!("Windows build {} ({})", &r[..digits], &r2[..close]));
    }
    None
}

/// What a bug report is prefilled with (the issue form's field ids)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BugReport {
    pub version: String,
    /// "copy diagnostic info" text (addresses masked): the Windows build
    /// comes from it, and as much of it as fits goes into the log field
    pub info: String,
    /// "RTL8761BU (2357:0604)"
    pub adapter: Option<String>,
    pub headphones: Option<String>,
    /// Profile.codec
    pub codec: Option<String>,
    /// Profile.capture_mode
    pub capture_mode: Option<String>,
    /// The error the app showed, as the start of "What happened?"
    pub what_happened: Option<String>,
    /// The bundle's file name; none when the report comes from an error
    pub bundle: Option<String>,
    /// "Windows 11 Pro 24H2 (build 26100.2605, x64)" (ipc::ReportFacts);
    /// without it the info's "OS" line is taken
    pub windows: Option<String>,
    /// Another Bluetooth adapter is enabled (ipc::ReportFacts::other_adapters)
    pub other_adapter: Option<bool>,
    /// ipc::ReportFacts::wifi_band: "2.4", "5/6", "none"
    pub wifi: Option<String>,
}

impl BugReport {
    /// What the core read about the PC (diag.info's facts), where `self`
    /// has nothing of its own
    pub fn with_facts(self, facts: Option<&ipc::ReportFacts>) -> BugReport {
        let Some(f) = facts else { return self };
        BugReport {
            windows: self.windows.or_else(|| f.windows.clone()),
            other_adapter: self.other_adapter.or(f.other_adapters.map(|n| n > 0)),
            wifi: self.wifi.or_else(|| f.wifi_band.clone()),
            ..self
        }
    }
}

/// The issue form's Wi-Fi option for ReportFacts::wifi_band
fn wifi_option(band: &str) -> Option<&'static str> {
    Some(match band {
        "2.4" => "2.4 GHz",
        "5/6" => "5 or 6 GHz",
        "none" => "None (wired or off)",
        _ => return None,
    })
}

/// "TP-Link UB500 Adapter (Realtek RTL8761BU, 2357:0604)": the issue
/// forms' adapter field, as their placeholder has it. The product name is
/// the one Windows or the device reports (AdapterInfo::windows_name), never
/// a name the user gave; the chip is the Realtek chip or the vendor. An
/// adapter that is no USB device goes by its name alone.
pub fn adapter_field(a: &ipc::AdapterInfo) -> String {
    let Some(id) = a.usb_id() else { return crate::view::adapter::adapter_name(a) };
    let chip = match (&a.realtek_chip, a.vendor.as_str()) {
        (Some(chip), _) => format!("Realtek {chip}"),
        (None, "" | "Unknown") => String::new(),
        (None, vendor) => vendor.to_owned(),
    };
    let detail = if chip.is_empty() { id } else { format!("{chip}, {id}") };
    match a.windows_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} ({detail})"),
        None => detail,
    }
}

/// The issue form's dropdown options for a profile's codec
fn codec_option(codec: &str) -> Option<&'static str> {
    Some(match codec {
        "auto" => "Auto",
        "ldac" => "LDAC",
        "aptxhd" => "aptX HD",
        "aptxll" => "aptX Low Latency",
        "aptxad" => "aptX Adaptive",
        "aptx" => "aptX",
        "lhdcv5" => "LHDC V5",
        "opus" => "Opus",
        "opus05" => "Opus 05",
        "ssc" => "SSC",
        "aac" => "AAC",
        "sbcxq" => "SBC XQ",
        "sbc" => "SBC",
        "faststream" => "FastStream",
        _ => return None,
    })
}

fn capture_option(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "loopback" => "System Loopback",
        "virtual" => "Virtual Device",
        "app" => "Application",
        _ => return None,
    })
}

/// Characters of the (encoded) diagnostic info in the URL: GitHub refuses
/// very long URLs
const MAX_INFO_CHARS: usize = 6000;

/// Some(non-empty text)
fn given(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

/// A new bug report (.github/ISSUE_TEMPLATE/bug_report.yml) with what the
/// app knows filled in; the user still describes the problem and attaches
/// the bundle
pub fn bug_report_url(r: &BugReport) -> String {
    let mut q = Query::new(&[("template", "bug_report.yml"), ("version", &r.version), ("interface", "Window / tray")]);
    if let Some(os) = given(&r.windows).map(str::to_owned).or_else(|| windows_line(&r.info)) {
        q.set("windows", &os);
    }
    if let Some(a) = given(&r.adapter) {
        q.set("adapter", a);
    }
    if let Some(h) = given(&r.headphones) {
        q.set("headphones", h);
    }
    if let Some(other) = r.other_adapter {
        q.set("other_adapter", if other { "Yes" } else { "No" });
    }
    if let Some(wifi) = given(&r.wifi).and_then(wifi_option) {
        q.set("wifi", wifi);
    }
    if let Some(codec) = given(&r.codec).and_then(codec_option) {
        q.set("codec", codec);
    }
    if let Some(capture) = given(&r.capture_mode).and_then(capture_option) {
        q.set("capture_mode", capture);
    }
    if let Some(w) = given(&r.what_happened) {
        q.set("what_happened", w);
    }
    if let Some(b) = given(&r.bundle) {
        q.set("bundle", &bundle_placeholder(b));
    }
    // The field renders as a code block already: without the text's own fence
    let mut info = r.info.strip_prefix("```text\n").unwrap_or(&r.info).to_owned();
    let trimmed = info.trim_end_matches(js_space);
    if let Some(fenced) = trimmed.strip_suffix("```") {
        let body = fenced.strip_suffix('\n').unwrap_or(fenced);
        info = format!("{body}\n");
    }
    if uri_component_len(&info) > MAX_INFO_CHARS {
        let cut = "\n... (cut here: the full text is diagnostics.txt in the bundle)";
        let mut chars: Vec<char> = info.chars().collect();
        while !chars.is_empty() && uri_component_len(&chars.iter().collect::<String>()) > MAX_INFO_CHARS {
            chars.truncate(chars.len() * 9 / 10);
        }
        let keep = chars.iter().rposition(|&c| c == '\n').map_or(chars.len(), |i| i + 1);
        info = chars[..keep].iter().collect::<String>() + cut;
    }
    q.set("logs", &info);
    format!("{REPO}/issues/new?{}", q.to_query())
}

/// The start of the bug report's bundle field until the user attaches the
/// file: .github/workflows/needs-bundle.yml looks for it
pub const BUNDLE_NOT_ATTACHED: &str = "\u{26a0}\u{fe0f} Not attached yet";

/// The bundle field as the form opens: not the file name alone, which reads
/// as if the file were attached already
fn bundle_placeholder(name: &str) -> String {
    format!(
        "{BUNDLE_NOT_ATTACHED}: drag {name} into this box.\n\
         KikuLink opened the file's folder. The folder window may be behind your browser.\n\
         If the upload fails or you'd rather keep the file private, email the file instead. \
         The address is on the maintainer's GitHub profile."
    )
}

/// "a.zip" of "C:\x\a.zip": the file a report asks to attach
pub fn base_name(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// What a chip report is prefilled with (.github/ISSUE_TEMPLATE/chip_report.yml)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChipReport {
    pub version: String,
    /// "MediaTek (0x0E8D:0x0608) [unsupported]": the user adds where it came from
    pub adapter: String,
    /// The adapter's USB VID:PID (its line in `info`)
    pub vid: u16,
    pub pid: u16,
    /// The probe's summary line
    pub summary: String,
    /// "copy diagnostic info" text: the Windows build and the adapter's
    /// driver ([`driver_text`]) are taken from it
    pub info: String,
    /// The probe report itself, as JSON
    pub report: String,
    // What the core read about the PC (ipc::ReportFacts); kept after the
    // probe's own fields
    /// "Windows 11 Pro 24H2 (build 26100.2605, x64)"; without it the info's
    /// "OS" line is taken
    pub windows: Option<String>,
}

/// The chip report's "What happens" field when the probe report did not
/// fit in the link: the app put it on the clipboard (the form's own field
/// stays empty, so GitHub asks for it)
pub const CHIP_PROBE_PASTE_NOTE: &str = "(KikuLink copied the probe report to the clipboard: paste it into \"Probe report\" above, or drag the probe-....json file from the folder that KikuLink opened.)\n\n";

/// Characters of the whole query of a chip report: GitHub refuses very long
/// URLs (a bug report's info is cut at MAX_INFO_CHARS, plus the other fields)
const MAX_CHIP_QUERY: usize = 7000;

/// A chip report's link, and whether the report has to be attached
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipReportLink {
    pub url: String,
    pub attach: bool,
    /// The report is to go on the clipboard: the issue's text says so
    /// ([`CHIP_PROBE_PASTE_NOTE`])
    pub paste: bool,
}

/// A new chip report with what the probe read. The report itself goes into
/// the issue when the URL can carry it (attach: false); otherwise its field
/// stays empty, so GitHub refuses the issue until the file is attached
/// (attach: true). A file name in the field passed as an answer, and many
/// reports came without the file (#498, #518): a JSON report too long for
/// the URL goes on the clipboard instead (paste: true), and the issue's
/// "What happens" field starts with a line that says so.
pub fn chip_report_url(r: &ChipReport) -> ChipReportLink {
    let title = format!("Chip support: {}", r.summary.split(',').next().unwrap_or_default());
    let mut q = Query::new(&[
        ("template", "chip_report.yml"),
        ("title", &title),
        ("version", &r.version),
        ("adapter", &r.adapter),
        ("chip", &r.summary),
    ]);
    if let Some(os) = given(&r.windows).map(str::to_owned).or_else(|| windows_line(&r.info)) {
        q.set("windows", &os);
    }
    if let Some(driver) = driver_text(&r.info, &r.adapter, r.vid, r.pid) {
        q.set("driver", &driver);
    }
    let mut attach = true;
    // Not JSON: the file is attached instead
    let json = serde_json::from_str::<serde_json::Value>(&r.report).is_ok();
    if json {
        // Readable when it fits, one line when only that fits
        for text in [json_layout(&r.report, true), json_layout(&r.report, false)] {
            let mut p = q.clone();
            p.set("probe", &format!("```json\n{text}\n```"));
            if p.to_query().len() <= MAX_CHIP_QUERY {
                let probe = p.get("probe").unwrap_or_default().to_owned();
                q.set("probe", &probe);
                attach = false;
                break;
            }
        }
    }
    let paste = attach && json;
    if paste {
        q.set("notes", CHIP_PROBE_PASTE_NOTE);
    }
    ChipReportLink { url: format!("{REPO}/issues/new?{}", q.to_query()), attach, paste }
}

/// The probe report as it goes on the clipboard for the chip report's
/// "Probe report" field (ChipReportLink::paste): laid out, in a JSON block
pub fn chip_probe_paste(report: &str) -> String {
    format!("```json\n{}\n```\n", json_layout(report, true))
}

/// What a device report is prefilled with
/// (.github/ISSUE_TEMPLATE/device_report.yml). Not the headphones: their
/// name is often the owner's, and the issue is public.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceReport {
    pub version: String,
    /// [`adapter_field`]
    pub adapter: Option<String>,
    /// ReportFacts::windows
    pub windows: Option<String>,
    /// The codecs that played without trouble, for how long
    pub worked: Vec<ipc::WorksCodec>,
}

/// A new device report with what the app knows filled in
pub fn device_report_url(r: &DeviceReport) -> String {
    let mut q = Query::new(&[("template", "device_report.yml"), ("version", &r.version)]);
    if let Some(a) = given(&r.adapter) {
        q.set("adapter", a);
    }
    if let Some(w) = given(&r.windows) {
        q.set("windows", w);
    }
    // Left open otherwise: only the user knows whether it was tried
    if r.worked.iter().any(|c| c.le_audio) {
        q.set("le_audio", "Yes");
    }
    if !r.worked.is_empty() {
        // The form's codec checkboxes cannot be ticked from a URL
        let mut text = "Played without dropouts, as measured by KikuLink:\n".to_owned();
        for c in &r.worked {
            text.push_str(&format!("- {}: {} minutes\n", c.codec, c.minutes));
        }
        q.set("verification", &text);
    }
    format!("{REPO}/issues/new?{}", q.to_query())
}

/// The driver details of the adapter `vid`:`pid` in the diagnostic info:
/// what its line ("RTL8761BU [2357:0604], original driver (BTHUSB); driver
/// oem12.inf ...; vendor package ...") has after the first "; ", one item
/// per line, then the lines of its block indented below it ("State: ...",
/// "Firmware: ...", kikulink_core::diag::adapter_block). None when the
/// info has no such line or nothing to tell. The line of an adapter that is
/// no USB device starts with its `name` alone, and may end there.
fn driver_text(info: &str, name: &str, vid: u16, pid: u16) -> Option<String> {
    let id = ipc::usb_id(vid, pid).map(|id| format!("[{id}]"));
    let is_its = |l: &str| match &id {
        Some(id) => l.contains(id),
        None => {
            let after = l.trim().strip_prefix(name).filter(|_| !name.is_empty());
            after.is_some_and(|r| r.is_empty() || r.starts_with([',', ';']))
        }
    };
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut lines = info.lines().skip_while(|l| !is_its(l));
    let line = lines.next()?;
    let mut out: Vec<&str> = line.split_once("; ").map(|(_, d)| d.split("; ").collect()).unwrap_or_default();
    out.extend(lines.take_while(|l| indent(l) > indent(line) && !l.trim().is_empty()).map(str::trim));
    (!out.is_empty()).then(|| out.join("\n"))
}

/// Valid JSON laid out as JSON.stringify(value, null, 1) (`pretty`) or
/// JSON.stringify(value) does, keys in their order; numbers as JavaScript
/// writes them
fn json_layout(json: &str, pretty: bool) -> String {
    let chars: Vec<char> = json.chars().collect();
    let mut out = String::with_capacity(json.len());
    let mut depth = 0usize;
    let newline = |out: &mut String, depth: usize| {
        if pretty {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', depth));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                let raw: String = chars[start..=i.min(chars.len() - 1)].iter().collect();
                // Re-escaped as JSON.stringify does
                match serde_json::from_str::<String>(&raw) {
                    Ok(s) => out.push_str(&serde_json::to_string(&s).unwrap_or(raw)),
                    Err(_) => out.push_str(&raw),
                }
                i += 1;
                continue;
            }
            '{' | '[' => {
                let close = if c == '{' { '}' } else { ']' };
                let next = chars[i + 1..].iter().position(|c| !c.is_whitespace()).map(|p| chars[i + 1 + p]);
                out.push(c);
                if next == Some(close) {
                    out.push(close);
                    i += 1 + chars[i + 1..].iter().position(|&x| x == close).unwrap_or(0) + 1;
                    continue;
                }
                depth += 1;
                newline(&mut out, depth);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            c if c.is_whitespace() => {}
            '-' | '0'..='9' => {
                let start = i;
                while i < chars.len() && matches!(chars[i], '-' | '+' | '.' | 'e' | 'E' | '0'..='9') {
                    i += 1;
                }
                let raw: String = chars[start..i].iter().collect();
                match raw.parse::<f64>() {
                    Ok(n) => out.push_str(&crate::i18n::js_number(n)),
                    Err(_) => out.push_str(&raw),
                }
                continue;
            }
            // true, false, null
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// The firmware download page for an adapter's vendor
pub fn firmware_url(vendor: &str) -> &'static str {
    vendor_firmware_url(vendor).unwrap_or(LINKS.firmware_realtek)
}

/// The firmware page for a non-Realtek adapter's own files (v1: Intel's
/// ibt-* in linux-firmware, Broadcom's .hcd); None for vendors with none
pub fn vendor_firmware_url(vendor: &str) -> Option<&'static str> {
    let v = vendor.to_lowercase();
    if v.contains("intel") {
        Some(LINKS.firmware_intel)
    } else if v.contains("mediatek") {
        Some(LINKS.firmware_media_tek)
    } else if v.contains("qualcomm") {
        Some(LINKS.firmware_qualcomm)
    } else if v.contains("broadcom") {
        Some(LINKS.firmware_broadcom)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The query of a URL as URLSearchParams reads it
    fn params(url: &str) -> Vec<(String, String)> {
        let dec = |s: &str| {
            let b = s.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < b.len() {
                match b[i] {
                    b'+' => out.push(b' '),
                    b'%' => {
                        out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                        i += 2;
                    }
                    c => out.push(c),
                }
                i += 1;
            }
            String::from_utf8(out).unwrap()
        };
        let query = url.split_once('?').map_or("", |(_, q)| q);
        query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (dec(k), dec(v))
            })
            .collect()
    }

    fn get(url: &str, key: &str) -> Option<String> {
        params(url).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[test]
    fn links_the_third_party_licences_on_main() {
        assert_eq!(
            third_party_url("0.2.1-beta"),
            "https://github.com/ThemeHackers/kiku-link/blob/main/THIRD_PARTY_LICENSES.md"
        );
        assert_eq!(
            third_party_url("2.0.0-alpha.1"),
            "https://github.com/ThemeHackers/kiku-link/blob/main/THIRD_PARTY_LICENSES.md"
        );
    }

    #[test]
    fn wireless_docs_fall_back_to_english_when_untranslated() {
        assert_eq!(
            wireless_docs_url("en"),
            "https://github.com/ThemeHackers/kiku-link/blob/main/docs/wireless.md#checklist"
        );
        assert_eq!(
            wireless_docs_url("th"),
            "https://github.com/ThemeHackers/kiku-link/blob/main/docs/wireless.md#checklist"
        );
        assert_eq!(
            wireless_docs_url("ja"),
            "https://github.com/ThemeHackers/kiku-link/blob/main/docs/ja/wireless.md#checklist"
        );
        let docs = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs"));
        for code in DOCS_LANGS {
            assert!(docs.join(code).join("wireless.md").is_file(), "docs/{code}/wireless.md missing");
        }
    }

    const INFO: &str = "```text\nKikuLink diagnostics - 2026-10-22\nVersion      : 2.0.3\nOS           : Windows build 26100 (x86_64)\n```\n";

    fn base() -> BugReport {
        BugReport {
            version: "2.0.3".into(),
            info: INFO.into(),
            bundle: Some("kikulink-diag-20261022_120000.zip".into()),
            ..Default::default()
        }
    }

    #[test]
    fn fills_the_issue_forms_fields_the_app_knows() {
        let url = bug_report_url(&BugReport {
            adapter: Some("RTL8761BU (2357:0604)".into()),
            headphones: Some("WH-1000XM5".into()),
            codec: Some("ldac".into()),
            capture_mode: Some("app".into()),
            ..base()
        });
        assert_eq!(url.split('?').next(), Some("https://github.com/ThemeHackers/kiku-link/issues/new"));
        assert_eq!(get(&url, "template").as_deref(), Some("bug_report.yml"));
        assert_eq!(get(&url, "version").as_deref(), Some("2.0.3"));
        assert_eq!(get(&url, "windows").as_deref(), Some("Windows build 26100 (x86_64)"));
        assert_eq!(get(&url, "adapter").as_deref(), Some("RTL8761BU (2357:0604)"));
        assert_eq!(get(&url, "headphones").as_deref(), Some("WH-1000XM5"));
        // The dropdowns take their option's text
        assert_eq!(get(&url, "codec").as_deref(), Some("LDAC"));
        assert_eq!(get(&url, "capture_mode").as_deref(), Some("Application"));
        assert_eq!(get(&url, "interface").as_deref(), Some("Window / tray"));
        let bundle = get(&url, "bundle").unwrap();
        assert!(bundle.starts_with(BUNDLE_NOT_ATTACHED), "{bundle}");
        assert!(bundle.contains("kikulink-diag-20261022_120000.zip"), "{bundle}");
        // The same text goes out on every system
        for text in [bundle.as_str(), CHIP_PROBE_PASTE_NOTE] {
            assert!(!text.contains("Explorer") && !text.contains("taskbar"), "{text}");
        }
        assert!(
            bundle.ends_with("email the file instead. The address is on the maintainer's GitHub profile."),
            "{bundle}"
        );
        // The log field is a code block already: no fence of its own
        assert_eq!(
            get(&url, "logs").as_deref(),
            Some(
                "KikuLink diagnostics - 2026-10-22\nVersion      : 2.0.3\nOS           : Windows build 26100 (x86_64)\n"
            )
        );
    }

    #[test]
    fn leaves_out_what_it_does_not_know_and_cuts_a_long_log() {
        let long = INFO.to_owned() + &"  T+1.000 INFO bt_host: connecting to AA:BB:CC:xx:xx:xx\n".repeat(400);
        let url = bug_report_url(&BugReport { info: long, codec: Some("not-a-codec".into()), ..base() });
        assert_eq!(get(&url, "codec"), None);
        assert_eq!(get(&url, "adapter"), None);
        assert!(url.len() < 8000);
        let logs = get(&url, "logs").unwrap();
        assert!(logs.ends_with("\n... (cut here: the full text is diagnostics.txt in the bundle)"));
        assert!(logs.starts_with("KikuLink diagnostics"));
    }

    #[test]
    fn lays_out_json_as_javascript() {
        let json = r#"{"b": [1, 2.0, {}], "a": {"x": "é\u00e9", "y": []}, "c": null}"#;
        assert_eq!(json_layout(json, false), r#"{"b":[1,2,{}],"a":{"x":"éé","y":[]},"c":null}"#);
        assert_eq!(
            json_layout(json, true),
            "{\n \"b\": [\n  1,\n  2,\n  {}\n ],\n \"a\": {\n  \"x\": \"éé\",\n  \"y\": []\n },\n \"c\": null\n}"
        );
        let link = chip_report_url(&ChipReport {
            version: "3.0.4".into(),
            adapter: "MediaTek (0x0E8D:0x0608) [unsupported]".into(),
            vid: 0x0E8D,
            pid: 0x0608,
            summary: "MT7921, ROM 0x8a".into(),
            info: INFO.into(),
            report: json.into(),
            windows: None,
        });
        assert!(!link.attach);
        assert!(!link.paste);
        assert_eq!(get(&link.url, "notes"), None);
        assert_eq!(get(&link.url, "title").as_deref(), Some("Chip support: MT7921"));
        assert_eq!(get(&link.url, "windows").as_deref(), Some("Windows build 26100 (x86_64)"));
        assert!(get(&link.url, "probe").unwrap().starts_with("```json\n{\n \"b\""));
        assert!(chip_report_url(&ChipReport { report: "not json".into(), ..Default::default() }).attach);
    }

    // The chip report's URL

    fn chip_base(report: String) -> ChipReport {
        ChipReport {
            version: "3.0.2".into(),
            adapter: "Barrot (0x33FA:0x0012)".into(),
            vid: 0x33FA,
            pid: 0x0012,
            summary: "Barrot, USB 33FA:0012".into(),
            info: String::new(),
            report,
            windows: None,
        }
    }

    #[test]
    fn the_adapters_driver_comes_from_its_line_in_the_info() {
        let info = "Adapter\n  RTL8761BU [0BDA:A729], WinUSB driver\n  \
                    0x33FA:0x0012 [33FA:0012], original driver (brbtusb); driver oem3.inf (brbtusb.inf) 1.2.3.4 Barrot; \
                    lower filters brbtusb; vendor package brbtusb.inf (oem3.inf) 1.2.3.4, Barrot: brbtusb.sys\n";
        let link = chip_report_url(&ChipReport { info: info.into(), ..chip_base(String::new()) });
        assert_eq!(
            get(&link.url, "driver").as_deref(),
            Some(
                "driver oem3.inf (brbtusb.inf) 1.2.3.4 Barrot\nlower filters brbtusb\n\
                 vendor package brbtusb.inf (oem3.inf) 1.2.3.4, Barrot: brbtusb.sys"
            )
        );
        // An adapter without details, or not in the info
        assert_eq!(driver_text(info, "", 0x0BDA, 0xA729), None);
        assert_eq!(driver_text(info, "", 0x1234, 0x5678), None);
    }

    #[test]
    fn a_chip_report_has_the_drivers_windows_and_the_probe_together() {
        // An adapter's block of Copy Diagnostics: its line, its state and
        // firmware below it, then the next adapter
        let info = "[Adapter]\n  \
                    0x33FA:0x0012 [33FA:0012], WinUSB driver; generated packages oem14.inf (libwdi WinUSB)\n    \
                    State: used by KikuLink\n    \
                    Firmware: none needed\n  \
                    Intel [8087:0033], original driver (BTHUSB)\n    \
                    State: enabled\n\n[Environment]\n  \
                    Windows: Windows 11 Pro 24H2, build 26100.2605 on x64\n";
        let windows = Some("Windows 11 Pro 24H2 (build 26100.2605, x64)".to_string());
        let r = ChipReport { info: info.into(), windows: windows.clone(), ..chip_base(r#"{"a":1}"#.into()) };
        let link = chip_report_url(&r);
        assert_eq!(
            get(&link.url, "driver").as_deref(),
            Some("generated packages oem14.inf (libwdi WinUSB)\nState: used by KikuLink\nFirmware: none needed")
        );
        assert_eq!(get(&link.url, "windows"), windows);
        assert!(get(&link.url, "probe").unwrap().contains("\"a\": 1"));
        assert!(!link.attach && !link.paste);
        // The probe too long for the link: the driver and Windows fields
        // stay, the probe goes on the clipboard and the notes say so
        let big = ChipReport { report: format!(r#"{{"x":"{}"}}"#, "0".repeat(8000)), ..r };
        let link = chip_report_url(&big);
        assert!(link.attach && link.paste && link.url.len() < 8000);
        assert!(get(&link.url, "driver").unwrap().starts_with("generated packages"));
        assert_eq!(get(&link.url, "windows"), windows);
        assert_eq!(get(&link.url, "notes").as_deref(), Some(CHIP_PROBE_PASTE_NOTE));
        // No driver details on its line: its block's lines alone
        assert_eq!(driver_text(info, "", 0x8087, 0x0033).as_deref(), Some("State: enabled"));
        // No USB device: by its name
        let info = "[Adapter]\n  Setting: x\n  Bluetooth adapter (hci1), a\n    State: other\n  \
                    Bluetooth adapter (hci0), b\n    State: enabled\n";
        assert_eq!(driver_text(info, "Bluetooth adapter (hci0)", 0, 0).as_deref(), Some("State: enabled"));
        assert_eq!(driver_text(info, "", 0, 0), None);
        // A system that does not tell the driver
        let info = "[Adapter]\n  Bluetooth adapter (hci0)\n    State: enabled\n";
        assert_eq!(driver_text(info, "Bluetooth adapter (hci0)", 0, 0).as_deref(), Some("State: enabled"));
        assert_eq!(driver_text(info, "Bluetooth adapter", 0, 0), None);
    }

    #[test]
    fn puts_the_chip_report_in_the_issue_when_it_fits() {
        let link = chip_report_url(&chip_base(r#"{"steps":[{"answer":"0e0c"}]}"#.into()));
        assert!(!link.attach);
        assert_eq!(
            get(&link.url, "probe").as_deref(),
            Some("```json\n{\n \"steps\": [\n  {\n   \"answer\": \"0e0c\"\n  }\n ]\n}\n```")
        );
    }

    #[test]
    fn falls_back_to_one_line_then_to_an_empty_field_the_user_must_fill() {
        let steps = |n: usize| format!(r#"{{"steps":[{}]}}"#, vec![r#"{"a":"0e"}"#; n].join(","));
        // Too long indented, short enough on one line
        let mid = chip_report_url(&chip_base(steps(250)));
        assert!(!mid.attach);
        assert_eq!(get(&mid.url, "probe"), Some(format!("```json\n{}\n```", steps(250))));
        // Too long either way: GitHub refuses the issue until the file is
        // attached, and the issue's text says it is on the clipboard
        let big = chip_report_url(&chip_base(format!(r#"{{"x":"{}"}}"#, "0".repeat(8000))));
        assert!(big.attach && big.paste);
        assert_eq!(get(&big.url, "probe"), None);
        assert_eq!(get(&big.url, "notes").as_deref(), Some(CHIP_PROBE_PASTE_NOTE));
        assert!(big.url.len() < 8000);
        // Nothing to paste: no such line
        let empty = chip_report_url(&chip_base(String::new()));
        assert!(empty.attach && !empty.paste);
        assert_eq!(get(&empty.url, "notes"), None);
        assert_eq!(chip_probe_paste(r#"{"a":[1]}"#), "```json\n{\n \"a\": [\n  1\n ]\n}\n```\n");
    }

    #[test]
    fn chip_report_takes_the_cores_windows_line_and_keeps_non_ascii() {
        let r = ChipReport {
            windows: Some("Windows 11 Pro 24H2 (build 26100.2605, ARM64)".into()),
            info: INFO.into(),
            adapter: "インテル(R) ワイヤレス Bluetooth(R) (Intel, 8087:0033)".into(),
            summary: "Intel, USB 8087:0033, Bluetooth 5.3 (HCI 12)".into(),
            report: r#"{"note":"Ünïcode ✓ 日本語"}"#.into(),
            ..chip_base(String::new())
        };
        let link = chip_report_url(&r);
        assert_eq!(get(&link.url, "windows").as_deref(), Some("Windows 11 Pro 24H2 (build 26100.2605, ARM64)"));
        assert_eq!(
            get(&link.url, "adapter").as_deref(),
            Some("インテル(R) ワイヤレス Bluetooth(R) (Intel, 8087:0033)")
        );
        assert!(get(&link.url, "probe").unwrap().contains("Ünïcode ✓ 日本語"));
        // A long non-ASCII report: every character takes 6-9 bytes in the
        // URL; it does not fit and goes to the clipboard
        let long = ChipReport { report: format!(r#"{{"x":"{}"}}"#, "日本語".repeat(800)), ..r };
        let link = chip_report_url(&long);
        assert!(link.paste && link.url.len() < 8000, "{}", link.url.len());
    }

    #[test]
    fn the_cores_facts_fill_the_other_fields() {
        let facts = ipc::ReportFacts {
            windows: Some("Windows 11 Home 24H2 (build 26100.4652, x64)".into()),
            other_adapters: Some(1),
            wifi_band: Some("2.4".into()),
        };
        let url = bug_report_url(&base().with_facts(Some(&facts)));
        // The core's Windows line wins over the info's "OS" line
        assert_eq!(get(&url, "windows").as_deref(), Some("Windows 11 Home 24H2 (build 26100.4652, x64)"));
        assert_eq!(get(&url, "other_adapter").as_deref(), Some("Yes"));
        assert_eq!(get(&url, "wifi").as_deref(), Some("2.4 GHz"));
        let none = ipc::ReportFacts { other_adapters: Some(0), wifi_band: Some("none".into()), ..facts.clone() };
        let url = bug_report_url(&base().with_facts(Some(&none)));
        assert_eq!(get(&url, "other_adapter").as_deref(), Some("No"));
        assert_eq!(get(&url, "wifi").as_deref(), Some("None (wired or off)"));
        let five = ipc::ReportFacts { wifi_band: Some("5/6".into()), ..facts.clone() };
        assert_eq!(get(&bug_report_url(&base().with_facts(Some(&five))), "wifi").as_deref(), Some("5 or 6 GHz"));
        // Not known: the fields stay for the user (and "I don't know")
        let unknown = ipc::ReportFacts::default();
        let url = bug_report_url(&base().with_facts(Some(&unknown)));
        assert_eq!(get(&url, "other_adapter"), None);
        assert_eq!(get(&url, "wifi"), None);
        assert_eq!(get(&url, "windows").as_deref(), Some("Windows build 26100 (x86_64)"));
        assert_eq!(bug_report_url(&base().with_facts(None)), bug_report_url(&base()));
        // What the report says itself wins
        let own = BugReport { other_adapter: Some(false), ..base() }.with_facts(Some(&facts));
        assert_eq!(get(&bug_report_url(&own), "other_adapter").as_deref(), Some("No"));
    }

    #[test]
    fn a_long_non_ascii_log_is_cut_on_a_line_and_the_url_stays_short() {
        let line = "  T+1.000 INFO  bt_host: 接続中 “<device-1>” Ünïcode ✓\n";
        let long = INFO.to_owned() + &line.repeat(600);
        let url = bug_report_url(&BugReport {
            info: long,
            headphones: Some("ソニー WH-1000XM5".into()),
            ..base()
                .with_facts(Some(&ipc::ReportFacts { windows: Some("Windows 11 Pro".into()), ..Default::default() }))
        });
        assert!(url.len() < 8000, "{}", url.len());
        let logs = get(&url, "logs").unwrap();
        assert!(logs.ends_with("\n... (cut here: the full text is diagnostics.txt in the bundle)"), "{logs}");
        // Whole lines only, every character intact
        let body = logs.trim_end_matches("\n... (cut here: the full text is diagnostics.txt in the bundle)");
        // (INFO's three lines and its fence come first)
        assert!(body.lines().skip(4).all(|l| l == line.trim_end_matches('\n')), "{body}");
        assert_eq!(get(&url, "headphones").as_deref(), Some("ソニー WH-1000XM5"));
    }

    /// From JSON: fields added later take their defaults
    fn adapter_info() -> ipc::AdapterInfo {
        serde_json::from_value(serde_json::json!({
            "instance_id": r"USB\VID_2357&PID_0604\E848B8C82000",
            "vid": 0x2357,
            "pid": 0x0604,
            "display_name": "RTL8761BU (0x2357:0x0604)",
            "device_name": "WinUSB Device",
            "vendor": "Realtek",
            "driver": "winusb",
            "driver_service": "WinUSB",
            "realtek_chip": "RTL8761BU",
            "firmware_present": true,
            "firmware_files": [],
            "address": "E8:48:B8:C8:20:00",
            "windows_name": "TP-Link UB500 Adapter",
        }))
        .unwrap()
    }

    #[test]
    fn the_adapter_field_names_product_chip_and_usb_id() {
        let a = adapter_info();
        assert_eq!(adapter_field(&a), "TP-Link UB500 Adapter (Realtek RTL8761BU, 2357:0604)");
        let intel = ipc::AdapterInfo {
            vid: 0x8087,
            pid: 0x0033,
            vendor: "Intel".into(),
            realtek_chip: None,
            windows_name: Some("インテル(R) ワイヤレス Bluetooth(R)".into()),
            ..a.clone()
        };
        assert_eq!(adapter_field(&intel), "インテル(R) ワイヤレス Bluetooth(R) (Intel, 8087:0033)");
        let bare = ipc::AdapterInfo { vendor: "Unknown".into(), realtek_chip: None, windows_name: None, ..a };
        assert_eq!(adapter_field(&bare), "2357:0604");
        // Linux's own adapter that is no USB device: no made-up USB ID
        let system = ipc::AdapterInfo {
            vid: 0,
            pid: 0,
            display_name: "Bluetooth adapter (hci0)".into(),
            vendor: "Unknown".into(),
            realtek_chip: None,
            windows_name: None,
            ..adapter_info()
        };
        assert_eq!(adapter_field(&system), "Bluetooth adapter (hci0)");
        // Never the address or the instance ID
        assert!(!adapter_field(&adapter_info()).contains("E848"));
    }

    #[test]
    fn links_point_to_portal_and_changelog() {
        assert_eq!(LINKS.portal, "https://dashsecurity.kpltgroup.com/kikulink");
        assert_eq!(LINKS.releases, LINKS.portal);
        assert_eq!(LINKS.changelog, "https://dashsecurity.kpltgroup.com/kikulink#changelog");
        assert_eq!(
            portal_download_url(Some("0.4.0-beta.4"), Some(true)),
            "https://dashsecurity.kpltgroup.com/kikulink?version=0.4.0-beta.4&channel=beta#downloads"
        );
    }

    #[test]
    fn device_report_has_version_and_adapter() {
        let worked = |codec: &str, le_audio, minutes| ipc::WorksCodec { codec: codec.into(), le_audio, minutes };
        let url = device_report_url(&DeviceReport {
            version: "3.1.5".into(),
            adapter: Some(adapter_field(&adapter_info())),
            windows: Some("Windows 11 Pro 24H2 (build 26100.2605, x64)".into()),
            worked: vec![worked("LDAC", false, 45), worked("AAC", false, 31)],
        });
        assert_eq!(get(&url, "template").as_deref(), Some("device_report.yml"));
        assert_eq!(get(&url, "version").as_deref(), Some("3.1.5"));
        assert_eq!(get(&url, "adapter").as_deref(), Some("TP-Link UB500 Adapter (Realtek RTL8761BU, 2357:0604)"));
        assert_eq!(get(&url, "headphones"), None);
        assert_eq!(
            get(&url, "verification").as_deref(),
            Some("Played without dropouts, as measured by KikuLink:\n- LDAC: 45 minutes\n- AAC: 31 minutes\n")
        );
        let bare = device_report_url(&DeviceReport::default());
        assert_eq!((get(&bare, "adapter"), get(&bare, "verification")), (None, None));
        assert_eq!((get(&bare, "windows"), get(&bare, "le_audio")), (None, None));
        // LE Audio: only told when it played
        assert_eq!(get(&url, "windows").as_deref(), Some("Windows 11 Pro 24H2 (build 26100.2605, x64)"));
        assert_eq!(get(&url, "le_audio"), None);
        let le = device_report_url(&DeviceReport { worked: vec![worked("LC3", true, 30)], ..Default::default() });
        assert_eq!(get(&le, "le_audio").as_deref(), Some("Yes"));
    }
}
