//! The assertion list. Every check prints one line and appends one row to a
//! tab-separated file; `summary` turns the file into the job summary table.

use std::io::Write;

pub struct Report {
    path: Option<String>,
    pub failed: usize,
    pub total: usize,
}

impl Report {
    pub fn new(path: Option<String>) -> Report {
        Report {
            path,
            failed: 0,
            total: 0,
        }
    }

    pub fn check(&mut self, group: &str, name: &str, pass: bool, detail: impl AsRef<str>) -> bool {
        let detail = detail.as_ref().replace(['\t', '\n'], " ");
        println!(
            "{} [{group}] {name}: {detail}",
            if pass { "PASS" } else { "FAIL" }
        );
        self.total += 1;
        if !pass {
            self.failed += 1;
        }
        if let Some(p) = &self.path
            && let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
        {
            let _ = writeln!(
                f,
                "{}\t{group}\t{name}\t{detail}",
                if pass { "PASS" } else { "FAIL" }
            );
        }
        pass
    }
}

/// Markdown for the job summary from the rows file contents. Returns the text
/// and whether every row passed (and there was at least one).
pub fn summary(rows: &str) -> (String, bool) {
    let mut out = String::from(
        "### Home Assistant testbench: assertions\n\n| result | group | assertion | detail |\n|---|---|---|---|\n",
    );
    let (mut n, mut bad) = (0, 0);
    for line in rows.lines() {
        let c: Vec<&str> = line.splitn(4, '\t').collect();
        if c.len() < 3 {
            continue;
        }
        n += 1;
        if c[0] != "PASS" {
            bad += 1;
        }
        let esc = |s: &str| s.replace('|', "\\|");
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            if c[0] == "PASS" { "pass" } else { "**FAIL**" },
            esc(c[1]),
            esc(c[2]),
            esc(c.get(3).copied().unwrap_or(""))
        ));
    }
    out.push_str(&format!("\n{n} assertions, {bad} failed.\n"));
    (out, n > 0 && bad == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_and_flags_failures() {
        let (t, ok) = summary("PASS\tg\tone\tfine\nFAIL\tg\ttwo\twrong | pipe\n");
        assert!(!ok);
        assert!(t.contains("2 assertions, 1 failed") && t.contains("wrong \\| pipe"));
        assert!(summary("PASS\tg\tone\t\n").1);
        assert!(!summary("").1, "no assertions is not a pass");
    }
}
