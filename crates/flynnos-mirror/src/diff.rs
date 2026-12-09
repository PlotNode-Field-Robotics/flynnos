//! A small line diff for reports, and the list of formatting classes that
//! separate two texts.

use crate::norm::{FormatClass, norm_with};

const CONTEXT: usize = 3;
const MAX_LINES: usize = 200;
/// Above this many cells the middle of the diff is shown as one replace.
const MAX_CELLS: usize = 4_000_000;

#[derive(Clone, Copy)]
enum Op {
    Eq,
    Del(usize),
    Add(usize),
}

/// The classes of [`FormatClass`] that change either text, in report order.
/// For two texts that are equal after `norm_all`, these are the classes
/// that account for the difference.
pub fn classes_between(a: &str, b: &str) -> Vec<FormatClass> {
    FormatClass::ALL
        .into_iter()
        .filter(|c| norm_with(a, &[*c]) != a || norm_with(b, &[*c]) != b)
        .collect()
}

/// A unified diff of `a` against `b`, at most about 200 lines long. Empty
/// when the texts are equal.
pub fn unified_diff(a_name: &str, b_name: &str, a: &str, b: &str) -> String {
    if a == b {
        return String::new();
    }
    let al: Vec<&str> = a.split('\n').collect();
    let bl: Vec<&str> = b.split('\n').collect();
    let ops = script(&al, &bl);
    // Running line counts before each op.
    let mut pa = Vec::with_capacity(ops.len() + 1);
    let mut pb = Vec::with_capacity(ops.len() + 1);
    let (mut ca, mut cb) = (0usize, 0usize);
    for op in &ops {
        pa.push(ca);
        pb.push(cb);
        match op {
            Op::Eq => {
                ca += 1;
                cb += 1;
            }
            Op::Del(_) => ca += 1,
            Op::Add(_) => cb += 1,
        }
    }
    pa.push(ca);
    pb.push(cb);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, o)| !matches!(o, Op::Eq))
        .map(|(i, _)| i)
        .collect();
    let mut out = format!("--- {a_name}\n+++ {b_name}\n");
    let mut lines_out = 2;
    let mut k = 0;
    while k < changed.len() {
        let mut end_change = changed[k];
        let mut m = k;
        while m + 1 < changed.len() && changed[m + 1] - changed[m] <= 2 * CONTEXT {
            m += 1;
            end_change = changed[m];
        }
        let lo = changed[k].saturating_sub(CONTEXT);
        let hi = (end_change + 1 + CONTEXT).min(ops.len());
        let a_len = pa[hi] - pa[lo];
        let b_len = pb[hi] - pb[lo];
        let a_start = if a_len == 0 { pa[lo] } else { pa[lo] + 1 };
        let b_start = if b_len == 0 { pb[lo] } else { pb[lo] + 1 };
        out.push_str(&format!("@@ -{a_start},{a_len} +{b_start},{b_len} @@\n"));
        lines_out += 1;
        for (idx, op) in ops.iter().enumerate().take(hi).skip(lo) {
            if lines_out >= MAX_LINES {
                out.push_str("... (diff cut)\n");
                return out;
            }
            match op {
                Op::Eq => {
                    out.push(' ');
                    out.push_str(al[pa[idx]]);
                }
                Op::Del(i) => {
                    out.push('-');
                    out.push_str(al[*i]);
                }
                Op::Add(j) => {
                    out.push('+');
                    out.push_str(bl[*j]);
                }
            }
            out.push('\n');
            lines_out += 1;
        }
        k = m + 1;
    }
    out
}

fn script(a: &[&str], b: &[&str]) -> Vec<Op> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];
    let mut ops: Vec<Op> = (0..pre).map(|_| Op::Eq).collect();
    let (n, m) = (am.len(), bm.len());
    if n.saturating_mul(m) > MAX_CELLS {
        ops.extend((0..n).map(|i| Op::Del(pre + i)));
        ops.extend((0..m).map(|j| Op::Add(pre + j)));
    } else {
        // dp[i][j] = length of the longest common run of am[i..] and bm[j..].
        let w = m + 1;
        let mut dp = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if am[i] == bm[j] {
                    dp[(i + 1) * w + j + 1] + 1
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push(Op::Eq);
                i += 1;
                j += 1;
            } else if j >= m || (i < n && dp[(i + 1) * w + j] >= dp[i * w + j + 1]) {
                ops.push(Op::Del(pre + i));
                i += 1;
            } else {
                ops.push(Op::Add(pre + j));
                j += 1;
            }
        }
    }
    ops.extend((0..suf).map(|_| Op::Eq));
    ops
}
