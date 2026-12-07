//! Pure parsers for what the sources read. Each takes the text of a file or a
//! command's output, so they are tested on every platform with synthetic
//! samples.

use crate::model::{CpuTimes, Memory, ProcRow, TopProcs};

// ------------------------------------------------------------------ Linux

/// The aggregate `cpu` line of `/proc/stat`:
/// `cpu user nice system idle iowait irq softirq steal guest guest_nice`.
/// Idle time is idle + iowait; guest time is already inside user and nice.
pub fn proc_stat_cpu(text: &str) -> Option<CpuTimes> {
    let line = text.lines().find(|l| {
        l.strip_prefix("cpu")
            .is_some_and(|r| r.starts_with(char::is_whitespace))
    })?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    if v.len() < 4 {
        return None;
    }
    let field = |i: usize| v.get(i).copied().unwrap_or(0);
    let total = (0..v.len().min(8))
        .map(field)
        .try_fold(0u64, |a, x| a.checked_add(x))?;
    let idle = field(3).checked_add(field(4))?;
    Some(CpuTimes {
        busy: total.saturating_sub(idle),
        total,
    })
}

/// `/proc/meminfo`: used = MemTotal - MemAvailable (kB in the file).
pub fn meminfo(text: &str) -> Option<Memory> {
    let kb = |key: &str| -> Option<u64> {
        let rest = text
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?;
        rest.split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    };
    let total = kb("MemTotal")?;
    let avail = kb("MemAvailable").or_else(|| {
        // Very old kernels: free + buffers + cached as a fallback.
        kb("MemFree")?
            .checked_add(kb("Buffers").unwrap_or(0))?
            .checked_add(kb("Cached").unwrap_or(0))
    })?;
    Some(Memory {
        total_bytes: total,
        used_bytes: total.saturating_sub(avail),
    })
}

/// `/proc/uptime`: the first number, whole seconds.
pub fn proc_uptime(text: &str) -> Option<u64> {
    let s: f64 = text.split_whitespace().next()?.parse().ok()?;
    (s.is_finite() && s >= 0.0).then_some(s as u64)
}

/// `/proc/loadavg`: the first three numbers.
pub fn loadavg(text: &str) -> Option<[f64; 3]> {
    let t = text.trim().trim_start_matches('{').trim_end_matches('}');
    let v: Vec<f64> = t
        .split_whitespace()
        .take(3)
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

/// `PRETTY_NAME` from `/etc/os-release` (or `NAME VERSION_ID` without it).
pub fn os_release_name(text: &str) -> Option<String> {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    get("PRETTY_NAME").or_else(|| match (get("NAME"), get("VERSION_ID")) {
        (Some(n), Some(v)) => Some(format!("{n} {v}")),
        (n, _) => n,
    })
}

/// A thermal zone's `temp` file: millidegrees Celsius.
pub fn milli_celsius(text: &str) -> Option<f64> {
    let m: i64 = text.trim().parse().ok()?;
    let c = m as f64 / 1000.0;
    // Outside this range the sensor is not reporting a real value.
    (-60.0..=150.0).contains(&c).then_some(c)
}

/// A `/sys/class/net/<if>/operstate` value: is the link up?
pub fn operstate_up(text: &str) -> bool {
    text.trim() == "up"
}

/// `systemctl --failed --plain --no-legend`: one unit per line, the unit
/// name is the first column.
pub fn failed_units(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            // Some versions prefix a status marker.
            let l = l.trim_start().trim_start_matches(['●', '*']);
            l.split_whitespace().next().map(str::to_string)
        })
        .collect()
}

/// `timedatectl show -p NTPSynchronized --value`: yes / no.
pub fn yes_no(text: &str) -> Option<bool> {
    match text.trim() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

// ------------------------------------------------------------------ macOS

/// `sysctl -n kern.boottime`: `{ sec = 1700000000, usec = 123 } Tue ...`.
pub fn mac_boottime(text: &str) -> Option<u64> {
    let rest = text.split("sec =").nth(1)?;
    rest.trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// `vm_stat` plus `hw.memsize`: used = total - (free + inactive +
/// speculative) pages. The page size is read from the first line.
pub fn mac_memory(vm_stat: &str, memsize: &str) -> Option<Memory> {
    let total: u64 = memsize.trim().parse().ok()?;
    let page: u64 = vm_stat
        .lines()
        .next()?
        .split("page size of")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |key: &str| -> u64 {
        vm_stat
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| {
                r.trim_start_matches(':')
                    .trim()
                    .trim_end_matches('.')
                    .parse()
                    .ok()
            })
            .unwrap_or(0)
    };
    let free = pages("Pages free")
        .saturating_add(pages("Pages inactive"))
        .saturating_add(pages("Pages speculative"));
    Some(Memory {
        total_bytes: total,
        used_bytes: total.saturating_sub(free.saturating_mul(page)),
    })
}

// -------------------------------------------------------------- processes

/// How many rows each top list keeps.
pub const TOP_N: usize = 5;

/// One `/proc/<pid>/stat`: the short command name, CPU ticks used so far
/// (user + system) and the resident pages. The name sits in parentheses and
/// may itself contain spaces and parentheses, so the fields are counted from
/// the last `)`.
pub fn proc_pid_stat(text: &str) -> Option<(String, u64, u64)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let name = clean_name(&text[open + 1..close]);
    // fields after the name, starting at field 3 (state)
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let at = |n: usize| -> Option<u64> { rest.get(n - 3)?.parse().ok() };
    let ticks = at(14)?.checked_add(at(15)?)?;
    let rss_pages = at(24)?;
    Some((name, ticks, rss_pages))
}

/// A process name reduced to what may be shown: printable ASCII, at most 15
/// characters (the kernel's limit), the last path part if it has one.
pub fn clean_name(raw: &str) -> String {
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let s: String = base
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(15)
        .collect();
    let s = s.trim();
    if s.is_empty() { "?".into() } else { s.into() }
}

/// The top lists from every process seen: by CPU (rows with some CPU, most
/// first) and by resident memory. Ties break by name so the order is stable.
pub fn top_procs(mut rows: Vec<ProcRow>, with_cpu: bool) -> TopProcs {
    let total = rows.len() as u32;
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    let mut by_mem = rows.clone();
    by_mem.sort_by_key(|r| std::cmp::Reverse(r.rss_bytes));
    by_mem.truncate(TOP_N);
    let mut by_cpu: Vec<ProcRow> = if with_cpu {
        rows.into_iter().filter(|r| r.cpu_pct >= 0.05).collect()
    } else {
        Vec::new()
    };
    by_cpu.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    by_cpu.truncate(TOP_N);
    TopProcs {
        by_cpu,
        by_mem,
        total,
    }
}

/// macOS `ps -Ao pcpu=,rss=,comm=`: CPU %, resident kB, command path.
pub fn mac_ps(text: &str) -> Vec<ProcRow> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let cpu: f64 = it.next()?.parse().ok()?;
            let rss_kb: u64 = it.next()?.parse().ok()?;
            // skip the two numbers, keep the rest (a path may have spaces)
            let mut rest = l.trim_start();
            for _ in 0..2 {
                rest = rest
                    .trim_start_matches(|c: char| !c.is_whitespace())
                    .trim_start();
            }
            if rest.is_empty() || !cpu.is_finite() {
                return None;
            }
            Some(ProcRow {
                name: clean_name(rest),
                cpu_pct: cpu.max(0.0),
                rss_bytes: rss_kb.saturating_mul(1024),
            })
        })
        .collect()
}

/// `apt-get -s upgrade`: one `Inst <package> ...` line per package it would
/// upgrade or install.
pub fn apt_pending(text: &str) -> u32 {
    text.lines().filter(|l| l.starts_with("Inst ")).count() as u32
}

/// `sea-YYYY-MM-DD.flynnosx` -> `YYYY-MM-DD`; anything else is not a backup
/// file. The date must be a real-looking calendar date.
pub fn sea_backup_date(file_name: &str) -> Option<String> {
    let d = file_name.strip_prefix("sea-")?.strip_suffix(".flynnosx")?;
    let b = d.as_bytes();
    let ok = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !ok {
        return None;
    }
    let (m, day): (u32, u32) = (d[5..7].parse().ok()?, d[8..10].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&day)).then(|| d.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat() {
        let t = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 50 2 25 400 10 1 1 0 0 0\nintr 1 2\n";
        let c = proc_stat_cpu(t).unwrap();
        assert_eq!(c.total, 980);
        assert_eq!(c.busy, 160);
        // Old kernels have only four columns.
        assert_eq!(
            proc_stat_cpu("cpu 1 2 3 4\n").unwrap(),
            CpuTimes { busy: 6, total: 10 }
        );
        assert!(proc_stat_cpu("cpu0 1 2 3 4\n").is_none());
        assert!(proc_stat_cpu("cpu 1 2\n").is_none());
        assert!(proc_stat_cpu("cpu 1 x 3 4\n").is_none());
        assert!(proc_stat_cpu("cpu 18446744073709551615 1 0 0\n").is_none());
    }

    #[test]
    fn meminfo_used_is_total_minus_available() {
        let t = "MemTotal:        8000000 kB\nMemFree:          100000 kB\nMemAvailable:    5000000 kB\n";
        let m = meminfo(t).unwrap();
        assert_eq!(m.total_bytes, 8_000_000 * 1024);
        assert_eq!(m.used_bytes, 3_000_000 * 1024);
        let old = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 250 kB\n";
        assert_eq!(meminfo(old).unwrap().used_bytes, 600 * 1024);
        assert!(meminfo("MemFree: 1 kB\n").is_none());
        // The key must match whole: MemTotalX is not MemTotal.
        assert!(meminfo("MemTotalX: 5 kB\nMemAvailable: 1 kB\n").is_none());
        // Overflow is None, not a panic.
        assert!(meminfo("MemTotal: 18446744073709551615 kB\nMemAvailable: 1 kB\n").is_none());
    }

    #[test]
    fn small_files() {
        assert_eq!(proc_uptime("1051200.55 4000000.10\n"), Some(1_051_200));
        assert_eq!(proc_uptime("-1 0"), None);
        assert_eq!(
            loadavg("0.52 0.58 0.59 1/389 12345\n"),
            Some([0.52, 0.58, 0.59])
        );
        assert_eq!(loadavg("{ 1.50 1.25 1.00 }\n"), Some([1.5, 1.25, 1.0]));
        assert_eq!(loadavg("0.1 0.2"), None);
        assert_eq!(milli_celsius("58123\n"), Some(58.123));
        assert_eq!(milli_celsius("-273000"), None);
        assert_eq!(milli_celsius("abc"), None);
        assert!(operstate_up("up\n"));
        assert!(!operstate_up("down\n"));
        assert!(!operstate_up("unknown"));
        assert_eq!(yes_no("yes\n"), Some(true));
        assert_eq!(yes_no("no"), Some(false));
        assert_eq!(yes_no("maybe"), None);
    }

    #[test]
    fn os_release() {
        let t = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\n";
        assert_eq!(os_release_name(t).unwrap(), "Debian GNU/Linux 13 (trixie)");
        assert_eq!(
            os_release_name("NAME=Alpine\nVERSION_ID=3.21\n").unwrap(),
            "Alpine 3.21"
        );
        assert_eq!(os_release_name("NAME=Arch\n").unwrap(), "Arch");
        assert_eq!(os_release_name("PRETTY_NAME=\"\"\n"), None);
    }

    #[test]
    fn systemctl_failed() {
        let t = "backup.service loaded failed failed Nightly backup\n● radio.service loaded failed failed Radio bridge\n\n";
        assert_eq!(failed_units(t), ["backup.service", "radio.service"]);
        assert!(failed_units("").is_empty());
    }

    #[test]
    fn mac() {
        assert_eq!(
            mac_boottime("{ sec = 1700000000, usec = 42 } Tue Nov 14 22:13:20 2023\n"),
            Some(1_700_000_000)
        );
        assert_eq!(mac_boottime("garbage"), None);
        let vm = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               10000.\nPages active:                            200000.\nPages inactive:                           50000.\nPages speculative:                         5000.\n";
        let m = mac_memory(vm, "17179869184\n").unwrap();
        assert_eq!(m.total_bytes, 17_179_869_184);
        assert_eq!(m.used_bytes, 17_179_869_184 - 65_000 * 16384);
        assert!(mac_memory("no header\n", "1").is_none());
    }
    #[test]
    fn pid_stat_with_awkward_names() {
        let line = "42 (my (odd) name) S 1 42 42 0 -1 4194560 100 0 0 0 150 50 0 0 20 0 1 0 100 1000 300 18446744073709551615";
        let (n, ticks, rss) = proc_pid_stat(line).unwrap();
        assert_eq!(n, "my (odd) name");
        assert_eq!(ticks, 200);
        assert_eq!(rss, 300);
        assert_eq!(proc_pid_stat("garbage"), None);
        assert_eq!(proc_pid_stat("1 (x) S 1"), None);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("/usr/bin/firefox"), "firefox");
        assert_eq!(clean_name("a\u{1b}[2Jb"), "a[2Jb");
        assert_eq!(clean_name("\u{7}"), "?");
        assert_eq!(clean_name("abcdefghijklmnopqrstu").len(), 15);
    }

    #[test]
    fn top_lists_order_and_cut() {
        let rows: Vec<ProcRow> = (0..8)
            .map(|i| ProcRow {
                name: format!("p{i}"),
                cpu_pct: if i == 7 { 0.0 } else { i as f64 },
                rss_bytes: (10 - i as u64) * 1000,
            })
            .collect();
        let t = top_procs(rows.clone(), true);
        assert_eq!(t.total, 8);
        assert_eq!(t.by_cpu.len(), TOP_N);
        assert_eq!(t.by_cpu[0].name, "p6");
        assert_eq!(t.by_mem[0].name, "p0");
        assert!(t.by_cpu.iter().all(|r| r.cpu_pct > 0.0));
        assert!(top_procs(rows, false).by_cpu.is_empty());
    }

    #[test]
    fn mac_ps_lines() {
        let out = "  3.2  123456 /Applications/My App.app/Contents/MacOS/My App\n 0.0 100 /sbin/launchd\nbad line\n";
        let r = mac_ps(out);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "My App");
        assert_eq!(r[0].rss_bytes, 123_456 * 1024);
        assert_eq!(r[1].name, "launchd");
    }

    #[test]
    fn apt_and_backup_names() {
        assert_eq!(apt_pending("Inst a [1] (2)\nConf a\nInst b (3)\n"), 2);
        assert_eq!(apt_pending("Reading package lists...\n"), 0);
        assert_eq!(
            sea_backup_date("sea-2026-12-05.flynnosx").as_deref(),
            Some("2026-12-05")
        );
        for bad in [
            "sea-2026-12-05.flynnosx.tmp",
            "sea-2026-13-05.flynnosx",
            "sea-26-12-05.flynnosx",
            "sea-2026-12-0x.flynnosx",
            "../sea-2026-12-05.flynnosx",
            "sea-2026-12-05",
        ] {
            assert_eq!(sea_backup_date(bad), None, "{bad}");
        }
    }
}
