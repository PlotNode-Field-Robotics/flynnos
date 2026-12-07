//! Offline search over the loaded pages: every word must match somewhere;
//! an id beats a summary beats the body. Nothing here touches the link.

use super::PageDoc;

/// The words of a query, lower case.
pub fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(|w| w.to_lowercase()).collect()
}

fn count(hay: &str, term: &str) -> usize {
    hay.matches(term).count()
}

/// How well one page answers one word (0: not at all).
fn score_term(p: &PageDoc, term: &str) -> usize {
    let mut s = 0;
    if p.id_lc == term {
        s += 100;
    } else if p.id_lc.contains(term) {
        s += 40;
    }
    if p.slug_lc.contains(term) && !p.id_lc.contains(term) {
        s += 15;
    }
    if p.summary_lc.contains(term) {
        s += 20;
    }
    if p.kind_lc.contains(term) {
        s += 8;
    }
    // a placeholder page has no text worth matching
    if !p.stub {
        let n = count(&p.body_lc, term);
        if n > 0 {
            s += 5 + n.min(5);
        }
    }
    s
}

/// The pages of `base` (indexes into the library) that match every word,
/// best first; ties keep the library's order.
pub fn rank(pages: &[PageDoc], base: &[usize], terms: &[String]) -> Vec<usize> {
    if terms.is_empty() {
        return base.to_vec();
    }
    let mut hits: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, &i) in base.iter().enumerate() {
        let mut total = 0;
        let mut all = true;
        for t in terms {
            let s = score_term(&pages[i], t);
            if s == 0 {
                all = false;
                break;
            }
            total += s;
        }
        if all {
            hits.push((total, pos, i));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, _, i)| i).collect()
}
