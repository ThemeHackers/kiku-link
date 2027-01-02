//! Every parser on arbitrary bytes, what the encoders write read back, and
//! the servers against a headset or source that writes anything

use le_audio::bass::{self, Source};
use le_audio::ccp_model::{self, CallModel, SimBackend};
use le_audio::defs::*;
use le_audio::mcp_model::{self, MediaInfo};
use le_audio::pacs_ascs::{self, Ase, ConfigCodec, ConfigQos, CpOperation, CpResponseEntry};
use le_audio::replay;
use le_audio::sink_server::{SinkAct, SinkHandles, SinkServer};
use le_audio::vcp_scale::{SimVolumeSpec, VolumeState};
use le_audio::{ad, broadcast, db_hash, ltv};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn bytes(max: usize) -> impl Strategy<Value = Vec<u8>> {
    vec(prop_oneof![any::<u8>(), 0u8..8], 0..max)
}

fn byte_array<const N: usize>() -> impl Strategy<Value = [u8; N]> {
    vec(any::<u8>(), N).prop_map(|v| v.try_into().unwrap())
}

/// `whole` with some bytes changed and often cut short, or arbitrary bytes
fn damaged(whole: impl Strategy<Value = Vec<u8>> + 'static) -> impl Strategy<Value = Vec<u8>> {
    let changes = vec((any::<Index>(), prop_oneof![any::<u8>(), 0u8..4]), 0..4);
    let near = (whole, changes, prop::option::of(any::<Index>())).prop_map(|(mut v, changes, cut)| {
        for (at, b) in changes {
            if !v.is_empty() {
                let i = at.index(v.len());
                v[i] = b;
            }
        }
        if let Some(cut) = cut {
            v.truncate(cut.index(v.len() + 1));
        }
        v
    });
    prop_oneof![3 => near, 1 => bytes(300)]
}

/// Type and value pairs, with the types and sizes the readers look for
fn ltvs() -> impl Strategy<Value = Vec<(u8, Vec<u8>)>> {
    vec((prop_oneof![0u8..8, any::<u8>()], prop_oneof![bytes(5), bytes(60)]), 0..6)
}

fn ltv_bytes(ltvs: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (ty, v) in ltvs {
        ltv::put(&mut out, *ty, v);
    }
    out
}

fn ltv_value() -> impl Strategy<Value = Vec<u8>> {
    ltvs().prop_map(|l| {
        let mut v = ltv_bytes(&l);
        v.truncate(255);
        v
    })
}

/// The codec configurations a sink takes, and others
fn codec_config() -> impl Strategy<Value = Vec<u8>> {
    let good = (
        prop::sample::select(vec![0x03u8, 0x05, 0x06, 0x08]),
        0u8..2,
        prop::option::of(0u32..4),
        prop::sample::select(vec![40u16, 60, 80, 100, 120, 155]),
    )
        .prop_map(|(rate, duration, allocation, octets)| {
            let mut v = Vec::new();
            ltv::put(&mut v, CFG_SAMPLING_FREQUENCY, &[rate]);
            ltv::put(&mut v, CFG_FRAME_DURATION, &[duration]);
            if let Some(a) = allocation {
                ltv::put(&mut v, CFG_CHANNEL_ALLOCATION, &a.to_le_bytes());
            }
            ltv::put(&mut v, CFG_OCTETS_PER_FRAME, &octets.to_le_bytes());
            v
        });
    prop_oneof![4 => good, 1 => ltv_value()]
}

fn config_codec() -> impl Strategy<Value = ConfigCodec> {
    let id = prop_oneof![5 => Just([CODING_FORMAT_LC3, 0, 0, 0, 0]), 1 => byte_array()];
    (0u8..4, any::<u8>(), any::<u8>(), id, codec_config()).prop_map(
        |(ase_id, target_latency, target_phy, codec_id, config)| ConfigCodec {
            ase_id,
            target_latency,
            target_phy,
            codec_id,
            config,
        },
    )
}

fn config_qos() -> impl Strategy<Value = ConfigQos> {
    let interval = prop_oneof![2 => Just(10_000u32), 2 => Just(7_500), 1 => 0u32..1 << 24];
    let delay = prop_oneof![4 => 0u32..100_000, 1 => 0u32..1 << 24];
    let max_sdu = prop_oneof![4 => 300u16..400, 1 => any::<u16>()];
    let latency = prop_oneof![4 => 5u16..200, 1 => any::<u16>()];
    ((0u8..4, 0u8..2, 0u8..3), interval, (0u8..2, 0u8..4), max_sdu, any::<u8>(), latency, delay).prop_map(
        |((ase_id, cig_id, cis_id), sdu_interval_us, (framing, phy), max_sdu, rtn, latency, delay)| ConfigQos {
            ase_id,
            cig_id,
            cis_id,
            sdu_interval_us,
            framing,
            phy,
            max_sdu,
            rtn,
            max_transport_latency_ms: latency,
            presentation_delay_us: delay,
        },
    )
}

fn contexts() -> impl Strategy<Value = Vec<u8>> {
    let good = any::<u16>().prop_map(|c| pacs_ascs::enable_metadata(c | 4, &[1, 2]));
    prop_oneof![3 => good, 1 => ltv_value()]
}

fn operation() -> impl Strategy<Value = CpOperation> {
    let ids = || vec(0u8..4, 1..4);
    let metadata = || vec((0u8..4, contexts()), 1..4);
    prop_oneof![
        3 => vec(config_codec(), 1..4).prop_map(CpOperation::ConfigCodec),
        3 => vec(config_qos(), 1..4).prop_map(CpOperation::ConfigQos),
        3 => metadata().prop_map(CpOperation::Enable),
        1 => metadata().prop_map(CpOperation::UpdateMetadata),
        1 => ids().prop_map(CpOperation::Disable),
        1 => ids().prop_map(CpOperation::Release),
        1 => ids().prop_map(CpOperation::ReceiverStartReady),
        1 => ids().prop_map(CpOperation::ReceiverStopReady),
    ]
}

fn operation_bytes(op: &CpOperation) -> Vec<u8> {
    match op {
        CpOperation::ConfigCodec(v) => pacs_ascs::cp_config_codec(v),
        CpOperation::ConfigQos(v) => pacs_ascs::cp_config_qos(v),
        CpOperation::Enable(v) | CpOperation::UpdateMetadata(v) => pacs_ascs::cp_with_metadata(op.opcode(), v),
        CpOperation::Disable(v)
        | CpOperation::Release(v)
        | CpOperation::ReceiverStartReady(v)
        | CpOperation::ReceiverStopReady(v) => pacs_ascs::cp_ase_ids(op.opcode(), v),
    }
}

/// One record after the other, as a PAC characteristic has them
fn pac_value() -> impl Strategy<Value = Vec<u8>> {
    let id = prop_oneof![3 => Just([CODING_FORMAT_LC3, 0, 0, 0, 0]), 1 => byte_array()];
    vec((id, ltv_value(), ltv_value()), 0..5).prop_map(|records| {
        let mut v = vec![records.len() as u8];
        for (id, caps, metadata) in records {
            v.extend(id);
            v.push(caps.len() as u8);
            v.extend(caps);
            v.push(metadata.len() as u8);
            v.extend(metadata);
        }
        v
    })
}

fn receive_state() -> impl Strategy<Value = Vec<u8>> {
    let head = (byte_array::<13>(), 0u8..5, byte_array::<16>());
    (head, vec((any::<u32>(), ltv_value()), 0..5)).prop_map(|((head, encryption, code), subgroups)| {
        let mut v = head.to_vec();
        v.push(encryption);
        if encryption == 3 {
            v.extend(code);
        }
        v.push(subgroups.len() as u8);
        for (bis, metadata) in subgroups {
            v.extend(bis.to_le_bytes());
            v.push(metadata.len() as u8);
            v.extend(metadata);
        }
        v
    })
}

/// An att_db blob: 2-byte and 16-byte UUIDs, values of any length
fn att_db() -> impl Strategy<Value = Vec<u8>> {
    let uuid = prop_oneof![(0x2800u16..0x2906).prop_map(|u| u.to_le_bytes().to_vec()), vec(any::<u8>(), 16)];
    vec((uuid, prop_oneof![bytes(20), vec(any::<u8>(), 16)]), 0..10).prop_map(|attributes| {
        let mut db = vec![1];
        for (i, (uuid, value)) in attributes.iter().enumerate() {
            let flags = if uuid.len() == 16 { 0x200u16 } else { 0 };
            db.extend(((6 + uuid.len() + value.len()) as u16).to_le_bytes());
            db.extend(flags.to_le_bytes());
            db.extend((i as u16 + 1).to_le_bytes());
            db.extend(uuid);
            db.extend(value);
        }
        db.extend([0, 0]);
        db
    })
}

const HANDLES: SinkHandles = SinkHandles {
    sink_pac: 1,
    locations: 2,
    available_contexts: 3,
    supported_contexts: 4,
    ases: [5, 6],
    control_point: 7,
};

#[derive(Debug, Clone)]
enum SourceStep {
    Operation(CpOperation),
    Write(Vec<u8>),
    CisRequest { cis: u16, cig_id: u8, cis_id: u8 },
    CisUp(Index),
    CisFailed(Index),
    CisDown(Index),
    Reconnect,
}

/// The way to a stream, so that the steps after it start from one
fn stream_start() -> impl Strategy<Value = Vec<SourceStep>> {
    let config = |id: u8, allocation: u32| {
        let mut config = Vec::new();
        ltv::put(&mut config, CFG_SAMPLING_FREQUENCY, &[0x08]);
        ltv::put(&mut config, CFG_FRAME_DURATION, &[1]);
        ltv::put(&mut config, CFG_CHANNEL_ALLOCATION, &allocation.to_le_bytes());
        ltv::put(&mut config, CFG_OCTETS_PER_FRAME, &100u16.to_le_bytes());
        let codec_id = [CODING_FORMAT_LC3, 0, 0, 0, 0];
        ConfigCodec { ase_id: id, target_latency: 2, target_phy: 2, codec_id, config }
    };
    let qos = |ase_id: u8| ConfigQos {
        ase_id,
        cig_id: 0,
        cis_id: ase_id,
        sdu_interval_us: 10_000,
        framing: 0,
        phy: 2,
        max_sdu: 100,
        rtn: 5,
        max_transport_latency_ms: 20,
        presentation_delay_us: 40_000,
    };
    let metadata = pacs_ascs::enable_metadata(4, &[]);
    let all = [
        SourceStep::Operation(CpOperation::ConfigCodec(vec![config(1, 1), config(2, 2)])),
        SourceStep::Operation(CpOperation::ConfigQos(vec![qos(1), qos(2)])),
        SourceStep::Operation(CpOperation::Enable(vec![(1, metadata.clone()), (2, metadata)])),
        SourceStep::CisRequest { cis: 0x60, cig_id: 0, cis_id: 1 },
        SourceStep::CisRequest { cis: 0x61, cig_id: 0, cis_id: 2 },
    ];
    (0..=all.len()).prop_map(move |n| all[..n].to_vec())
}

fn source_step() -> impl Strategy<Value = SourceStep> {
    prop_oneof![
        8 => operation().prop_map(SourceStep::Operation),
        2 => damaged(operation().prop_map(|op| operation_bytes(&op))).prop_map(SourceStep::Write),
        4 => (0u16..6, 0u8..2, 0u8..3).prop_map(|(cis, cig_id, cis_id)| SourceStep::CisRequest { cis, cig_id, cis_id }),
        6 => any::<Index>().prop_map(SourceStep::CisUp),
        1 => any::<Index>().prop_map(SourceStep::CisFailed),
        2 => any::<Index>().prop_map(SourceStep::CisDown),
        1 => Just(SourceStep::Reconnect),
    ]
}

/// The controller's CIS: asked for, and up
#[derive(Default)]
struct Cis {
    asked: Vec<(u16, u8, u8)>,
    up: Vec<u16>,
    closing: Vec<u16>,
}

/// The acts as the stack does them
fn done(acts: Vec<SinkAct>, cis: &mut Cis) -> Result<(), TestCaseError> {
    for act in acts {
        match act {
            SinkAct::Notify { handle, value, .. } => {
                if HANDLES.ases.contains(&handle) {
                    prop_assert!(pacs_ascs::parse_ase_value(&value, &mut Ase::default()), "{value:02X?}");
                } else {
                    prop_assert!(pacs_ascs::parse_cp_response(&value).is_some(), "{value:02X?}");
                }
            }
            SinkAct::Config { config, .. } => {
                prop_assert!(config.streams.iter().any(|s| s.channels > 0));
                prop_assert!(config.streams.iter().all(|s| s.channels <= 2 && s.octets <= 155));
            }
            SinkAct::CloseCis(handle) => {
                prop_assert!(cis.up.contains(&handle), "closes {handle:#X}, which is not up");
                cis.up.retain(|&h| h != handle);
                cis.closing.push(handle);
            }
            SinkAct::Stopped | SinkAct::Streaming(_) => {}
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn any_bytes(v in bytes(300), addr in byte_array()) {
        for (_, value) in ltv::iter(&v) {
            prop_assert!(value.len() < v.len());
        }
        ad::describe_ad(&v);
        ltv::find(&v, 2);
        let _ = bass::parse_receive_state(&v).map(|s| s.map(|s| s.describe()));
        db_hash::hash_input_from_att_db(&v);
        pacs_ascs::parse_pac_records(&v);
        pacs_ascs::parse_ase_value(&v, &mut Ase::default());
        pacs_ascs::parse_cp_response(&v);
        let _ = pacs_ascs::parse_cp_operation(&v);
        VolumeState::parse(&v);
        let _ = replay::parse_sdus(&v);
        le_audio::csip_crypto::rsi_matches(&[7; 16], &addr);
        le_audio::csip_crypto::aes_cmac(&[7; 16], &v);
    }

    #[test]
    fn ltvs_and_back(l in ltvs()) {
        let read: Vec<(u8, Vec<u8>)> = ltv::iter(&ltv_bytes(&l)).map(|(t, v)| (t, v.to_vec())).collect();
        prop_assert_eq!(read, l);
    }

    #[test]
    fn pac_records(v in pac_value()) {
        let records = pacs_ascs::parse_pac_records(&v);
        prop_assert_eq!(records.map(|r| r.len()), Some(usize::from(v[0])));
    }

    #[test]
    fn damaged_pac_records(v in damaged(pac_value())) {
        if let Some(records) = pacs_ascs::parse_pac_records(&v) {
            pacs_ascs::describe_pac_records(&records);
        }
    }

    #[test]
    fn operations_and_back(op in operation()) {
        prop_assert_eq!(pacs_ascs::parse_cp_operation(&operation_bytes(&op)), Ok(op));
    }

    #[test]
    fn responses_and_back(opcode in any::<u8>(), entries in vec(any::<(u8, u8, u8)>(), 0..255)) {
        let entries: Vec<_> =
            entries.into_iter().map(|(ase_id, code, reason)| CpResponseEntry { ase_id, code, reason }).collect();
        let read = pacs_ascs::parse_cp_response(&pacs_ascs::cp_response_bytes(opcode, &entries)).unwrap();
        prop_assert_eq!((read.opcode, read.entries), (opcode, entries));
    }

    #[test]
    fn receive_states(v in receive_state()) {
        let state = bass::parse_receive_state(&v).unwrap().unwrap();
        state.describe();
        prop_assert_eq!(state.big_encryption == 3, state.bad_code.is_some());
    }

    #[test]
    fn damaged_receive_states(v in damaged(receive_state())) {
        if let Ok(Some(state)) = bass::parse_receive_state(&v) {
            state.describe();
        }
    }

    #[test]
    fn sources_of_any_size(bis_sync in vec(any::<u32>(), 0..32), addr in byte_array(), id in 0u32..1 << 24) {
        let n = bis_sync.len();
        let s = Source { addr_type: 1, addr, adv_sid: 1, broadcast_id: id, pa_sync: 1, pa_interval: 0xFFFF, bis_sync };
        prop_assert_eq!(bass::add_source(&s).len(), 16 + 5 * n);
        prop_assert_eq!(bass::modify_source(1, 1, 0xFFFF, &s.bis_sync).len(), 6 + 5 * n);
    }

    #[test]
    fn att_databases(db in att_db(), handle in 0u16..12, hash in byte_array()) {
        prop_assert!(db_hash::hash_input_from_att_db(&db).is_some());
        let mut patched = db.clone();
        let done = db_hash::patch_att_db(&mut patched, handle, &hash);
        prop_assert_eq!(patched.len(), db.len());
        prop_assert!(done || patched == db);
    }

    #[test]
    fn damaged_att_databases(mut db in damaged(att_db()), handle in 0u16..12) {
        db_hash::hash_input_from_att_db(&db);
        db_hash::patch_att_db(&mut db, handle, &[7; 16]);
    }

    /// The sink's server: every value it gives is one the client side reads,
    /// it closes only CIS that are up, and a Release ends in Idle
    #[test]
    fn a_source_that_writes_anything(start in stream_start(), steps in vec(source_step(), 0..40)) {
        const CON: u16 = 0x40;
        let mut s = SinkServer::default();
        s.handles = HANDLES;
        let mut cis = Cis::default();
        s.enable();
        s.on_connected();
        let up = |s: &mut SinkServer, cis: &mut Cis, i: usize| {
            let (handle, cig_id, cis_id) = cis.asked.remove(i);
            cis.up.push(handle);
            done(s.on_cis_up(handle, cig_id, cis_id).1, cis)
        };
        for step in start.into_iter().chain(steps) {
            match step {
                SourceStep::Operation(op) => {
                    let acts = s.write(CON, HANDLES.control_point, &operation_bytes(&op)).unwrap();
                    done(acts, &mut cis)?;
                }
                SourceStep::Write(v) => done(s.write(CON, HANDLES.control_point, &v).unwrap(), &mut cis)?,
                SourceStep::CisRequest { cis: handle, cig_id, cis_id } => {
                    let used = cis.asked.iter().map(|a| a.0).chain(cis.up.clone()).chain(cis.closing.clone());
                    if used.into_iter().all(|h| h != handle) && s.on_cis_request(CON, true, handle, cig_id, cis_id) {
                        cis.asked.push((handle, cig_id, cis_id));
                    }
                }
                SourceStep::CisUp(i) if !cis.asked.is_empty() => {
                    let i = i.index(cis.asked.len());
                    up(&mut s, &mut cis, i)?;
                }
                SourceStep::CisFailed(i) if !cis.asked.is_empty() => {
                    let at = i.index(cis.asked.len());
                    s.on_cis_failed(cis.asked.remove(at).0);
                }
                SourceStep::CisDown(i) if cis.up.len() + cis.closing.len() > 0 => {
                    let i = i.index(cis.up.len() + cis.closing.len());
                    let handle =
                        if i < cis.up.len() { cis.up.remove(i) } else { cis.closing.remove(i - cis.up.len()) };
                    done(s.on_cis_down(handle), &mut cis)?;
                }
                SourceStep::Reconnect => {
                    let (_, acts) = s.on_disconnected();
                    done(acts, &mut cis)?;
                    cis = Cis::default();
                    s.on_connected();
                }
                _ => {}
            }
            for handle in 0..9 {
                let _ = s.read(handle);
            }
        }
        for id in [1, 2] {
            let release = pacs_ascs::cp_ase_ids(ASE_OP_RELEASE, &[id]);
            done(s.write(CON, HANDLES.control_point, &release).unwrap(), &mut cis)?;
        }
        while !cis.asked.is_empty() {
            up(&mut s, &mut cis, 0)?;
        }
        for handle in std::mem::take(&mut cis.closing) {
            done(s.on_cis_down(handle), &mut cis)?;
        }
        prop_assert_eq!(&cis.up, &Vec::<u16>::new(), "left open");
        for (i, handle) in HANDLES.ases.into_iter().enumerate() {
            prop_assert_eq!(s.read(handle), Ok(vec![i as u8 + 1, AseState::Idle as u8]));
        }
    }

    #[test]
    fn a_headset_that_writes_any_call_control(
        steps in vec(prop_oneof![
            3 => (0u8..7, 0u8..6).prop_map(|(op, index)| Ok(vec![op, index])),
            2 => "(tel|sip|x):[a-z0-9é]{0,260}".prop_map(|uri| Ok([&[4], uri.as_bytes()].concat())),
            1 => bytes(300).prop_map(Ok),
            2 => ("(incoming|alerting|answered|remote-hold|remote-retrieve|hangup|status)", "[ 0-9a-z:|é+-]{0,40}")
                .prop_map(|(c, rest)| Err(format!("{c} {rest}"))),
            1 => ".{0,40}".prop_map(Err),
        ], 1..60),
    ) {
        let mut calls = CallModel::new();
        for step in steps {
            match step {
                Ok(write) => {
                    let _ = calls.control_point(&mut SimBackend, &write);
                }
                Err(command) => {
                    let _ = calls.simulate(&command);
                }
            }
            prop_assert!(calls.calls().len() < 50, "{} calls", calls.calls().len());
            let mut list = &calls.list_value()[..];
            for call in calls.calls() {
                prop_assert!(call.index != 0);
                let (item, rest) = list.split_at(1 + usize::from(list[0]));
                prop_assert_eq!(&item[4..], call.uri.as_bytes());
                list = rest;
            }
            prop_assert!(list.is_empty());
            for v in [calls.state_value(), calls.incoming_value(), calls.target_value(), calls.friendly_value()] {
                prop_assert!(v.len() <= 256, "{}", v.len());
            }
            calls.take_changes();
        }
    }

    #[test]
    fn a_headset_that_writes_any_media_control(
        value in damaged(prop_oneof![
            any::<u8>().prop_map(|op| vec![op]),
            any::<i32>().prop_map(|to| [&[mcp_model::OP_MOVE_RELATIVE], &to.to_le_bytes()[..]].concat()),
        ]),
        (state, duration, position) in (0u8..5, any::<i32>(), any::<i32>()),
        (updated_ms, now, rate) in (any::<u64>(), any::<u64>(), any::<f64>()),
        (session, can_seek, to, seeking_speed, normal) in any::<(bool, bool, i32, i8, f64)>(),
        (player, max) in (".{0,600}", 0usize..600),
    ) {
        let info = MediaInfo {
            session, state, player, duration, position, updated_ms, rate, can_seek, seeking_speed,
            can_fast_forward: to % 2 == 0, can_rewind: to % 3 == 0,
            ..MediaInfo::default()
        };
        if let Ok((op, _)) = mcp_model::control_point_check(&info, &value) {
            prop_assert!(info.opcodes_supported() & mcp_model::opcode_bit(op) != 0);
        }
        prop_assert!(mcp_model::seek_target(&info, to).is_none_or(|p| p >= 0));
        prop_assert!(info.position_now(now) >= -1);
        info.playback_speed();
        prop_assert!(mcp_model::seeking_speed_from_rate(rate, normal, can_seek).unsigned_abs() <= 64);
        info.changes_since(&MediaInfo::default(), now);
        info.differs_from(&MediaInfo::default(), now);
        let name = info.player_name_value();
        prop_assert!(name.len() <= mcp_model::MAX_TEXT && std::str::from_utf8(&name).is_ok());
        prop_assert!(std::str::from_utf8(mcp_model::cut_text(&name, max)).is_ok());
        mcp_model::cut_text(&value, max);
        mcp_model::name_from_aumid(&String::from_utf8_lossy(&value));
    }

    #[test]
    fn any_text(text in prop_oneof![".{0,60}", "[-0-9a-z:;,._ ]{0,60}", "[0-9]{1,30}(,[0-9.e]{1,9}:[0-9]{1,30}){0,4}"]) {
        ccp_model::parse_sim_script(&text);
        SimVolumeSpec::parse(&text);
        mcp_model::name_from_aumid(&text);
        let _ = broadcast::check_name(&text);
        let _ = broadcast::broadcast_code(&text);
        broadcast::BroadcastLayout::parse(&text);
        broadcast::BroadcastLatency::parse(&text);
        broadcast::PairMode::parse(&text);
    }

    /// A capture's stamps may be anything: never more frames than its SDUs
    /// explain
    #[test]
    fn any_capture(
        stamps in vec(vec(prop_oneof![0u32..100_000, any::<u32>()], 0..12), 0..3),
        interval in prop_oneof![0u32..10, Just(5_000), any::<u32>()],
    ) {
        let files: Vec<Vec<(u32, Vec<u8>)>> =
            stamps.iter().map(|f| f.iter().map(|&t| (t, vec![t as u8; 4])).collect()).collect();
        if let Ok(replay) = replay::align(&files, interval, 4) {
            for (channel, file) in replay.channels.iter().zip(&files) {
                prop_assert!(channel.len() <= 10 * file.len() + 9, "{} of {}", channel.len(), file.len());
            }
        }
    }
}
