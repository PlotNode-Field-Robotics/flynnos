//! The asset kinds and their fields (tickets-spec §5.1; F-008, F-010).
//!
//! Three kinds, each with its own id prefix and counter:
//! - `asset` (`AS-n`): a thing that is owned and looked after;
//! - `place` (`PL-n`): where things are, a simple shared list that nests;
//! - `reading` (`RD-n`): one meter reading or one location reading,
//!   append-only (never edited or deleted; a wrong one is corrected by a
//!   new one that `corrects` it).
//!
//! The tables here are the only place a type, a unit or a source is
//! spelled; adding one is a design change for the owner (§5.1).

use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};

pub const ASSET: &str = "asset";
pub const ASSET_PREFIX: &str = "AS";
pub const PLACE: &str = "place";
pub const PLACE_PREFIX: &str = "PL";
pub const READING: &str = "reading";
pub const READING_PREFIX: &str = "RD";

/// The meter name of a location reading (§5.2).
pub const LOCATION_METER: &str = "@location";

/// Asset types (§5.1).
pub const TYPES: &[&str] = &[
    "vehicle",
    "power",
    "appliance",
    "computer",
    "network",
    "phone",
    "camera",
    "generator",
    "tool",
    "home_system",
    "property",
    "software",
    "tv",
    "furniture",
    "trailer",
    "drone",
    "battery",
    "solar_panel",
    "other",
];
/// Where an asset is in its life. The first is a new asset's default.
pub const LIFECYCLES: &[&str] = &["in_service", "stored", "broken", "retired", "sold"];
/// The review state of an asset (F-008). The first is a new asset's default.
pub const CONFIRM: &[&str] = &["unconfirmed", "confirmed", "ignored"];
/// Place types (§5.1; the spec calls this field `kind`, which is the item's
/// own kind in every read, so it is `type` here, as on an asset).
pub const PLACE_TYPES: &[&str] = &["building", "room", "area", "outdoor", "vehicle", "site"];
/// Meter units (§5.1).
pub const UNITS: &[&str] = &["mi", "km", "h", "cycles", "°C", "%", "V", "kWh", "text"];
/// Meter kinds: a counter only goes up (an odometer), a gauge goes up and
/// down (a voltage), a text meter holds a fact (firmware, hostname).
pub const METER_KINDS: &[&str] = &["counter", "gauge", "text"];
/// Where a reading came from (§5.1, F-010).
pub const SOURCES: &[&str] = &[
    "manual", "ha", "saw", "victron", "photo", "radio", "import", "device", "agent",
];
/// The keys of an asset's `external_ids` (§5.1).
pub const EXTERNAL_IDS: &[&str] = &[
    "ha_device",
    "victron",
    "saw_instrument",
    "mac",
    "vin",
    "eero",
];
/// The `external_ids` key an import source's ids are kept under, if any.
pub fn external_key(source: &str) -> Option<&'static str> {
    match source {
        "ha" => Some("ha_device"),
        "victron" => Some("victron"),
        "saw" => Some("saw_instrument"),
        "eero" => Some("eero"),
        _ => None,
    }
}

/// The fields only some types take: the field, then those types. An asset
/// with no type yet takes any of them.
pub const TYPE_FIELDS: &[(&str, &[&str])] = &[
    ("plate", &["vehicle", "trailer"]),
    ("tire_size", &["vehicle", "trailer"]),
    ("fuel", &["vehicle"]),
    ("battery_profile", &["power", "battery"]),
];

fn text(max: usize) -> FieldType {
    FieldType::Text { max }
}

fn one_of(v: &[&str]) -> FieldType {
    FieldType::Enum(v.iter().map(|s| (*s).to_owned()).collect())
}

fn num(min: f64, max: f64) -> FieldType {
    FieldType::Number { min, max }
}

fn sensitive(t: FieldType) -> FieldType {
    FieldType::Sensitive(Box::new(t))
}

fn refs(p: &str) -> FieldType {
    FieldType::Ref {
        namespaces: vec![p.to_owned()],
    }
}

fn gps() -> FieldType {
    FieldType::Object {
        fields: vec![
            FieldSpec::new("lat", num(-90.0, 90.0), true, "latitude"),
            FieldSpec::new("lon", num(-180.0, 180.0), true, "longitude"),
            FieldSpec::new("acc_m", num(0.0, 1_000_000.0), false, "accuracy in metres"),
        ],
    }
}

/// One meter definition on an asset.
pub fn meter_def() -> FieldType {
    FieldType::Object {
        fields: vec![
            FieldSpec::new("name", FieldType::Slug, true, "odometer, runtime, firmware"),
            FieldSpec::new("unit", one_of(UNITS), true, "text for a text meter"),
            FieldSpec::new("kind", one_of(METER_KINDS), true, "counter, gauge or text"),
        ],
    }
}

fn asset() -> KindSpec {
    KindSpec {
        name: ASSET.into(),
        prefix: ASSET_PREFIX.into(),
        parent_kinds: vec![ASSET.into()],
        fields: vec![
            FieldSpec::new("name", text(120), true, "what people call it"),
            FieldSpec::new(
                "handle",
                FieldType::Slug,
                false,
                "a short unique name (kia, cc-2)",
            ),
            FieldSpec::new("type", one_of(TYPES), false, "what sort of thing"),
            FieldSpec::new("lifecycle", one_of(LIFECYCLES), false, "default in_service"),
            FieldSpec::new("make", text(100), false, "maker"),
            FieldSpec::new("model", text(100), false, "model"),
            FieldSpec::new("serial", sensitive(text(100)), false, "serial number"),
            FieldSpec::new("purchase_date", FieldType::When, false, "when bought"),
            FieldSpec::new("price", FieldType::Money, false, "what it cost"),
            FieldSpec::new("warranty_end", FieldType::When, false, "warranty ends"),
            FieldSpec::new(
                "notes",
                FieldType::Markdown { max: 16 * 1024 },
                false,
                "the longer text",
            ),
            FieldSpec::new(
                "external_ids",
                sensitive(FieldType::Object {
                    fields: EXTERNAL_IDS
                        .iter()
                        .map(|k| FieldSpec::new(k, text(200), false, "its id there"))
                        .collect(),
                }),
                false,
                "ids in other systems (Home Assistant, Victron, S.A.W., Eero, MAC, VIN)",
            ),
            FieldSpec::new(
                "confirm",
                one_of(CONFIRM),
                false,
                "default unconfirmed; confirm, ignore",
            ),
            FieldSpec::new(
                "import",
                sensitive(FieldType::Object {
                    fields: vec![
                        FieldSpec::new("source", FieldType::Slug, true, "ha, eero, victron"),
                        FieldSpec::new("external_id", text(200), true, "its id at the source"),
                        FieldSpec::new("seen_at", FieldType::When, true, "last seen there"),
                    ],
                }),
                false,
                "set by import_asset",
            ),
            FieldSpec::new(
                "review",
                FieldType::Object {
                    fields: vec![
                        FieldSpec::new("confidence", num(0.0, 1.0), true, "0 to 1"),
                        FieldSpec::new("reason", text(300), true, "why"),
                        FieldSpec::new("by", text(80), false, "who assessed it"),
                        FieldSpec::new("at", FieldType::When, false, "when"),
                    ],
                },
                false,
                "set by assess",
            ),
            FieldSpec::new(
                "meter_defs",
                FieldType::List {
                    item: Box::new(meter_def()),
                    max_items: 30,
                },
                false,
                "its meters; add with add_meter",
            ),
            FieldSpec::new(
                "show_in_ha",
                FieldType::Bool,
                false,
                "show it as a device in Home Assistant (default off; only a confirmed asset is shown)",
            ),
            FieldSpec::new("checked", text(40), false, "owner's last check"),
            FieldSpec::new("plate", sensitive(text(20)), false, "vehicle or trailer"),
            FieldSpec::new("tire_size", text(40), false, "vehicle or trailer"),
            FieldSpec::new("fuel", text(40), false, "vehicle only"),
            FieldSpec::new("battery_profile", text(200), false, "power or battery"),
            FieldSpec::new("tags", FieldType::SlugList { max_items: 20 }, false, "tags"),
        ],
    }
}

fn place() -> KindSpec {
    KindSpec {
        name: PLACE.into(),
        prefix: PLACE_PREFIX.into(),
        parent_kinds: vec![PLACE.into()],
        fields: vec![
            FieldSpec::new("name", text(80), true, "Garage, Kitchen"),
            FieldSpec::new("type", one_of(PLACE_TYPES), false, "what sort of place"),
            FieldSpec::new(
                "geo",
                sensitive(FieldType::Object {
                    fields: vec![
                        FieldSpec::new("lat", num(-90.0, 90.0), true, "latitude"),
                        FieldSpec::new("lon", num(-180.0, 180.0), true, "longitude"),
                        FieldSpec::new("radius_m", num(0.0, 100_000.0), false, "how big"),
                    ],
                }),
                false,
                "where it is on a map",
            ),
            FieldSpec::new(
                "ha_id",
                text(80),
                false,
                "floor:<id> or area:<id> in Home Assistant, set by the places import",
            ),
        ],
    }
}

fn reading() -> KindSpec {
    KindSpec {
        name: READING.into(),
        prefix: READING_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            FieldSpec::new("asset", refs(ASSET_PREFIX), true, "the asset read"),
            FieldSpec::new(
                "meter",
                text(41),
                true,
                "a meter of the asset, or @location",
            ),
            FieldSpec::new(
                "value",
                FieldType::OneOf(vec![num(-1e15, 1e15), text(200)]),
                false,
                "a number, or text for a text meter; none on @location",
            ),
            FieldSpec::new("unit", one_of(UNITS), false, "the meter's unit"),
            FieldSpec::new(
                "at",
                FieldType::When,
                false,
                "when it was read; default when recorded",
            ),
            FieldSpec::new(
                "source",
                FieldType::Object {
                    fields: vec![
                        FieldSpec::new("type", one_of(SOURCES), true, "manual, radio, ha, ..."),
                        FieldSpec::new("ref", text(200), false, "the source's own id"),
                        FieldSpec::new(
                            "receiver",
                            refs(ASSET_PREFIX),
                            false,
                            "the radio that heard it",
                        ),
                        FieldSpec::new("rssi_dbm", num(-200.0, 50.0), false, "signal strength"),
                        FieldSpec::new("snr_db", num(-50.0, 50.0), false, "signal to noise"),
                    ],
                },
                true,
                "where the reading came from",
            ),
            FieldSpec::new("place", refs(PLACE_PREFIX), false, "@location: the place"),
            FieldSpec::new("gps", sensitive(gps()), false, "@location: a GPS fix"),
            FieldSpec::new("note", text(300), false, "a short note"),
            FieldSpec::new("blob", text(80), false, "blob:sha256:<hex>, a photo of it"),
            FieldSpec::new("confidence", num(0.0, 1.0), false, "0 to 1"),
            FieldSpec::new(
                "corrects",
                refs(READING_PREFIX),
                false,
                "the reading this one replaces",
            ),
            FieldSpec::new(
                "reset",
                FieldType::Bool,
                false,
                "a counter started again from zero",
            ),
        ],
    }
}

/// Every kind as the item store sees it.
pub fn kind_specs() -> Vec<KindSpec> {
    vec![asset(), place(), reading()]
}

/// Whether `s` is a meter name: a slug, or `@location`.
pub fn valid_meter(s: &str) -> bool {
    s == LOCATION_METER || is_slug(s)
}

pub fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// `blob:sha256:` and 64 lower-case hex digits.
pub fn valid_blob(s: &str) -> bool {
    s.strip_prefix("blob:sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
