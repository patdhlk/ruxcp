//! Reframing a byte stream into XCPonEth messages: TCP delivers
//! arbitrary chunks, so messages arrive split across chunk boundaries
//! or coalesced several-per-chunk. The [`frame::Reframer`] must yield
//! the same message sequence regardless of chunking (ISSUE_0002
//! verify criterion).

use ruxcp_transport::frame::{self, Reframer};

/// Three framed messages of different lengths back to back, as one
/// contiguous byte stream.
fn three_message_stream() -> (Vec<u8>, Vec<(u16, Vec<u8>)>) {
    let messages = vec![
        (0x0001, vec![0xFD]),
        (0x0002, vec![0xF5, 0x04]),
        (0xBEEF, vec![0xF6, 0x00, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12]),
    ];
    let stream = messages
        .iter()
        .flat_map(|(ctr, packet)| frame::encode(*ctr, packet))
        .collect();
    (stream, messages)
}

#[test]
fn reassembles_a_message_fed_byte_by_byte() {
    let message = frame::encode(0x1234, &[0xFF, 0x00]);
    let mut reframer = Reframer::new();
    let (last, head) = message.split_last().expect("non-empty");
    for byte in head {
        reframer.push(&[*byte]);
        assert_eq!(reframer.next_message(), None, "incomplete message yielded");
    }
    reframer.push(&[*last]);
    assert_eq!(reframer.next_message(), Some((0x1234, vec![0xFF, 0x00])));
    assert_eq!(reframer.next_message(), None);
}

#[test]
fn splits_coalesced_messages_out_of_one_chunk() {
    let (stream, messages) = three_message_stream();
    let mut reframer = Reframer::new();
    reframer.push(&stream);
    for expected in messages {
        assert_eq!(reframer.next_message(), Some(expected));
    }
    assert_eq!(reframer.next_message(), None);
}

#[test]
fn yields_the_same_messages_for_every_chunk_boundary() {
    let (stream, messages) = three_message_stream();
    for split in 0..=stream.len() {
        let mut reframer = Reframer::new();
        let mut got = Vec::new();
        for chunk in [&stream[..split], &stream[split..]] {
            reframer.push(chunk);
            while let Some(message) = reframer.next_message() {
                got.push(message);
            }
        }
        assert_eq!(got, messages, "messages differ for split at {split}");
    }
}

#[test]
fn zero_length_packet_is_a_complete_message() {
    let mut reframer = Reframer::new();
    reframer.push(&[0x00, 0x00, 0x07, 0x00]);
    assert_eq!(reframer.next_message(), Some((7, vec![])));
    assert_eq!(reframer.next_message(), None);
}
