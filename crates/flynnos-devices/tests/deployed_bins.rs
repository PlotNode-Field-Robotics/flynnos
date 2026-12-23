//! `arcade.deploy.status` looks for the `.prev` of every binary the updater
//! installs, so its list must be the updater's.

#[test]
fn deployed_bins_are_the_updaters_bins() {
    let script = include_str!("../../../scripts/arcade-update.sh");
    let bins: Vec<&str> = script
        .lines()
        .find_map(|l| l.strip_prefix("BINS=\"")?.strip_suffix('"'))
        .expect("arcade-update.sh has one BINS=\"...\" line")
        .split_whitespace()
        .collect();
    assert_eq!(flynnos_devices::arcade::DEPLOYED_BINS, bins.as_slice());
}
