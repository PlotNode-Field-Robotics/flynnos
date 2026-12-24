//! A program whose own thread claims a seat (the Tentacle) holds two sets of
//! caches too. One test: the claim and the count are the process's.

use kora_core::scrub::{Scrubber, cache_sets, claim_scrub_thread, trips};

#[test]
fn a_claimed_seat_and_one_thread_for_the_rest() {
    claim_scrub_thread();
    let short = "password=x1y2z3".to_string();
    let long = "word ".repeat(1000);
    let want = Scrubber::new().clean(&short);
    Scrubber::new().clean(&long);
    assert_eq!(trips(), 0, "the seated thread hands nothing over");
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                // a second claim gets nothing
                claim_scrub_thread();
                assert_eq!(Scrubber::new().clean(&short), want);
                Scrubber::new().clean(&long);
                assert_eq!(trips(), 2);
            });
        }
    });
    assert_eq!(cache_sets(), 2);
}
