// SPDX-License-Identifier: AGPL-3.0-only

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use super::{StreamError, begin_frame, live_u32, live_u64, read_command, write_all};

#[test]
fn integers_are_little_endian() {
    assert_eq!(live_u32(&[0x78, 0x56, 0x34, 0x12]), 0x1234_5678);
    assert_eq!(live_u64(&[1, 2, 3, 4, 5, 6, 7, 8]), 0x0807_0605_0403_0201);
}

#[test]
fn begin_frame_layout_is_stable() {
    let frame = begin_frame(0x1122_3344_5566_7788, 0xaabb_ccdd);
    assert_eq!(frame[..7], [11, 14, 0, 0, 0, 0x0d, 1]);
    assert_eq!(
        frame[7..15],
        [0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]
    );
    assert_eq!(frame[15..], [0xdd, 0xcc, 0xbb, 0xaa]);
}

/// More than any default socket buffer holds, so a write must wait.
const LARGE: usize = 4 << 20;
const COMMAND: [u8; 16] = [0x0e, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 0, 0];

fn pair() -> (UnixStream, UnixStream) {
    UnixStream::pair().expect("socketpair")
}

fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|index| (index % 251) as u8).collect()
}

#[test]
fn write_ends_cleanly_when_the_receiver_closes_mid_write() {
    let (worker, receiver) = pair();
    let closer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(receiver); // closes with megabytes of the packet unread
    });
    let start = Instant::now();
    let result = write_all(worker.as_raw_fd(), &pattern(LARGE), 5000.0);
    assert_eq!(result, Err(StreamError::Disconnected));
    assert!(start.elapsed() < Duration::from_secs(4));
    closer.join().expect("closer");
    // The reset is still a disconnect for whatever is written next.
    let again = write_all(worker.as_raw_fd(), &[1, 2, 3], 5000.0);
    assert_eq!(again, Err(StreamError::Disconnected));
}

#[test]
fn write_ends_cleanly_when_the_receiver_is_already_gone() {
    let (worker, receiver) = pair();
    drop(receiver);
    let result = write_all(worker.as_raw_fd(), &pattern(64), 5000.0);
    assert_eq!(result, Err(StreamError::Disconnected));
}

#[test]
fn write_reports_a_connected_receiver_that_never_reads_as_stalled() {
    let (worker, _receiver) = pair();
    let start = Instant::now();
    let result = write_all(worker.as_raw_fd(), &pattern(LARGE), 200.0);
    assert_eq!(result, Err(StreamError::Stalled));
    assert!(start.elapsed() >= Duration::from_millis(190));
}

#[test]
fn write_delivers_every_byte_to_a_slow_reader() {
    let (worker, mut receiver) = pair();
    let reader = thread::spawn(move || {
        let mut received = Vec::new();
        let mut chunk = vec![0u8; 100_000];
        loop {
            thread::sleep(Duration::from_millis(1));
            match receiver.read(&mut chunk).expect("read") {
                0 => return received,
                count => received.extend_from_slice(&chunk[..count]),
            }
        }
    });
    let bytes = pattern(LARGE + 4099);
    assert_eq!(write_all(worker.as_raw_fd(), &bytes, 5000.0), Ok(()));
    drop(worker);
    assert!(reader.join().expect("reader") == bytes);
}

#[test]
fn write_rejects_a_descriptor_that_is_not_a_socket() {
    let file = std::fs::File::open("/dev/null").expect("/dev/null");
    let result = write_all(file.as_raw_fd(), &[0], 5000.0);
    assert_eq!(result, Err(StreamError::Failed(libc::ENOTSOCK)));
}

#[test]
fn read_ends_cleanly_on_reset_after_delivering_queued_commands() {
    let (mut worker, mut receiver) = pair();
    worker.write_all(&pattern(4096)).expect("unread output");
    receiver.write_all(&COMMAND).expect("command");
    drop(receiver); // closes without reading the worker's output
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(Some(COMMAND)));
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(None));
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(None));
}

#[test]
fn read_ends_cleanly_when_the_receiver_closes_while_it_waits() {
    let (mut worker, receiver) = pair();
    worker.write_all(&pattern(4096)).expect("unread output");
    let closer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(receiver);
    });
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(None));
    closer.join().expect("closer");
}

#[test]
fn read_ends_cleanly_on_an_orderly_close() {
    let (worker, receiver) = pair();
    drop(receiver);
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(None));
}

#[test]
fn read_drops_a_command_cut_short_by_the_close() {
    let (worker, mut receiver) = pair();
    receiver.write_all(&COMMAND[..8]).expect("half a command");
    drop(receiver);
    // The half command belongs to a session that no longer exists.
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(None));
}

#[test]
fn read_reassembles_a_split_command_and_times_out_on_half_of_one() {
    let (worker, mut receiver) = pair();
    let sender = thread::spawn(move || {
        receiver.write_all(&COMMAND[..5]).expect("first part");
        thread::sleep(Duration::from_millis(50));
        receiver.write_all(&COMMAND[5..]).expect("second part");
        receiver.write_all(&COMMAND[..8]).expect("half a command");
        receiver
    });
    assert_eq!(read_command(worker.as_raw_fd(), 1000.0), Ok(Some(COMMAND)));
    let receiver = sender.join().expect("sender");
    let stalled = read_command(worker.as_raw_fd(), 150.0);
    assert_eq!(stalled, Err(StreamError::Stalled));
    drop(receiver);
}
