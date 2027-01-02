//! Isochronous requests and the clock of their answers.

use super::*;

/// Contiguous packets of these lengths, and the data's length
fn packets(lengths: &[u32]) -> (Packets, u32) {
    let mut offset = 0;
    let list = lengths.iter().map(|&length| {
        let p = Packet { offset, length };
        offset += length;
        p
    });
    let list: Vec<Packet> = list.collect();
    (Packets { start_frame: 5, count: list.len() as u32, list: Some(list) }, offset)
}

type Answer<'a> = ([u32; 6], Vec<u8>, Vec<[u32; 4]>, &'a [u8]);

/// An answer: its header's fields after the first five, its data, and what
/// each packet has
fn parse(b: &[u8]) -> Answer<'_> {
    assert_eq!((be32(b, 0), [be32(b, 8), be32(b, 12), be32(b, 16)]), (RET_SUBMIT, [0; 3]));
    let header = [4, 20, 24, 28, 32, 36].map(|at| be32(b, at));
    let count = header[4] as usize;
    // Only a read's answer has data, and then as much as was moved
    let with_data = b.len() >= 48 + header[2] as usize + count * 16 && be32(b, 48) != 0;
    let data = if with_data { header[2] as usize } else { 0 };
    let end = 48 + data + count * 16;
    let list = b[48 + data..end].chunks(16).map(|d| [0, 4, 8, 12].map(|at| be32(d, at))).collect();
    (header, b[48..48 + data].to_vec(), list, &b[end..])
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A SCO packet of 48 bytes for link 9
fn sco(first: u8) -> Vec<u8> {
    [vec![9, 0, 48], (0..48).map(|i| first.wrapping_add(i) | 1).collect()].concat()
}

/// Alternate setting 2: 17 bytes a frame, 3 frames for a packet of 48 bytes
fn voice() -> Voice {
    let mut v = Voice::default();
    assert_eq!(v.select(2), Some(vec![]));
    v
}

#[test]
fn packets_after_the_data() {
    let mut bytes = Vec::new();
    for v in [0u32, 17, 0, 0, 17, 17, 0, 0xFFFF_FFEE, 0xAAAA_AAAA] {
        bytes.extend_from_slice(&v.to_be_bytes());
    }
    let mut rest = &bytes[..];
    assert_eq!(read_packets(&mut rest, 5, 2, 34).unwrap(), packets(&[17, 17]).0);
    assert_eq!(rest, [0xAA; 4]);
    // They do not fit the data: read all the same, for the next request
    for length in [0, 33] {
        let mut rest = &bytes[..];
        let bad = read_packets(&mut rest, 5, 2, length).unwrap();
        assert_eq!((bad.list, bad.count, rest.len()), (None, 2, 4));
    }
    assert!(read_packets(&mut &bytes[..31], 5, 2, 34).is_err());
    // Too large when added up
    let far = [u32::MAX, u32::MAX, 0, 0].map(u32::to_be_bytes).concat();
    assert_eq!(read_packets(&mut &far[..], 0, 1, 34).unwrap().list, None);
    // Two on the same bytes
    let twice = [0u32, 17, 0, 0, 0, 17, 0, 0].map(u32::to_be_bytes).concat();
    assert_eq!(read_packets(&mut &twice[..], 0, 2, 17).unwrap().list, None);
    // More than a request may have; and a number that is none
    let many = vec![0; 1025 * DESCRIPTOR];
    assert_eq!(read_packets(&mut &many[..], 0, 1025, 34).unwrap().list, None);
    assert!(read_packets(&mut &many[DESCRIPTOR..], 0, 1024, 34).unwrap().list.is_some());
    assert!(read_packets(&mut &many[..], 0, 0x8000_0000, 34).is_err());
}

#[test]
fn the_answers_layout() {
    let (list, length) = packets(&[17, 17, 17]);
    assert_eq!(length, 51);
    let list = list.list.unwrap();
    let data = [0x5A; 39];
    let r = reply(7, 5, 0, &list, &[(17, 0), (5, 0), (17, 0)], &data);
    assert_eq!(r.len(), 48 + 39 + 48);
    let (header, got, packets, _) = parse(&r);
    assert_eq!((header, got), ([7, 0, 39, 5, 3, 0], data.to_vec()));
    // The places are those of the request, whatever moved
    assert_eq!(packets, [[0, 17, 17, 0], [17, 17, 5, 0], [34, 17, 17, 0]]);
    let r = reply(8, 5, 0, &list, &[(17, 0), (0, NOT_MOVED), (17, 0)], &[]);
    let (header, _, packets, _) = parse(&r);
    assert_eq!((r.len(), header), (96, [8, 0, 34, 5, 3, 1]));
    assert_eq!(packets[1], [17, 17, 0, 0xFFFF_FFEE]);
}

#[test]
fn reads_follow_the_clock() {
    let mut v = voice();
    let t = Instant::now();
    let (six, _) = packets(&[17; 6]);
    assert_eq!(v.submit(1, true, &six, &[], t), None);
    assert_eq!(v.submit(2, true, &six, &[], t), None);
    v.deliver(&sco(1), t);
    assert_eq!(v.deadline(), Some(t + ms(3)));
    assert!(v.pass(t + ms(5), None).answers.is_empty());
    assert_eq!(v.deadline(), Some(t + ms(6)));
    // The 6th frame: a packet in the first three, then nothing
    let passed = v.pass(t + ms(6), None);
    let (header, data, list, rest) = parse(&passed.answers);
    assert_eq!((header, data), ([1, 0, 51, 5, 6, 0], sco(1)));
    assert_eq!(list.iter().map(|p| p[2]).collect::<Vec<_>>(), [17, 17, 17, 0, 0, 0]);
    assert!(rest.is_empty());
    // Looked at late: the clock goes on as if it had not been
    v.deliver(&sco(3), t);
    let passed = v.pass(t + ms(14), None);
    assert_eq!(parse(&passed.answers).1, sco(3));
    assert_eq!(v.submit(3, true, &six, &[], t + ms(14)), None);
    assert_eq!(v.reads.next, t + ms(12));
    v.pass(t + ms(18), None);
    // Without requests for longer: it starts anew
    assert_eq!(v.submit(4, true, &six, &[], t + ms(60)), None);
    assert_eq!(v.reads.next, t + ms(60));
}

#[test]
fn a_packet_spans_requests() {
    let mut v = voice();
    let t = Instant::now();
    let (two, _) = packets(&[17; 2]);
    (1..=3).for_each(|seq| assert_eq!(v.submit(seq, true, &two, &[], t), None));
    v.deliver(&sco(1), t);
    v.deliver(&sco(5), t);
    let answers = v.pass(t + ms(6), None).answers;
    let mut all = Vec::new();
    let mut rest = &answers[..];
    while !rest.is_empty() {
        let (header, data, _, after) = parse(rest);
        assert_eq!(header[2], 34);
        all.extend(data);
        rest = after;
    }
    assert_eq!(all, [sco(1), sco(5)].concat());
}

#[test]
fn old_voice_is_dropped_in_whole_packets() {
    let mut v = voice();
    let t = Instant::now();
    // Nobody reads: the latest ones wait
    (0..5).for_each(|i| v.deliver(&sco(i * 2 + 1), t + ms(50)));
    assert_eq!(v.waiting, [sco(7), sco(9)]);
    let (one, _) = packets(&[17]);
    let t = t + ms(50);
    assert_eq!(v.submit(1, true, &one, &[], t), None);
    v.pass(t + ms(1), None);
    // The first one is read in part, and stays
    (0..20).for_each(|i| v.deliver(&sco(i), t + ms(1)));
    assert_eq!((v.waiting.len(), &v.waiting[0], v.taken), (WAITING_MAX, &sco(7), 17));
    // Without the request that had its start, the rest goes
    assert_eq!(v.submit(2, true, &packets(&[17, 17]).0, &[], t + ms(1)), None);
    v.pass(t + ms(2), None);
    assert_eq!(v.taken, 34);
    assert!(v.unlink(2));
    assert_eq!((v.taken, v.waiting.len()), (0, WAITING_MAX - 1));
    assert!(!v.unlink(2));
}

#[test]
fn writes_give_whole_packets_at_their_time() {
    let mut v = voice();
    let t = Instant::now();
    // Two voice packets in one request of 6 frames
    let (six, length) = packets(&[17; 6]);
    let data = [sco(1), sco(3)].concat();
    assert_eq!(length as usize, data.len());
    assert_eq!(v.submit(1, false, &six, &data, t), None);
    assert!(v.writes());
    assert!(v.pass(t + ms(2), Some(4)).voice.is_empty());
    let h4 = |p: Vec<u8>| [vec![3], p].concat();
    let passed = v.pass(t + ms(3), Some(4));
    assert_eq!((passed.voice, passed.answers.len()), (vec![h4(sco(1))], 0));
    let passed = v.pass(t + ms(6), Some(4));
    assert_eq!(passed.voice, [h4(sco(3))]);
    let (header, _, list, _) = parse(&passed.answers);
    assert_eq!((passed.answers.len(), header), (48 + 6 * 16, [1, 0, 102, 5, 6, 0]));
    assert_eq!(list[5], [85, 17, 17, 0]);
    assert_eq!(v.deadline(), None);
}

/// What the adapter has left of Windows' voice moves the clock
#[test]
fn writes_follow_the_adapters_clock() {
    let run = |queued: Option<usize>| {
        let mut v = voice();
        let t = Instant::now();
        let (list, _) = packets(&[17; 300]);
        assert_eq!(v.submit(1, false, &list, &[0; 300 * 17], t), None);
        for i in 1..=100 {
            v.pass(t + ms(i), queued);
        }
        (v.writes.next, t + ms(100))
    };
    let (next, at) = run(Some(5));
    assert_eq!(next, at);
    assert_eq!(run(None).0.elapsed().as_millis(), next.elapsed().as_millis());
    let (next, at) = run(Some(8));
    // The last frame has not passed yet
    assert_eq!(next + FRAME, at + 99 * NUDGE);
    let (next, at) = run(Some(3));
    assert!(next < at + FRAME && next + 2 * FRAME > at);
}

#[test]
fn writes_go_early_when_the_adapter_runs_out() {
    let mut v = voice();
    let t = Instant::now();
    let (list, _) = packets(&[17; 30]);
    let data: Vec<u8> = (0..10).flat_map(|i| sco(i * 2 + 1)).collect();
    assert_eq!(v.submit(1, false, &list, &data, t), None);
    // A link just came up: four packets at once, and then with the clock
    assert_eq!(v.pass(t + ms(1), Some(0)).voice.len(), 4);
    assert_eq!(v.pass(t + ms(2), Some(1)).voice.len(), 0);
    assert_eq!(v.pass(t + ms(5), Some(3)).voice.len(), 1);
    // All of them, and no more
    assert_eq!(v.pass(t + ms(600), Some(0)).voice.len(), 5);
    assert_eq!(v.deadline(), None);
}

#[test]
fn a_write_that_is_gone_leaves_no_partial_packet() {
    let mut v = voice();
    let t = Instant::now();
    let (one, _) = packets(&[17]);
    assert_eq!(v.submit(1, false, &one, &sco(1)[..17], t), None);
    assert_eq!(v.submit(2, false, &one, &sco(1)[17..34], t), None);
    v.pass(t + ms(1), None);
    assert!(v.unlink(2));
    let (three, _) = packets(&[17; 3]);
    assert_eq!(v.submit(3, false, &three, &sco(3), t + ms(1)), None);
    assert_eq!(v.pass(t + ms(4), None).voice, [[vec![3], sco(3)].concat()]);
    // After a break, too
    assert_eq!(v.submit(4, false, &one, &sco(1)[..17], t + ms(4)), None);
    v.pass(t + ms(5), None);
    assert_eq!(v.submit(5, false, &three, &sco(5), t + ms(90)), None);
    assert_eq!(v.pass(t + ms(93), None).voice.len(), 1);
}

#[test]
fn refused_and_ended_requests() {
    let mut v = Voice::default();
    let t = Instant::now();
    let (two, _) = packets(&[17; 2]);
    // The alternate setting without voice
    let r = v.submit(1, true, &two, &[], t).unwrap();
    let (header, _, list, _) = parse(&r);
    assert_eq!(header, [1, STALL as u32, 0, 5, 2, 2]);
    assert_eq!(list[1], [17, 17, 0, NOT_MOVED as u32]);
    // The packets did not fit
    assert_eq!(v.select(2), Some(vec![]));
    let bad = Packets { start_frame: 5, list: None, count: 2000 };
    let r = v.submit(2, false, &bad, &[], t).unwrap();
    assert_eq!((r.len(), be32(&r, 32)), (48 + PACKETS_MAX * 16, PACKETS_MAX as u32));
    // Too many at once
    (0..REQUESTS_MAX).for_each(|i| assert_eq!(v.submit(i as u32, true, &two, &[], t), None));
    assert!(v.submit(500, true, &two, &[], t).is_some());
    // The setting changes: what waited is answered
    assert_eq!(v.select(7), None);
    let ended = v.select(0).unwrap();
    assert_eq!(ended.len(), REQUESTS_MAX * (48 + 32));
    assert_eq!(parse(&ended).0, [0, UNLINKED as u32, 0, 5, 2, 2]);
    assert_eq!((v.alternate(), v.deadline()), (0, None));
}
