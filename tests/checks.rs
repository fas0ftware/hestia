use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use hestia::alerts;
use hestia::checks::{self, Check, Limits, Status, Sys};
use hestia::cli;
use hestia::report::{self, Report};

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn sys(root: &Path) -> Sys {
    Sys {
        root: root.to_path_buf(),
        statvfs: Box::new(|mnt| match mnt {
            "/" => Some((100 << 30, 9 << 30, 1000, 900)), // 91% full
            "/boot/efi" => Some((1 << 30, 1 << 29, 0, 0)), // 50%
            "/media/my disk" => Some((1000 << 30, 900 << 30, 1000, 20)), // inodes 98% used
            _ => None,
        }),
        systemctl: Box::new(|args| {
            Some(if args.contains(&"--user") {
                "● backup.service loaded failed failed Nightly backup\n".into()
            } else {
                String::new()
            })
        }),
    }
}

fn machine() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    put(r, "proc/mounts", "/dev/nvme0n1p2 / ext4 rw 0 0\n/dev/nvme0n1p1 /boot/efi vfat rw 0 0\n\
         /dev/loop3 /snap/x/1 squashfs ro 0 0\ntmpfs /run tmpfs rw 0 0\n/dev/nvme0n1p2 /home/bind ext4 rw 0 0\n\
         /dev/sda1 /media/my\\040disk ext4 rw 0 0\n");
    put(r, "sys/block/nvme0n1/device/ioerr_cnt", "0x0\n");
    put(r, "sys/block/sda/device/ioerr_cnt", "0x3\n");
    put(r, "sys/block/sda/device/model", "JMS583\x1b[31m\n");
    put(r, "sys/block/loop0/device/ioerr_cnt", "0x9\n");
    put(r, "sys/class/hwmon/hwmon1/name", "acpitz\n");
    put(r, "sys/class/hwmon/hwmon1/temp1_input", "52000\n");
    put(r, "sys/class/hwmon/hwmon1/temp2_input", "-273000\n");
    put(r, "sys/class/hwmon/hwmon3/name", "nvme\n");
    put(r, "sys/class/hwmon/hwmon3/temp1_input", "81850\n");
    put(r, "sys/class/hwmon/hwmon3/temp1_label", "Composite\n");
    put(r, "sys/class/hwmon/hwmon3/temp1_max", "81850\n");
    put(r, "sys/class/hwmon/hwmon3/temp1_crit", "84850\n");
    put(r, "sys/class/power_supply/AC/type", "Mains\n");
    put(r, "sys/class/power_supply/BAT1/type", "Battery\n");
    put(r, "sys/class/power_supply/BAT1/charge_full", "2400000\n");
    put(
        r,
        "sys/class/power_supply/BAT1/charge_full_design",
        "3620000\n",
    );
    put(r, "sys/class/power_supply/BAT1/capacity", "77\n");
    put(r, "sys/class/power_supply/BAT1/status", "Discharging\n");
    put(r, "sys/class/power_supply/BAT1/cycle_count", "0\n");
    put(
        r,
        "sys/class/power_supply/hidpp_battery_0/type",
        "Battery\n",
    );
    put(
        r,
        "sys/class/power_supply/hidpp_battery_0/scope",
        "Device\n",
    );
    put(r, "sys/class/power_supply/hidpp_battery_0/capacity", "5\n");
    put(
        r,
        "sys/class/power_supply/hidpp_battery_0/model_name",
        "MX Master 3\n",
    );
    put(
        r,
        "proc/meminfo",
        "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    1200000 kB\n\
         SwapTotal:       4000000 kB\nSwapFree:        3900000 kB\n",
    );
    put(r, "proc/loadavg", "9.10 8.20 7.30 3/1200 4242\n");
    put(
        r,
        "proc/cpuinfo",
        "processor\t: 0\nmodel name\t: x\nprocessor\t: 1\nprocessor\t: 2\nprocessor\t: 3\n",
    );
    put(r, "proc/uptime", "172800.5 100.0\n");
    d
}

#[test]
fn disks_skip_loops_tmpfs_and_bind_mounts() {
    let d = machine();
    let c = checks::disks(&sys(d.path()), &Limits::default());
    assert_eq!(c.status, Status::Bad, "{c:?}");
    assert_eq!(c.details.len(), 3);
    assert!(c.details[0].starts_with("/: 91% used"));
    assert!(c.details[2].contains("/media/my disk") && c.details[2].contains("98% of inodes"));
    assert_eq!(c.summary, "/media/my disk is 98% full");
}

#[test]
fn expected_mounts_missing_read_only_and_present() {
    let d = machine();
    let r = d.path();
    let none = checks::expected_mounts(&sys(r), &Limits::default());
    assert!(none.is_none(), "nothing listed, no check");
    put(
        r,
        "proc/mounts",
        "/dev/nvme0n1p2 / ext4 rw 0 0\n/dev/sda1 /media/my\\040disk ntfs3 rw,nosuid 0 0\n\
         /dev/sdb1 /mnt/backup ext4 ro,relatime 0 0\n",
    );
    let lim = Limits {
        mounts: vec!["/media/my disk/".into()],
        ..Limits::default()
    };
    let c = checks::expected_mounts(&sys(r), &lim).unwrap();
    assert_eq!(
        (c.status, c.summary.as_str()),
        (Status::Ok, "1 expected mount(s) present")
    );
    assert_eq!(c.details, vec!["/media/my disk: mounted"]);
    let lim = Limits {
        mounts: vec![
            "/media/my disk".into(),
            "/mnt/backup".into(),
            "/run/media/me/Z\x1b[31m".into(),
        ],
        ..Limits::default()
    };
    let c = checks::expected_mounts(&sys(r), &lim).unwrap();
    assert_eq!(c.status, Status::Bad, "{c:?}");
    assert_eq!(c.details[1], "/mnt/backup: mounted read-only");
    assert_eq!(c.details[2], "/run/media/me/Z?[31m: not mounted");
    assert!(
        c.summary
            .starts_with("/mnt/backup: mounted read-only; /run/media/me/Z?[31m: not mounted"),
        "{}",
        c.summary
    );
    // a later mount over the same point is the one in use
    put(
        r,
        "proc/mounts",
        "/dev/sdb1 /mnt/backup ext4 ro 0 0\n/dev/sdb1 /mnt/backup ext4 rw 0 0\n",
    );
    let lim = Limits {
        mounts: vec!["/mnt/backup".into()],
        ..Limits::default()
    };
    assert_eq!(
        checks::expected_mounts(&sys(r), &lim).unwrap().status,
        Status::Ok
    );
    // the check sits right after disk space in the full list
    let ids: Vec<String> = checks::all(&sys(r), &lim)
        .into_iter()
        .map(|c| c.id)
        .take(2)
        .collect();
    assert_eq!(ids, ["disks", "mounts"]);
}

#[test]
fn a_dirty_ntfs_volume_warns_before_the_next_restart() {
    let d = machine();
    let r = d.path();
    let lim = Limits {
        mounts: vec!["/run/media/me/Z".into()],
        ..Limits::default()
    };
    let check = |mounts: &str, volinfo: Option<&str>| {
        put(r, "proc/mounts", mounts);
        let _ = fs::remove_dir_all(r.join("proc/fs/ntfs3"));
        if let Some(v) = volinfo {
            put(r, "proc/fs/ntfs3/sda1/volinfo", v);
        }
        checks::expected_mounts(&sys(r), &lim).unwrap()
    };
    let ntfs = "/dev/sda1 /run/media/me/Z ntfs3 rw,nosuid 0 0\n";
    let head = "ntfs3.1\n4096\n1000\n64\n60\n";
    let c = check(ntfs, Some(&format!("{head}dirty\ndirty\n")));
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.details,
        vec!["/run/media/me/Z: mounted, but marked dirty"]
    );
    assert!(c.summary.contains("next restart"), "{}", c.summary);
    // the last line alone is normal: the flag is set while a volume is mounted read-write
    let c = check(ntfs, Some(&format!("{head}clean\ndirty\n")));
    assert_eq!(c.status, Status::Ok);
    // no file, a short file, another filesystem, a strange device name: no claim
    assert_eq!(check(ntfs, None).status, Status::Ok);
    assert_eq!(check(ntfs, Some("ntfs3.1\ndirty\n")).status, Status::Ok);
    let dirty = format!("{head}dirty\ndirty\n");
    let ext4 = "/dev/sda1 /run/media/me/Z ext4 rw 0 0\n";
    assert_eq!(check(ext4, Some(&dirty)).status, Status::Ok);
    let odd = "/dev/../sda1 /run/media/me/Z ntfs3 rw 0 0\n";
    assert_eq!(check(odd, Some(&dirty)).status, Status::Ok);
}

#[test]
fn mounts_from_env_value() {
    assert_eq!(cli::mounts_from("").unwrap(), Vec::<String>::new());
    assert_eq!(
        cli::mounts_from(" /a : /b/c ::").unwrap(),
        vec!["/a", "/b/c"]
    );
    assert!(cli::mounts_from("/a:relative").is_err());
}

#[test]
fn disk_errors_and_hostile_model_names() {
    let d = machine();
    let c = checks::disk_errors(&sys(d.path()));
    assert_eq!(c.status, Status::Warn);
    assert_eq!(
        c.details,
        vec!["sda (JMS583?[31m): 3 I/O error(s) since boot"]
    );
}

#[test]
fn temperatures_use_the_sensor_limits() {
    let d = machine();
    let c = checks::temperatures(&sys(d.path()), &Limits::default());
    assert_eq!(
        c.status,
        Status::Warn,
        "81.85 reached the nvme max, below its 84.85 critical"
    );
    assert_eq!(c.summary, "hottest: nvme Composite at 82 °C");
    assert_eq!(
        c.details.len(),
        2,
        "the -273 °C reading of an unconnected sensor is skipped"
    );
    put(d.path(), "sys/class/hwmon/hwmon3/temp1_input", "90000\n");
    assert_eq!(
        checks::temperatures(&sys(d.path()), &Limits::default()).status,
        Status::Bad
    );
}

#[test]
fn battery_wear_and_device_batteries() {
    let d = machine();
    let out = checks::battery(&sys(d.path()), &Limits::default());
    assert_eq!(out[0].status, Status::Warn);
    assert!(
        out[0].summary.starts_with("BAT1 is 34% worn"),
        "{}",
        out[0].summary
    );
    assert!(
        !out[0].details.iter().any(|x| x.contains("cycles")),
        "a cycle count of 0 means not reported"
    );
    assert_eq!(out[1].id, "device-batteries");
    assert_eq!(out[1].details, vec!["MX Master 3: 5% left"]);
    let empty = tempfile::tempdir().unwrap();
    let none = checks::battery(&sys(empty.path()), &Limits::default());
    assert_eq!((none.len(), none[0].status), (1, Status::Ok));
}

#[test]
fn memory_load_services_reboot() {
    let d = machine();
    let s = sys(d.path());
    let lim = Limits::default();
    let m = checks::memory(&s, &lim);
    assert_eq!(m.status, Status::Warn, "7.5% available");
    let l = checks::load(&s, &lim);
    assert_eq!(l.status, Status::Warn, "7.3 on 4 CPUs");
    let u = checks::failed_units(&s);
    assert_eq!(u.status, Status::Bad);
    assert_eq!(u.details, vec!["backup.service (user): Nightly backup"]);
    let r = checks::reboot(&s);
    assert_eq!(
        (r.status, r.summary.as_str()),
        (Status::Ok, "no restart pending; up 2.0 days")
    );
    put(
        d.path(),
        "var/run/reboot-required",
        "*** System restart required ***\n",
    );
    put(
        d.path(),
        "var/run/reboot-required.pkgs",
        "linux-base\nlibc6\nlinux-base\n",
    );
    let r = checks::reboot(&s);
    assert_eq!(r.status, Status::Warn);
    assert_eq!(r.details, vec!["libc6", "linux-base"]);
    let no_systemctl = Sys {
        systemctl: Box::new(|_| None),
        ..sys(d.path())
    };
    assert_eq!(checks::failed_units(&no_systemctl).status, Status::Unknown);
}

#[test]
fn report_counts_text_and_changes() {
    let d = machine();
    let rep = Report::new(
        checks::all(&sys(d.path()), &Limits::default()),
        1_790_000_000,
    );
    assert_eq!(rep.time, "2026-09-21T14:13:20Z");
    assert_eq!(rep.status, Status::Bad);
    assert_eq!(rep.counts["bad"], 2);
    let text = rep.text(false);
    assert!(text.contains("BAD      Services") && text.contains("backup.service (user)"));
    let mut before = BTreeMap::new();
    before.insert("disks".to_string(), Status::Bad);
    before.insert("memory".to_string(), Status::Bad);
    before.insert("reboot".to_string(), Status::Warn);
    let ch: Vec<(String, Status)> = report::changes(&before, &rep)
        .into_iter()
        .map(|(c, b)| (c.id, b))
        .collect();
    assert!(ch.contains(&("reboot".into(), Status::Warn)), "recovered");
    assert!(ch.contains(&("services".into(), Status::Ok)), "new failure");
    assert!(
        !ch.iter().any(|(id, _)| id == "disks"),
        "still bad: no repeat"
    );
    assert!(
        !ch.iter().any(|(id, _)| id == "memory"),
        "bad -> warn is better, not news"
    );
}

#[test]
fn files_are_private_and_previous_round_trips() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let rep = Report::new(hestia::demo::checks(), 0);
    let p = d.path().join("st/last.json");
    report::save(&p, &report::previous_json(&rep)).unwrap();
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(p.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let back = report::load_previous(&p);
    assert_eq!(back["services"], Status::Bad);
    assert!(report::load_previous(&d.path().join("missing")).is_empty());
}

#[test]
fn alerts_title_priority_and_failure() {
    use std::sync::{Arc, Mutex};
    let rep = Report::new(hestia::demo::checks(), 0);
    let changes = report::changes(&BTreeMap::new(), &rep);
    let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let c2 = calls.clone();
    let post: alerts::Post = Box::new(move |_, h, body| {
        c2.lock().unwrap().push((
            h.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";"),
            body.to_string(),
        ));
        Ok(())
    });
    assert_eq!(
        alerts::send("https://ntfy.sh/t", "box", &changes, &post),
        changes.len()
    );
    let calls = calls.lock().unwrap();
    assert!(calls
        .iter()
        .any(|(h, b)| h.contains("Title=Hestia: Services on box")
            && h.contains("Priority=high")
            && b.contains("backup-nightly")));
    let failing: alerts::Post = Box::new(|_, _, _| Err("offline".into()));
    assert_eq!(
        alerts::send("https://ntfy.sh/t", "box", &changes, &failing),
        0
    );
    assert!(
        alerts::valid_url("https://ntfy.sh/topic")
            && !alerts::valid_url("file:///etc/passwd")
            && !alerts::valid_url("https:///x")
    );
}

#[test]
fn cli_parsing() {
    let a = |v: &[&str]| cli::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), true);
    let p = a(&["--save", "--json"]).unwrap();
    assert_eq!(
        (p.cmd.as_str(), p.save.as_deref(), p.json),
        ("check", Some(""), true)
    );
    assert_eq!(
        a(&["check", "--save", "/tmp/s.json", "-q"])
            .unwrap()
            .save
            .as_deref(),
        Some("/tmp/s.json")
    );
    assert_eq!(a(&["--save", "demo"]).unwrap().cmd, "demo");
    assert!(!a(&["--no-color"]).unwrap().color);
    assert!(a(&["--ntfy"]).is_err() && a(&["--bogus"]).is_err());
    assert_eq!(
        checks::octal_unescape("/media/my\\040disk"),
        "/media/my disk"
    );
}

#[test]
fn web_routes_are_read_only_and_local() {
    use hestia::web::route;
    let rep = || "{\"status\":\"ok\"}".to_string();
    let r = route("GET", "/", "127.0.0.1:8092", rep);
    assert_eq!(r.status, 200);
    assert!(String::from_utf8(r.body)
        .unwrap()
        .contains("<title>Hestia</title>"));
    assert_eq!(
        route("GET", "/api/report?x=1", "localhost:8092", rep).body,
        b"{\"status\":\"ok\"}"
    );
    assert_eq!(
        route("GET", "/static/hestia.svg", "[::1]:8092", rep).ctype,
        "image/svg+xml"
    );
    assert_eq!(
        route("GET", "/api/report", "evil.example:8092", rep).status,
        400,
        "DNS rebinding refused"
    );
    assert_eq!(route("POST", "/api/report", "127.0.0.1", rep).status, 405);
    assert_eq!(route("GET", "/../etc/passwd", "127.0.0.1", rep).status, 404);
    let a = |v: &[&str]| {
        cli::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), false).unwrap()
    };
    assert_eq!((a(&["web"]).cmd.as_str(), a(&["web"]).port), ("web", 8092));
    assert_eq!(a(&["web", "--port", "9000"]).port, 9000);
}

#[test]
fn history_keeps_weekly_battery_readings_for_years() {
    use hestia::history::{self, Sample};
    use std::collections::BTreeMap;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("history.jsonl");
    let day = 86400u64;
    let t0 = 1_790_000_000u64;
    let s = |t: u64, bat: f64| Sample {
        t,
        disks: BTreeMap::from([("/".to_string(), (100, 50))]),
        battery: Some(bat),
    };
    // a reading a day for 400 days, losing 0.02 points a day (7.3 a year)
    for i in 0..400u64 {
        history::record(&path, s(t0 + i * day, 99.0 - i as f64 * 0.02)).unwrap();
    }
    let all = history::load(&path);
    let now = t0 + 399 * day;
    let (long, recent): (Vec<&Sample>, Vec<&Sample>) =
        all.iter().partition(|x| x.t + history::KEEP + day < now); // thinned once a day
    assert!(recent.len() >= 90 && recent.iter().all(|x| !x.disks.is_empty()));
    assert!(
        long.iter().all(|x| x.disks.is_empty()),
        "old ones drop the disks"
    );
    assert!(long
        .windows(2)
        .all(|w| w[1].t - w[0].t >= history::LONG_EVERY));
    assert_eq!(long.first().unwrap().t, t0, "the very first reading stays");
    assert!(
        (43..=46).contains(&long.len()),
        "{} weekly readings",
        long.len()
    );
    // a rewrite happens once a day, not on every hourly run
    use std::os::unix::fs::MetadataExt;
    history::record(&path, s(now + 3600, 91.0)).unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    history::record(&path, s(now + 7200, 91.0)).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().ino(),
        inode,
        "appended, not rewritten"
    );

    let mut checks = vec![Check::new("battery", "Battery", Status::Ok, "ok")];
    history::battery_note(&mut checks, &history::load(&path), now, 30.0);
    assert_eq!(checks[0].details.len(), 2, "{:?}", checks[0].details);
    assert!(checks[0].details[0].starts_with("399 days ago it held 99%"));
    // 91% now, 70% (30% worn) at 7.3 points a year: about 2.9 years
    assert_eq!(
        checks[0].details[1],
        "about -7.3 points a year; 70% in about 2.9 years"
    );

    // after three years the oldest weekly readings go too
    let far = history::thin(vec![s(t0, 99.0), s(t0 + 4 * 365 * day, 80.0)]);
    assert_eq!(far.len(), 1);
}

#[test]
fn history_trend_and_battery_note() {
    use hestia::history::{self, Sample};
    use std::collections::BTreeMap;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("st/history.jsonl");
    let gib = 1u64 << 30;
    let day = 86400u64;
    let t0 = 1_790_000_000u64;
    let s = |t: u64, avail_root: u64, avail_data: u64, bat: f64| Sample {
        t,
        disks: BTreeMap::from([
            ("/".to_string(), (100 * gib, avail_root)),
            ("/data".to_string(), (500 * gib, avail_data)),
        ]),
        battery: Some(bat),
    };
    // 40 days: / loses 2 GiB a day, /data stays put, the battery goes from 98 to 94
    for i in 0..40u64 {
        history::record(
            &path,
            s(
                t0 + i * day,
                90 * gib - i * 2 * gib,
                300 * gib,
                98.0 - i as f64 * 0.1,
            ),
        )
        .unwrap();
    }
    assert_eq!(
        history::record(&path, s(t0 + 39 * day + 60, 1, 1, 1.0))
            .unwrap()
            .len(),
        40,
        "at most one an hour"
    );
    let all = history::load(&path);
    let now = t0 + 39 * day;
    let c = history::disk_trend(&all, now);
    // 12 GiB left at 2 GiB a day: 6 days -> bad
    assert_eq!(c.status, Status::Bad, "{c:?}");
    assert!(
        c.summary
            .starts_with("/ fills in about 6 days (+2.0 GiB/day"),
        "{}",
        c.summary
    );
    assert!(c.details.contains(&"/data: steady".to_string()));
    let mut checks = vec![Check::new("battery", "Battery", Status::Ok, "ok")];
    history::battery_note(&mut checks, &all, now, 30.0);
    assert_eq!(
        checks[0].details,
        vec!["39 days ago it held 98%, now 94% (-3.9 points)"]
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // not enough history yet
    let young = history::disk_trend(&all[..1], t0);
    assert_eq!(
        (young.status, young.summary.as_str()),
        (Status::Unknown, "collecting history: 0.0 of 2 days so far")
    );
    // a damaged line is skipped
    fs::write(
        &path,
        format!("garbage\n{}\n", serde_json::to_string(&all[0]).unwrap()),
    )
    .unwrap();
    assert_eq!(history::load(&path).len(), 1);
    // past 90 days a sample keeps only its battery reading
    history::record(&path, s(t0 + 120 * day, 50 * gib, 300 * gib, 90.0)).unwrap();
    let kept = history::load(&path);
    assert_eq!(kept.len(), 2);
    assert!(kept[0].disks.is_empty() && kept[0].battery == Some(98.0));
}

#[test]
fn slow_growth_is_ok_and_steady_disks_say_so() {
    use hestia::history::{self, Sample};
    use std::collections::BTreeMap;
    let gib = 1u64 << 30;
    let mk = |i: u64, avail: u64| Sample {
        t: 1_790_000_000 + i * 86400,
        disks: BTreeMap::from([("/".to_string(), (100 * gib, avail))]),
        battery: None,
    };
    let slow: Vec<Sample> = (0..10).map(|i| mk(i, 80 * gib - i * gib / 4)).collect(); // 256 MiB a day, 77 GiB left
    let c = history::disk_trend(&slow, slow[9].t);
    assert_eq!(c.status, Status::Ok);
    assert!(
        c.summary.starts_with("no disk will be full within a month"),
        "{}",
        c.summary
    );
    let flat: Vec<Sample> = (0..10).map(|i| mk(i, 80 * gib)).collect();
    assert_eq!(
        history::disk_trend(&flat, flat[9].t).summary,
        "disks steady over the last 9 days"
    );
}

#[test]
fn cooling_fans_and_throttling() {
    let d = machine();
    let r = d.path();
    let lim = Limits::default();
    assert!(
        checks::cooling(&sys(r), &lim).is_none(),
        "no fans, no counters: no check"
    );

    put(r, "sys/class/hwmon/hwmon5/name", "hp\n");
    put(r, "sys/class/hwmon/hwmon5/fan1_input", "0\n");
    put(r, "sys/class/hwmon/hwmon5/fan2_input", "0\n");
    put(r, "sys/class/hwmon/hwmon5/fan2_label", "GPU\x1b[2J\n");
    let c = checks::cooling(&sys(r), &lim).unwrap();
    assert_eq!(
        (c.status, c.summary.as_str()),
        (Status::Ok, "fans stopped (cool, so that is normal)")
    );
    assert_eq!(c.details, ["hp fan1: 0 RPM", "hp GPU?[2J: 0 RPM"]);

    put(r, "sys/class/hwmon/hwmon3/temp1_input", "88000\n"); // above the 85 °C warning
    let c = checks::cooling(&sys(r), &lim).unwrap();
    assert_eq!(
        (c.status, c.summary.as_str()),
        (Status::Warn, "all fans are stopped at 88 °C")
    );

    put(r, "sys/class/hwmon/hwmon5/fan1_input", "3100\n");
    put(r, "sys/class/hwmon/hwmon5/fan2_input", "999999\n"); // nonsense: skipped
    let c = checks::cooling(&sys(r), &lim).unwrap();
    assert_eq!(
        (c.status, c.summary.as_str()),
        (Status::Ok, "1 fan(s), fastest 3100 RPM")
    );

    for cpu in ["cpu0", "cpu1"] {
        put(
            r,
            &format!("sys/devices/system/cpu/{cpu}/thermal_throttle/core_throttle_count"),
            "3\n",
        );
        put(
            r,
            &format!("sys/devices/system/cpu/{cpu}/thermal_throttle/package_throttle_count"),
            "5\n",
        );
    }
    let c = checks::cooling(&sys(r), &lim).unwrap();
    assert_eq!(
        c.summary,
        "1 fan(s), fastest 3100 RPM, CPU slowed down for heat 11 times since boot"
    );
    assert!(c
        .details
        .contains(&"throttled since boot: 6 times (cores), 5 (package)".to_string()));
    assert!(checks::all(&sys(r), &lim).iter().any(|c| c.id == "cooling"));
}

#[test]
fn disk_errors_against_this_boots_first_count() {
    use hestia::history;
    let d = machine();
    let r = d.path();
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("disk-errors.json");
    let run = |save: bool| {
        let mut found = vec![checks::disk_errors(&sys(r))];
        history::apply_disk_errors(&sys(r), &path, save, &mut found);
        found.remove(0)
    };
    // no boot id: the raw counter, as before
    assert_eq!(run(true).status, Status::Warn);
    assert!(!path.exists());

    put(r, "proc/sys/kernel/random/boot_id", "boot-1\n");
    let first = run(true);
    assert_eq!(
        first.status,
        Status::Warn,
        "the first check of a boot cannot tell when they happened"
    );
    let quiet = run(true);
    assert_eq!(
        quiet.status,
        Status::Ok,
        "3 errors from plug-in time, none since"
    );
    assert_eq!(
        quiet.details,
        vec!["sda (JMS583?[31m): 3 error(s) before the first check of this boot, none since"]
    );

    put(r, "sys/block/sda/device/ioerr_cnt", "0x5\n");
    let new = run(true);
    assert_eq!(new.status, Status::Warn);
    assert_eq!(
        new.details,
        vec!["sda (JMS583?[31m): 2 new I/O error(s) since the first check of this boot (5 in all)"]
    );
    assert_eq!(
        run(true).status,
        Status::Warn,
        "new errors keep warning until the next boot"
    );
    assert_eq!(
        run(false).status,
        Status::Warn,
        "the web page reads the same baseline"
    );

    put(r, "sys/block/sda/device/ioerr_cnt", "0x1\n"); // plugged in again: the counter started over
    assert_eq!(run(true).status, Status::Ok);

    put(r, "sys/block/sda/device/ioerr_cnt", "0x10\n");
    put(r, "proc/sys/kernel/random/boot_id", "boot-2\n");
    assert_eq!(run(true).status, Status::Warn);
    assert_eq!(
        run(true).status,
        Status::Warn,
        "16 errors are always worth a look"
    );

    let stored: history::ErrorBaseline =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(stored.boot, "boot-2");
    assert_eq!(stored.counts.get("sda"), Some(&16));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
