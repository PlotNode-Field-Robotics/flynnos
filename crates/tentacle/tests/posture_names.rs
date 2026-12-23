//! `[kora] accepted_settings` takes exactly the names the Mac collector
//! sends (FT-1437).

use tentacle::collectors::mac_system::Posture;

#[test]
fn the_config_takes_the_names_the_agent_sends() {
    let sent: Vec<&str> = Posture::default().settings().iter().map(|s| s.0).collect();
    assert_eq!(sent, kora::config::POSTURE_SETTINGS);
}
