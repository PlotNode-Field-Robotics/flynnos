//! The Home Assistant automation that turns the FlynnOS alert event into a
//! notification on the iPhone's Companion app.
//!
//! FlynnOS fires the event (`flynnos-ha-export`: one MQTT event entity, type
//! `needs_you` or `something_down`, and a `count`; nothing else). This
//! automation reads those two values and calls the configured
//! `notify.mobile_app_*` service with the same generic words as
//! [`crate::text`]. Paste the output into a new HA automation (YAML mode).
//! The service name comes from [`crate::Config`], never from this code.

use crate::config::{Config, valid_event_entity, valid_service};
use crate::kinds::Kind;
use crate::text::TITLE;

/// The YAML, or `None` when `ha_service` is not set (there is nothing to
/// call) or either name fails its check (so nothing odd reaches HA's YAML).
pub fn render(config: &Config) -> Option<String> {
    let service = config.ha_service.as_deref()?;
    if !valid_service(service) || !valid_event_entity(&config.ha_event_entity) {
        return None;
    }
    // Same words as text::body, in HA's template language.
    let message = format!(
        "{{% set n = trigger.to_state.attributes.count | int(0) %}}\
         {{% if trigger.to_state.attributes.event_type == '{needs}' %}}\
         {{{{ n }}}} {{{{ 'thing needs' if n == 1 else 'things need' }}}} you\
         {{% else %}}\
         {{{{ n }}}} {{{{ 'thing is' if n == 1 else 'things are' }}}} down\
         {{% endif %}}",
        needs = Kind::NeedsYou.id()
    );
    let types = Kind::ALL
        .iter()
        .map(|k| format!("'{}'", k.id()))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "alias: FlynnOS alert to the phone\n\
         description: Made by FlynnOS (flynnos-notify). A count and a kind only.\n\
         mode: queued\n\
         triggers:\n\
         \x20 - trigger: state\n\
         \x20   entity_id: {entity}\n\
         conditions:\n\
         \x20 - condition: template\n\
         \x20   value_template: \"{{{{ trigger.to_state is not none and trigger.to_state.attributes.event_type in [{types}] }}}}\"\n\
         actions:\n\
         \x20 - action: {service}\n\
         \x20   data:\n\
         \x20     title: {TITLE}\n\
         \x20     message: \"{message}\"\n",
        entity = config.ha_event_entity,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic() -> Config {
        Config::from_values(Some("notify.mobile_app_example_phone".into()), None).unwrap()
    }

    #[test]
    fn nothing_without_a_service() {
        assert_eq!(render(&Config::default()), None);
    }

    #[test]
    fn names_come_from_config() {
        let y = render(&synthetic()).unwrap();
        assert!(y.contains("- action: notify.mobile_app_example_phone\n"));
        assert!(y.contains("entity_id: event.arcade_flynnos_alert\n"));
        let c = Config::from_values(
            Some("notify.mobile_app_other".into()),
            Some("event.my_alert".into()),
        )
        .unwrap();
        let y = render(&c).unwrap();
        assert!(y.contains("notify.mobile_app_other") && y.contains("event.my_alert"));
        assert!(!y.contains("example_phone"));
    }

    #[test]
    fn the_words_match_the_text_module() {
        let y = render(&synthetic()).unwrap();
        for piece in [
            "'thing needs' if n == 1 else 'things need'",
            "'thing is' if n == 1 else 'things are'",
            "event_type == 'needs_you'",
            "['needs_you', 'something_down']",
        ] {
            assert!(y.contains(piece), "{piece}");
        }
        // the same singular and plural as the Rust text
        assert_eq!(
            crate::text::body(Kind::NeedsYou, 1).unwrap(),
            "1 thing needs you"
        );
        assert_eq!(
            crate::text::body(Kind::Down, 2).unwrap(),
            "2 things are down"
        );
    }

    #[test]
    fn only_the_kind_and_count_are_read_from_the_event() {
        let y = render(&synthetic()).unwrap();
        let reads: Vec<&str> = y
            .match_indices("attributes.")
            .map(|(i, _)| &y[i..])
            .collect();
        assert!(!reads.is_empty());
        for r in reads {
            let name: String = r["attributes.".len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            assert!(name == "count" || name == "event_type", "{name}");
        }
    }

    #[test]
    fn a_name_that_skipped_validation_renders_nothing() {
        let good = synthetic();
        for service in [
            "notify.persistent_notification",
            "notify.mobile_app_x\nservice: shell_command.x",
        ] {
            let c = Config {
                ha_service: Some(service.into()),
                ..good.clone()
            };
            assert_eq!(render(&c), None, "{service:?}");
        }
        for entity in ["sensor.x", "event.x\n  - trigger: time", "event."] {
            let c = Config {
                ha_event_entity: entity.into(),
                ..good.clone()
            };
            assert_eq!(render(&c), None, "{entity:?}");
        }
    }

    #[test]
    fn the_example_file_is_what_the_code_renders() {
        let want = include_str!("../examples/ha-automation.yaml");
        assert_eq!(render(&synthetic()).unwrap(), want);
    }
}
