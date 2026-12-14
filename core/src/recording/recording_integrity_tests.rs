//! `RecordingIntegrity::problems`: one sentence per incomplete part, empty exactly when complete.

use super::{DeviceIntegrity, RecordingIntegrity};

fn device(label: &str) -> DeviceIntegrity {
    DeviceIntegrity {
        device_id: 1,
        label: label.to_string(),
        complete: true,
        io_failures: 0,
        truncated_streams: Vec::new(),
        writer_panicked: false,
        lost_before_writing: 0,
    }
}

fn whole(devices: Vec<DeviceIntegrity>) -> RecordingIntegrity {
    RecordingIntegrity {
        devices,
        journal_complete: true,
        journal_io_failures: 0,
        journal_truncated: false,
        consumer_complete: true,
    }
}

#[test]
fn problems_name_every_cause_of_an_incomplete_device() {
    let mut d = device("Neon lab");
    d.complete = false;
    d.io_failures = 1240;
    d.truncated_streams = vec!["gaze.csv".to_string(), "scene.mp4".to_string()];
    d.writer_panicked = true;
    d.lost_before_writing = 3;
    let r = whole(vec![d.clone(), device("G3 lab")]);
    assert_eq!(
        r.problems(),
        vec![
            "Neon lab: 1,240 disk writes failed, gaze.csv cut short when closing, \
             scene.mp4 cut short when closing, recording writer stopped, data lost before writing"
        ]
    );

    let mut one = device("Neon lab");
    one.complete = false;
    one.io_failures = 1;
    assert_eq!(whole(vec![one]).problems(), vec!["Neon lab: 1 disk write failed"]);

    let mut lost = device("Neon lab");
    lost.complete = false;
    lost.lost_before_writing = 7;
    assert_eq!(whole(vec![lost]).problems(), vec!["Neon lab: data lost before writing"]);

    let mut unknown = device("Neon lab");
    unknown.complete = false;
    assert_eq!(whole(vec![unknown]).problems(), vec!["Neon lab: incomplete (see footer.json integrity)"]);

    let mut big = device("Neon lab");
    big.complete = false;
    big.io_failures = 1_234_567;
    assert_eq!(whole(vec![big]).problems(), vec!["Neon lab: 1,234,567 disk writes failed"]);

    let mut small = device("Neon lab");
    small.complete = false;
    small.io_failures = 999;
    assert_eq!(whole(vec![small]).problems(), vec!["Neon lab: 999 disk writes failed"]);
}

#[test]
fn problems_name_journal_and_consumer_causes() {
    let mut r = whole(vec![device("Neon lab")]);
    r.journal_complete = false;
    r.journal_io_failures = 1;
    assert_eq!(r.problems(), vec!["journal: 1 row not written"]);

    r.journal_io_failures = 1240;
    r.journal_truncated = true;
    assert_eq!(r.problems(), vec!["journal: 1,240 rows not written", "journal cut short when closing"]);

    r.journal_io_failures = 0;
    r.journal_truncated = false;
    assert_eq!(r.problems(), vec!["journal incomplete (see footer.json)"]);

    r.journal_complete = true;
    r.journal_io_failures = 5;
    r.consumer_complete = false;
    assert_eq!(r.problems(), vec!["consumer rows (notes) lost"]);
}

/// Sentences name streams in words; any `video.{ext}` is the scene video; footer data keeps file names.
#[test]
fn problems_name_streams_in_words() {
    let mut d = device("Neon lab");
    d.complete = false;
    d.truncated_streams = ["gazes.jsonl.zst", "poses.jsonl.zst", "video_index.jsonl.zst", "video.h264", "video.mp4", "other.bin"]
        .map(String::from)
        .to_vec();
    let r = whole(vec![d.clone()]);
    assert_eq!(
        r.problems(),
        vec![
            "Neon lab: gaze rows cut short when closing, surface pose rows cut short when closing, \
             video index cut short when closing, scene video cut short when closing, \
             scene video cut short when closing, other.bin cut short when closing"
        ]
    );
    assert_eq!(r.devices[0].truncated_streams, d.truncated_streams, "footer keeps file names");
}

#[test]
fn problems_empty_exactly_when_complete() {
    // Flags in order: device complete, io_failures, truncated stream, writer_panicked,
    // lost_before_writing, journal_complete, journal_io_failures, journal_truncated,
    // consumer_complete.
    const K: u32 = 9;
    for mask in 0u32..(1 << K) {
        let bit = |i: u32| mask & (1 << i) != 0;
        let mut d = device("Neon lab");
        d.complete = bit(0);
        d.io_failures = u64::from(bit(1)) * 2;
        if bit(2) {
            d.truncated_streams = vec!["gaze.csv".to_string()];
        }
        d.writer_panicked = bit(3);
        d.lost_before_writing = u64::from(bit(4));
        let mut r = whole(vec![d, device("G3 lab")]);
        r.journal_complete = bit(5);
        r.journal_io_failures = u64::from(bit(6));
        r.journal_truncated = bit(7);
        r.consumer_complete = bit(8);
        let problems = r.problems();
        assert_eq!(problems.is_empty(), r.complete(), "mask {mask:#b}: {problems:?}");
        assert!(problems.iter().all(|p| !p.is_empty()), "mask {mask:#b}");
    }
}
