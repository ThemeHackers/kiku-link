use std::io::Read;
use std::net::{TcpListener, TcpStream};

use super::super::{CANCELLED, UNLINK};
use super::*;

/// Requests, and the end where they come out
fn requests() -> (Requests, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    (Requests::new(stream), listener.accept().unwrap().0)
}

fn numbers(stream: &mut TcpStream, count: usize) -> Vec<u32> {
    let mut bytes = vec![0; count * 4];
    stream.read_exact(&mut bytes).unwrap();
    bytes.as_chunks().0.iter().map(|n| u32::from_be_bytes(*n)).collect()
}

fn up(air_mode: u8) -> Vec<u8> {
    [&[4, 0x2C, 17, 0, 9, 0][..], &[0; 13], &[air_mode]].concat()
}

#[test]
fn the_interface_follows_the_voice_link() {
    let (mut requests, mut server) = requests();
    requests.on_event(&up(2)).unwrap();
    // SET_INTERFACE to 2, and two reads of 10 frames
    assert_eq!(numbers(&mut server, 12), [1, 1, 0, OUT, CONTROL, 0, 0, 0, 0, 0, 0x010B_0200, 0x0100_0000]);
    for sequence in [2, 3] {
        assert_eq!(numbers(&mut server, 12), [1, sequence, 0, IN, VOICE, 2, 170, 0, 10, 0, 0, 0]);
        let packets = numbers(&mut server, 40);
        assert_eq!(packets[36..], [153, 17, 0, 0]);
    }
    // 60 bytes of the host: a packet of 48 in 3 frames, and 12 wait
    requests.write_voice(&[&[9, 0, 60][..], &[5; 60]].concat()).unwrap();
    assert_eq!(numbers(&mut server, 12), [1, 4, 0, OUT, VOICE, 2, 51, 0, 3, 0, 0, 0]);
    let mut data = [0; 51];
    server.read_exact(&mut data).unwrap();
    assert_eq!((&data[..3], &data[3..]), (&[9, 0, 48][..], &[5; 48][..]));
    assert_eq!(numbers(&mut server, 12), [0, 17, 0, 0, 17, 17, 0, 0, 34, 17, 0, 0]);
    // Not its link
    requests.write_voice(&[&[8, 0, 48][..], &[5; 48]].concat()).unwrap();
    requests.on_event(&[4, 5, 4, 0, 8, 0, 0x13]).unwrap();
    // The link ends: what is queued is cancelled, and the bandwidth given up
    requests.on_event(&[4, 5, 4, 0, 9, 0, 0x13]).unwrap();
    for (sequence, target) in [(5, 2), (6, 3), (7, 4)] {
        assert_eq!(numbers(&mut server, 12)[..6], [UNLINK, sequence, 0, 0, 0, target]);
    }
    assert_eq!(numbers(&mut server, 12)[10..], [0x010B_0000, 0x0100_0000]);
    // mSBC: half the bytes
    requests.on_event(&up(3)).unwrap();
    assert_eq!(numbers(&mut server, 12)[10..], [0x010B_0100, 0x0100_0000]);
    assert_eq!(numbers(&mut server, 12)[6], 90);
}

#[test]
fn wrong_answers_are_noticed() {
    let answer = |n: &[i32]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
    let good = answer(&[0, 17, 17, 0, 17, 17, 5, 0]);
    assert!(check_packets(&[17, 17], &good, 22).is_ok());
    assert!(check_packets(&[17, 17], &good, 34).is_err());
    for wrong in [[0, 17, 17, 0, 5, 17, 5, 0], [0, 17, 18, 0, 17, 17, 4, 0], [0, 17, 22, 0, 17, 17, 0, CANCELLED]] {
        assert!(check_packets(&[17, 17], &answer(&wrong), 22).is_err());
    }
}
