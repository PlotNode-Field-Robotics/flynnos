//! `arcade.deploy.status` looks for the `.prev` of every binary the updater
//! installs, so its list must be the updater's, less the one retired binary the
//! updater still accepts so that going back to an older build works (FT-1784).

const RETIRED: &str = "flynnos-copy";

#[test]
fn deployed_bins_are_the_updaters_bins() {
    let script = include_str!("../../../scripts/arcade-update.sh");
    let bins: Vec<&str> = script
        .lines()
        .find_map(|l| l.strip_prefix("BINS=\"")?.strip_suffix('"'))
        .expect("arcade-update.sh has one BINS=\"...\" line")
        .split_whitespace()
        .filter(|b| *b != RETIRED)
        .collect();
    assert_eq!(flynnos_devices::arcade::DEPLOYED_BINS, bins.as_slice());
}
