# Hestia

![Version](https://img.shields.io/badge/version-0.8.0-blue)
![Rust](https://img.shields.io/badge/rust-1.82%2B-orange)
![Root](https://img.shields.io/badge/root-not%20needed-brightgreen)
![License](https://img.shields.io/badge/license-MIT-green)

**Hestia answers one question: is this laptop healthy?** Disk space, disks
that report I/O errors, temperatures, how worn the battery is, a wireless
mouse about to die, memory and swap, a CPU that has been busy for too long,
services that failed, and a restart that updates are waiting for.

It reads `/proc`, `/sys` and `systemctl`, needs no root and changes nothing.
One static-ish binary, a status file for the
[Olympos](https://github.com/fas0ftware/olympos) dashboard, and phone alerts
(ntfy) **only when something changes**: a check that gets worse, or recovers.

![Hestia: every health check with its status (fictional machine)](docs/web.png)
<sub>`hestia web`: a read-only page at `http://127.0.0.1:8092/` that runs the checks on every refresh (`--demo`: the fictional machine shown here).</sub>

From the terminal:

```
$ hestia demo
Hestia 0.1.0 · 2026-11-24T16:41:43Z

WARN     Disk space         / is 91% full
                            /: 91% used, 41.2 GiB free of 467.9 GiB
                            /boot/efi: 6% used, 1.0 GiB free of 1.1 GiB
                            /media/data: 54% used, 420.6 GiB free of 931.5 GiB
OK       Disk errors        no I/O errors reported since boot
OK       Temperatures       hottest: k10temp Tctl at 61 °C
OK       Cooling            2 fan(s), fastest 2380 RPM
                            hp fan1: 2380 RPM
                            hp fan2: 2210 RPM
WARN     Battery            BAT0 is 34% worn: it holds 66% of what it did when new; plan a replacement
                            holds 66% of its design capacity
                            charge 80% (Discharging)
                            612 charge cycles
WARN     Wireless devices   1 device battery(ies) almost empty
                            MX Master 3: 8% left
OK       Memory             48% available
OK       CPU load           0.84 over 15 minutes on 12 CPU(s)
BAD      Services           1 service(s) failed: see journalctl -u <name> (add --user for user services)
                            backup-nightly.service (user): Nightly backup
WARN     Restart            a restart is pending to finish updates (2 package(s))
                            linux-image-6.8.0-49-generic
                            libc6

4 ok · 4 warn · 1 bad · 0 unknown
```
<sub>(fictional machine)</sub>

## Checks

| Check | Warn | Bad | Read from |
|---|---|---|---|
| Disk space | 85% of space *or* inodes | 95% | `/proc/mounts` + `statvfs`; real filesystems only (no snaps, tmpfs, loop devices; a bind mount counts once) |
| Disk errors | I/O errors after this boot's first check, or 10+ in all | | `/sys/block/*/device/ioerr_cnt` |
| Disk trend | a disk full within 30 days at the rate of the last two weeks | within 7 days | Hestia's own history (below) |
| Temperatures | the sensor's own `max`, at most 85 °C | its `crit`, at most 95 °C | `/sys/class/hwmon`; unconnected sensors (−273 °C) are skipped |
| Cooling | every fan at 0 RPM while a sensor is over the temperature warning (85 °C) | | `/sys/class/hwmon/*/fanN_input`; Intel's `thermal_throttle` counters (times the CPU slowed itself down for heat since boot) are shown too. A stopped fan on a cool machine is normal. Left out on machines that report no fans and no counters |
| Battery | 30% worn | 50% worn | `/sys/class/power_supply`: full vs design capacity, charge, cycles |
| Wireless devices | a mouse or keyboard battery at 15% or less | | power supplies with `scope=Device` |
| Memory | under 10% available, or swap over 80% used | under 5% | `/proc/meminfo` (`MemAvailable`, not "free") |
| CPU load | 15-minute load over 1.5 per CPU | | `/proc/loadavg`, `/proc/cpuinfo` |
| Services | | any failed system or user unit | `systemctl --failed` and `systemctl --user --failed` |
| Restart | updates wait for a restart | | `/run/reboot-required(.pkgs)` (Debian, Ubuntu) |

### History

Every run adds a sample to `~/.local/state/hestia/history.jsonl` (at most one an hour, `0600`):
each disk's size and free space, and the battery's health. Samples stay whole for 90 days;
after that one battery reading a week is kept for three years, without the disks (a few
kilobytes). From two days on,
**Disk trend** fits a line through the last two weeks and says when the fastest-filling disk
would be full ("/ fills in about 23 days, +1.8 GiB/day"); under 50 MiB a day a disk counts as
steady. After a month, the battery check adds how much it held then and now; after half a
year also the pace from all readings and when it would reach the warning level ("about -7.3
points a year; 70% in about 2.9 years").

A check that cannot be read (no sensors in a VM, no systemd) is `unknown` and
does not make the overall status worse. Every limit can be changed in the
environment: `HESTIA_DISK_WARN`, `HESTIA_DISK_BAD`, `HESTIA_TEMP_WARN`,
`HESTIA_TEMP_BAD`, `HESTIA_WEAR_WARN`, `HESTIA_WEAR_BAD`, `HESTIA_MEM_WARN`,
`HESTIA_MEM_BAD`, `HESTIA_LOAD_WARN`.

**Mounts** (optional): list the mount points that must always be there, such as
an external data drive your projects or backups live on:

```sh
# ~/.config/hestia/env
HESTIA_MOUNTS=/run/media/me/Data:/mnt/backup
```

A listed point that is not mounted is `bad`; one mounted read-only is `warn`.
A drive that was unplugged without unmounting can come back "dirty" and refuse
to mount, and everything that runs from it stops without a word: this check
turns that into an alert the next time the timer runs. An NTFS drive that is
mounted but marked dirty is `warn` too: it works now, and will probably not
mount after the next restart, so repair it before that.

## Install

```sh
git clone https://github.com/fas0ftware/hestia && cd hestia
cargo build --release
./target/release/hestia
./contrib/install.sh target/release/hestia   # ~/.local/bin/hestia + a user timer every 15 minutes
```

`./contrib/install.sh --remove` takes it away again. Without a local Rust
toolchain, build in a container:
`docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo build --release`.

### Phone alerts

```sh
# ~/.config/hestia/env
HESTIA_NTFY_URL=https://ntfy.sh/a-long-random-topic
```

The timer then pushes a message when a check turns `warn` or `bad` ("Services
on laptop: mnemosyne-maintain.service failed"), and again when it is `ok`
("recovered"). A check that stays bad is not repeated every 15 minutes. If a
push fails, the change is sent again on the next run.

## Commands

| Command | Does |
|---|---|
| `hestia` / `hestia check` | Run every check; `--json`, `--save [PATH]` (status file), `--ntfy URL`, `-q`, `--no-color` |
| `hestia demo [--json]` | A fictional machine |
| `hestia web [--port 8092] [--demo]` | A read-only page on 127.0.0.1 that runs the checks on every refresh |
| `hestia --version` / `--help` | |

The status file (`~/.local/state/hestia/status.json`, mode `0600`) is the
`--json` report: version, time, overall `status`, `counts`, and every check
with `id`, `title`, `status`, `summary` and `details`.

## Security

- **Read-only, no root.** Files under `/proc` and `/sys`, `statvfs`, and
  `systemctl --failed`; nothing is written except Hestia's own state.
- **Device text is untrusted.** Sensor labels, disk models and service
  descriptions are reduced to printable ASCII and capped before they are
  printed, saved or pushed (a USB disk can name itself anything, including
  terminal escape sequences).
- **Owner-only files** (`0600` in a `0700` directory), written atomically.

## Tests

```sh
cargo test        # 12 tests on a fake /sys and /proc, no root
cargo clippy --all-targets -- -D warnings
```

The tests build a fake machine in a temporary directory: mounts with a space
in the name, a snap and a bind mount, a disk with I/O errors and an escape
sequence in its model, an NVMe at its `max` temperature, a disconnected sensor,
a worn battery, a nearly empty mouse, low memory, a busy CPU, a failed user
service, a pending restart; plus the change detection behind the alerts, file
permissions and argument parsing. CI also runs a real check of the runner and
`cargo audit`.

On the author's laptop the first real run found a failed user service (a
backup maintenance job) and an external SSD that had reported three I/O
errors since boot.

## Roadmap

- SMART health of disks (needs root or a `smartctl` drop-in: optional).
- ~~Battery health history, to see wear over months.~~ Done in 0.7.
- ~~Fan speeds and CPU throttling.~~ Done in 0.5 (*Cooling*).

## Changelog

- **0.8.0** – *Mounts* warns while there is still time: an NTFS drive that is mounted but marked dirty (read from `/proc/fs/ntfs3/*/volinfo`, no root) works now and is refused by the `ntfs3` driver at the next mount, so everything on it would be gone after a restart.
- **0.7.0** – Battery wear over years: past 90 days the history keeps one battery reading a week for three years instead of dropping it, and from half a year on the battery check adds the pace per year and when the battery would reach the warning level.
- **0.6.0** – *Disk errors* against this boot's first count. The kernel counter also counts commands a USB bridge refused (a SMART query when the disk is plugged in), so a USB disk could stay yellow for days over three harmless errors. Now the first check of a boot warns, the counts are remembered (`~/.local/state/hestia/disk-errors.json`, mode 600), and later checks warn only about errors that came after that, or when there are 10 or more. A replugged disk starts over.
- **0.5.0** – *Cooling*: fan speeds, a warning for fans standing still while the machine is hot, and Intel heat-throttling counters.
- **0.3.0** – History and trends: a sample an hour for 90 days; *Disk trend* (when the fastest-filling disk would be full, from the last two weeks) and the battery's change over a month or more. Rust 1.82.
- **0.2.0** – `hestia web`: a read-only page on 127.0.0.1 (no new dependency: a small server on `std::net`, GET only, Host header checked against DNS rebinding, strict CSP, values inserted as text). Menu entry through FA Apps.
- **0.1.0** – Disks, I/O errors, temperatures, battery wear, device batteries, memory, load, failed services, pending restart; ntfy on change; status file for Olympos.

## License

[MIT](LICENSE)
