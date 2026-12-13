use super::*;

fn quiet() -> Reading {
    Reading {
        mbps: 32.5,
        target_kbps: 40_000,
        rtt_ms: 20.5,
        fps: 60,
        decode_ms: 2.4,
        scale_pct: 100,
        ..Default::default()
    }
}

#[test]
fn sustained_spikes_trigger_once_and_distinguish_rate_cuts() {
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(1), quiet());
    let mut bad = Reading {
        loss_pct: 3.25,
        rtt_ms: 94.0,
        target_kbps: 20_000,
        cut: Some(RateCut::Delay),
        scale_pct: 75,
        ..quiet()
    };
    stream.record(Duration::from_secs(2), bad);
    bad.target_kbps -= 1_000;
    stream.record(Duration::from_secs(3), bad);
    stream.record(Duration::from_secs(4), quiet());
    bad.cut = Some(RateCut::Decoder);
    stream.record(Duration::from_secs(5), bad);
    let report = stream.finish().unwrap();
    assert_eq!(report.event_rows(), &[1, 4]);
    assert_eq!(
        report.rows[1].events().collect::<Vec<_>>(),
        [Event::Latency, Event::Loss, Event::Scale, Event::DelayCut]
    );
    assert_eq!(report.rows[4].events().last(), Some(Event::DecodeCut));
}

#[test]
fn inactivity_missing_scale_and_falling_goodput_are_not_rate_cuts() {
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(1), quiet());
    stream.record(
        Duration::from_secs(2),
        Reading {
            mbps: 0.5,
            scale_pct: 0,
            ..quiet()
        },
    );
    stream.record(
        Duration::from_secs(3),
        Reading {
            target_kbps: 5_000,
            ..quiet()
        },
    );
    stream.record(
        Duration::from_secs(12),
        Reading {
            rtt_ms: 200.0,
            scale_pct: 50,
            target_kbps: 1_000,
            cut: Some(RateCut::Loss),
            ..quiet()
        },
    );
    assert!(stream.report().event_rows().is_empty());
    assert!(Recorder::start().finish().is_none());
}

#[test]
fn compact_storage_roundtrips_with_bounded_retention_and_export_lifetime() {
    let dir = std::env::temp_dir().join(crate::model::new_id("recaps"));
    let archive = Archive::new(&dir);
    assert_eq!(archive.list().unwrap(), Vec::<u64>::new());
    assert!(!dir.exists());
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(1), quiet());
    stream.record(
        Duration::from_secs(2),
        Reading {
            loss_pct: 4.25,
            fec_repaired: 320,
            target_kbps: 15_000,
            cut: Some(RateCut::Loss),
            ..quiet()
        },
    );
    let mut report = stream.finish().unwrap();
    for i in 0..=KEEP as u64 {
        report.started_ms = i;
        archive.save(&report).unwrap();
    }
    assert_eq!(archive.list().unwrap(), [5, 4, 3, 2, 1]);
    let opened = archive.load(5).unwrap();
    assert_eq!(opened.rows, report.rows);
    assert_eq!(opened.event_rows(), &[1]);
    let export = archive.export(&opened).unwrap();
    let path = export.path().to_owned();
    let csv = std::fs::read_to_string(&path).unwrap();
    let mut lines = csv.lines();
    let header = lines.next().unwrap();
    assert!(header.contains(",fec_repaired_shards,"));
    assert!(header.contains("rate_cut_loss"));
    assert!(header.ends_with(",stream_interrupted,video_stalled"));
    for forbidden in ["host", "address", "credential", "route", "device", "token"] {
        assert!(!header.contains(forbidden));
    }
    assert_eq!(
        lines.next().unwrap(),
        "5,1000,32500,40000,20.500,60,0.00,2.4,100,0,0,0,0,0,0,0,0,0,0,0"
    );
    assert_eq!(
        lines.next().unwrap(),
        "5,2000,32500,15000,20.500,60,4.25,2.4,100,320,0,1,0,1,0,0,0,0,0,0"
    );
    assert_eq!(lines.next(), None);
    drop(export);
    assert!(!path.exists());
    assert_eq!(
        std::fs::metadata(dir.join("network-recaps/5.pfnr"))
            .unwrap()
            .len(),
        6 + 2 * 29
    );
    archive.delete(5).unwrap();
    assert!(archive.load(5).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn repaired_shards_do_not_count_as_lost_frames() {
    let mut stream = Recorder::start();
    let window = StatsSnapshot {
        window_ms: 1_000,
        received: 30,
        lost: 0,
        fec: 320,
        ..Default::default()
    };
    let reading = Reading::from_hud(&window, None).unwrap();
    stream.record(Duration::from_secs(1), reading);
    stream.record(Duration::from_secs(2), reading);
    let report = stream.finish().unwrap();
    assert!(report.event_rows().is_empty());
    let first = report.rows[0];
    assert_eq!(first.loss_bp, 0);
    assert_eq!(first.fec_repaired, 320);
    assert_eq!(first.merge(report.rows[1]).fec_repaired, 640);
}

#[test]
fn a_stall_requires_repeated_arrivals_and_a_measured_zero_output() {
    let mut stream = Recorder::start();
    let mut snap = StatsSnapshot {
        window_ms: 1_000,
        received: 30,
        ..Default::default()
    };
    let read = |s: &StatsSnapshot| Reading::from_hud(s, None).unwrap();
    assert!(!read(&snap).no_output);
    snap.decoded = Some(30);
    snap.presented = Some(0);
    let stalled = read(&snap);
    assert!(stalled.no_output);
    snap.received = 0;
    let quiet = read(&snap);
    assert!(!quiet.no_output);
    snap.received = 30;
    snap.presented = Some(1);
    snap.window_ms = 3_000;
    let sparse = read(&snap);
    assert_eq!(sparse.fps, 0);
    assert!(!sparse.no_output);
    snap.presented = None;
    snap.decoded = Some(0);
    let undecoded = read(&snap);
    assert!(undecoded.no_output);

    for (i, reading) in [
        stalled, quiet, quiet, stalled, sparse, stalled, stalled, stalled, sparse, undecoded,
        undecoded,
    ]
    .into_iter()
    .enumerate()
    {
        stream.record(Duration::from_secs(i as u64), reading);
    }
    let report = stream.finish().unwrap();
    assert_eq!(report.event_rows(), [6, 10]);
    for &index in report.event_rows() {
        assert!(report.samples()[index].events().eq([Event::Stall]));
    }
    let dir = std::env::temp_dir().join(crate::model::new_id("recap-stall"));
    let archive = Archive::new(&dir);
    archive.save(&report).unwrap();
    let saved = archive.load(report.started_ms()).unwrap();
    let csv = archive.export(&saved).unwrap();
    let text = std::fs::read_to_string(csv.path()).unwrap();
    assert_eq!(text.lines().filter(|line| line.ends_with(",1")).count(), 2);
    drop(csv);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn retries_mark_one_window_and_reset_the_baseline_for_recovery() {
    let mut stream = Recorder::start();
    stream.interrupted();
    assert!(stream.report().samples().is_empty());
    stream.record(Duration::from_secs(1), quiet());
    stream.interrupted();
    stream.interrupted();
    stream.record(
        Duration::from_secs(2),
        Reading {
            rtt_ms: 150.0,
            scale_pct: 50,
            ..quiet()
        },
    );
    stream.record(
        Duration::from_secs(3),
        Reading {
            loss_pct: 6.0,
            ..quiet()
        },
    );
    stream.interrupted();
    let report = stream.finish().unwrap();
    assert_eq!(report.event_rows(), [0, 2]);
    assert_eq!(
        report.rows[0].events().collect::<Vec<_>>(),
        [Event::Interrupted]
    );
    assert_eq!(
        report.rows[2].events().collect::<Vec<_>>(),
        [Event::Loss, Event::Interrupted]
    );

    let dir = std::env::temp_dir().join(crate::model::new_id("recap-retry"));
    let archive = Archive::new(&dir);
    archive.save(&report).unwrap();
    let saved = archive.load(report.started_ms()).unwrap();
    assert_eq!(saved.samples(), report.samples());
    let csv = archive.export(&saved).unwrap();
    let data = std::fs::read_to_string(csv.path()).unwrap();
    let flags: Vec<_> = data
        .lines()
        .skip(1)
        .map(|s| s.rsplit(',').nth(1).unwrap())
        .collect();
    assert_eq!(flags, ["1", "0", "1"]);
    drop(csv);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_long_session_keeps_the_first_incident_and_the_latest_window() {
    let mut stream = Recorder::start();
    let count = LIMIT + LIMIT / 2;
    for i in 0..count {
        let r = if i >= LIMIT {
            Reading {
                mbps: 10.0,
                ..quiet()
            }
        } else if i == 1 {
            Reading {
                loss_pct: 7.0,
                rtt_ms: 80.0,
                ..quiet()
            }
        } else {
            quiet()
        };
        stream.record(Duration::from_secs(i as u64), r);
    }
    let report = stream.finish().unwrap();
    assert!(report.grouped());
    assert_eq!(report.rows.len(), LIMIT);
    assert_eq!(report.rows[0].loss_bp, 700);
    assert_eq!(report.rows[0].rtt_us, 80_000);
    assert_eq!(report.event_rows(), &[0]);
    assert_eq!(
        report.rows.last().unwrap().elapsed_ms,
        (count as u32 - 1) * 1000
    );
    assert_eq!(report.mean_kbps(), 25_000);

    let dir = std::env::temp_dir().join(crate::model::new_id("recap-day"));
    let archive = Archive::new(&dir);
    archive.save(&report).unwrap();
    let opened = archive.load(report.started_ms()).unwrap();
    assert!(opened.grouped());
    assert_eq!(opened.mean_kbps(), 25_000);
    assert_eq!(opened.samples(), report.samples());
    assert_eq!(opened.event_rows(), report.event_rows());
    let csv = archive.export(&opened).unwrap();
    assert_eq!(
        std::fs::read_to_string(csv.path()).unwrap().lines().count(),
        LIMIT + 1
    );
    drop(csv);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_archives_are_rejected_without_hiding_valid_sessions() {
    use std::fs;
    let dir = std::env::temp_dir().join(crate::model::new_id("bad-recap"));
    let archive = Archive::new(&dir);
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(1), quiet());
    stream.record(Duration::from_secs(2), quiet());
    let mut report = stream.finish().unwrap();
    report.started_ms = 1;
    archive.save(&report).unwrap();

    let root = dir.join("network-recaps");
    let good = fs::read(root.join("1.pfnr")).unwrap();
    let bad = root.join("2.pfnr");
    for (index, value) in [
        (0, 0),
        (4, 3),
        (5, 2),
        (25, 255),
        (28, 101),
        (30, 4),
        (36, 0),
    ] {
        let mut bytes = good.clone();
        bytes[index] = value;
        fs::write(&bad, bytes).unwrap();
        assert!(archive.load(2).is_err(), "corrupt byte {index}");
    }
    fs::write(&bad, &good[..good.len() - 1]).unwrap();
    assert!(archive.load(2).is_err());
    fs::File::options()
        .write(true)
        .open(&bad)
        .unwrap()
        .set_len((6 + 29 * (LIMIT + 1)) as u64)
        .unwrap();
    assert!(archive.load(2).is_err());
    fs::write(root.join("3.csv"), "").unwrap();
    fs::write(root.join("04.pfnr"), "").unwrap();
    fs::create_dir(root.join("5.pfnr")).unwrap();
    assert_eq!(archive.list().unwrap(), [2, 1]);
    assert_eq!(archive.load(1).unwrap().samples(), report.samples());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reopening_cleans_stale_scratch_files_but_preserves_live_exports() {
    use std::fs;
    let dir = std::env::temp_dir().join(crate::model::new_id("interrupted"));
    let archive = Archive::new(&dir);
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(1), quiet());
    let report = stream.finish().unwrap();
    let export = archive.export(&report).unwrap();
    let scratch = export.path().parent().unwrap();
    let partial = scratch.join("saving-123456789abc");
    let csv = scratch.join("PTFEnhanced-0-net-123456789abc.csv");
    let unrelated = scratch.join("other.csv");
    for path in [&partial, &csv, &unrelated] {
        fs::File::create(path)
            .unwrap()
            .set_modified(UNIX_EPOCH)
            .unwrap();
    }
    let _ = Archive::new(&dir);
    assert!(!partial.exists() && !csv.exists());
    assert!(unrelated.exists() && export.path().exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(export.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(export);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn loss_hysteresis_and_controller_reasons_stay_independent() {
    let mut stream = Recorder::start();
    stream.record(Duration::from_secs(0), quiet());
    for (i, (loss_pct, reason)) in [
        (2.0, RateCut::Loss),
        (1.0, RateCut::Repairs),
        (2.5, RateCut::Delay),
        (0.9, RateCut::Encoder),
        (2.1, RateCut::Decoder),
    ]
    .into_iter()
    .enumerate()
    {
        stream.record(
            Duration::from_secs(i as u64 + 1),
            Reading {
                loss_pct,
                target_kbps: 39_000 - 1_000 * i as u32,
                cut: Some(reason),
                ..quiet()
            },
        );
    }
    let rows = stream.report().samples();
    let events = |i: usize| rows[i].events().collect::<Vec<_>>();
    assert_eq!(events(1), [Event::Loss, Event::LossCut]);
    assert_eq!(events(2), [Event::RepairCut]);
    assert_eq!(events(3), [Event::DelayCut]);
    assert_eq!(events(4), [Event::EncodeCut]);
    assert_eq!(events(5), [Event::Loss, Event::DecodeCut]);
}
