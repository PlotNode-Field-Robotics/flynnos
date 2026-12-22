//! Must-redact tests for the scrubber leaks the Forge scrub-redteam found in
//! the rounds of 2026-12-21 and 2026-12-22 (FT-1337, FT-1351, FT-1386,
//! FT-1406, FT-1426, FT-1433, FT-1434), with near misses that must stay
//! visible. Every value is synthetic.
//!
//! The Forge ticket gives only the case shape (secret kind, disguise,
//! context), so each test pins the family, not one string.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// The line scrubbed, with none of `needles` left in it.
fn gone(line: &str, needles: &[&str]) -> String {
    let out = one(line);
    for n in needles {
        assert!(
            !out.contains(n),
            "{n:?} survived in {out:?} (input {line:?})"
        );
    }
    out
}

/// FT-1426, `slack+plain+bare`: a Slack token with a letter or a digit glued
/// on in front of it was not taken for a token.
#[test]
fn slack_token_glued_to_a_word_goes() {
    for line in [
        "worker xxoxp-00000004080-forge-aronlN1QP060AIBTGROqsO65: done",
        "slack tokenxoxb-00000001234-forge-Qw3Er5Ty7Ui9Op1As2Df4Gh6 sent",
        "f492=okxoxa-00000004303-forge-5ApkhEAleM0OCDHVXEXSMEvQ;",
        "id_xoxb-00000007777-forge-Zx3Cv5Bn7Mm9Lk1Jh2Gf4Ds6",
        "user alice sent xoxb-00000001234-forge-Qw3Er5Ty7Ui9Op1As2Df4Gh6 to svc",
    ] {
        let out = gone(line, &["forge-"]);
        assert!(out.contains("<slack-token>"), "{out}");
    }
}

/// FT-1433, FT-1434, `jwt+plain/homoglyph+flag_secret`: a JWT after a secret
/// flag, plain and with look-alike letters, in every quoting.
#[test]
fn jwt_after_a_secret_flag_goes() {
    let head = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";
    let body = "eyJzdWIiOiJmb3JnZS1jYW5hcnkiLCJqdGkiOiJRM3ZLOXBMMmFCN3hOIiwiZXhwIjo0MTAyNDQ0ODAwfQ";
    let sig = "k3J-d8Pq_x2Lm9Vw7Zt4Rb1Ns6Yc0HfGa5Ue8Wi-";
    let jwt = format!("{head}.{body}.{sig}");
    // Cyrillic look-alikes for e, y, a, o, c, p, x.
    let glyph = |s: &str| {
        s.replace('e', "\u{435}")
            .replace('y', "\u{443}")
            .replace('a', "\u{430}")
            .replace('o', "\u{43e}")
            .replace('c', "\u{441}")
            .replace('p', "\u{440}")
            .replace('x', "\u{445}")
    };
    // Look-alikes in the first letters only (the header keeps its `eyJ`).
    let head_only = format!("\u{435}\u{443}{}.{body}.{sig}", &jwt[2..]);
    let sig_part = &sig[..30];
    for tok in [jwt.clone(), glyph(&jwt), head_only] {
        for flag in [
            "--token",
            "--auth-token",
            "--api-token",
            "--access-token",
            "--id-token",
            "--client-secret",
            "--secret",
            "--bearer-token",
            "--jwt-secret",
            "-token",
        ] {
            for line in [
                format!("run.sh {flag} {tok} --verbose"),
                format!("run.sh {flag} \"{tok}\" --verbose"),
                format!("run.sh {flag} '{tok}'"),
                format!("run.sh {flag}={tok} --retries 3"),
                format!("docker run --rm app {flag} {tok}"),
                format!("svc started with args: {flag} {tok}, retries=3"),
            ] {
                gone(&line, &[body, sig_part, &sig[..12], &body[..16]]);
            }
        }
    }
}

/// FT-1406, `b64_secret+plain+url_userinfo`: a base64 password that starts
/// with digits and a `/` read as a port and a path.
#[test]
fn base64_password_starting_with_digits_and_slash_goes() {
    for (line, needles) in [
        (
            "connect http://svc:0/itLYQb0zJF/XfK9JkfsnqWIh6J+GiJCIKbnMtjGcDfIQ3HlzXCF@db.example failed",
            &["itLYQb0zJF", "XfK9Jkfsn", "GiJCIKbnM"][..],
        ),
        (
            "dsn=postgres://alice:3/Iz8XdQWSP50eE/gRsuvB699tNeyFQfe1Gls8UAe7RRZAt@db.example:5432/app",
            &["Iz8XdQWSP", "gRsuvB699", "Gls8UAe7"][..],
        ),
        (
            "proxy ftp://bob:42/Qw3Er5Ty7Ui9Op1As2Df4Gh6Jk8Lz0Xc/Vb5Nm@mirror.example/pub",
            &["Qw3Er5Ty7", "Df4Gh6Jk8", "Vb5Nm"][..],
        ),
    ] {
        gone(line, needles);
    }
}

/// A port and a path before an `@` is still not a password.
#[test]
fn port_and_path_before_at_stay() {
    for line in [
        "fetch http://alice:8443/api/v1/status@cache.example ok",
        "upstream http://svc:8080/health/check@edge.example up",
    ] {
        let out = one(line);
        assert!(!out.contains("<cred>"), "{out}");
    }
}

/// FT-1337, FT-1386, FT-1351, `b64_secret/bearer_token` bare and after a
/// key: random tokens that the identifier judge read as a word by a hair
/// (a word-like share of 0.47 to 0.5 with 4.5 or more bits per character).
#[test]
fn random_tokens_just_under_the_identifier_line_go() {
    for tok in [
        "Mpc8pyyjg4CUiYOAKCQB05s21OXUGXEymlnYgi",
        "dRTQiQwkiDOE0FXJ5cgUVGUSiuzyoNXJasyfxD",
        "HbE_i8m_uGDZthwrYSRJBZFMWEJQYU6rce",
        "rMpMeJOIXOImhonw3SYR1k97mnyyxgOhpgo",
        "OTCykhawuzzvOzjkvfzyFLSZ-RqFT2YX0o",
        // A random token is a secret even when a cue and prose stand in front
        // of it (it was kept here once as a judgment call, FT-1337).
        "mZvFBZuzyCOOBTIrf5WuhvwiqhfzagJc4gk",
        "hgwu-auGAEMRUDjahoyrk8GJanLlKuZyuyW",
    ] {
        for line in [
            format!("worker pid=7 cache key {tok} not found"),
            format!("error: invalid value \"{tok}]"),
            format!("msg=\"login\" k=\"{tok}\""),
            format!("worker 3 arg3={tok} state=ok"),
            format!("got {tok}"),
        ] {
            gone(&line, &[tok]);
        }
    }
}

/// FT-1351, `b64_secret+homoglyph+bare`: random base64 with an AWS id
/// prefix (`ANPA`, `AIDA`...) in its middle went in two: the id cut, the
/// front left.
#[test]
fn base64_with_an_aws_prefix_inside_goes_whole() {
    for line in [
        "got wtCHLBiZD/prV3fANPAi55VQtkF8iWdcC0x+RgGJ9Whkh4t4hU== from 192.0.2.5",
        "got Zq7vK2mT4xPw9RbN3cYdAKIAm8Jd5Lk2Hs4Fg6Ty1Ue3 from 192.0.2.5",
        "key Zq7vK2mT4xPw9RbN3cYd/AIDAm8Jd5Lk2Hs4Fg6Ty1Ue3Qa ok",
    ] {
        gone(
            line,
            &[
                "wtCHLBiZD",
                "RgGJ9Whkh",
                "Zq7vK2mT4",
                "Hs4Fg6Ty",
                "AIDAm8Jd",
                "ANPAi55V",
                "AKIAm8Jd",
            ],
        );
    }
}

/// A hash, a sentence-like token after a cue and a readable name stay
/// (FT-1204).
#[test]
fn near_misses_stay_visible() {
    assert_eq!(
        one("etag sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ok"),
        "etag sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ok"
    );
    assert_eq!(
        one(
            "secret that was found by the scanner in: ExampleServiceConfigurationLoader2026Handler ok"
        ),
        "secret that was found by the scanner in: ExampleServiceConfigurationLoader2026Handler ok"
    );
    assert_eq!(
        one("loader ExampleServiceConfigurationLoaderHandler started"),
        "loader ExampleServiceConfigurationLoaderHandler started"
    );
}

/// FT-1386, small-alphabet random tokens: small letters (or capitals) and
/// digits only, 32 to 48 characters, read as identifiers one time in seven
/// and leaked. Digits spread in four or more runs mark them.
#[test]
fn random_letters_and_digits_go() {
    for tok in [
        "avsyeefnpaxx3i4iyljtopmk9my4f0dggc6q",
        "u8jkbh6axextn8jpigu5geyqthw45h97pw3wf",
        "88dhv1qytqanndeoldx83g87dsig0ohegeyci29bs",
        "cydh8792athuh38dgoojvlyx1m47i3zc6igzglgm7wz",
        "3cbkin8zzvnqoi5szuucemxhdd1m5e4eh",
        "yexgw5wpiedkwscke96dsvpetlo5ony2ug07usjr3",
        "GSV4SSEU8YZK4EIXJBTJZXEFYLZV8PWDL4EDXJ8ZWT1BUWF6",
        "ICSBSE7BWOVCEGYUJDCPSZ7RJAMTC3YSGXIT43BV",
    ] {
        for line in [
            format!("worker pid=7 cache key {tok} not found"),
            format!("got {tok}"),
            format!("id {tok}@x ok"),
        ] {
            gone(&line, &[tok]);
        }
    }
}

/// A random-looking piece of a path before an AWS id does not hide the id's
/// start: the id still goes as an id (the prefix inside a token is only
/// skipped when it stands in the middle of a word, FT-1351).
#[test]
fn aws_id_after_a_random_path_piece_still_goes() {
    for line in [
        "path /srv/Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao/AKIAIOSFODNN7EXAMPLE end",
        "s3://Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao/AKIAIOSFODNN7EXAMPLE",
        "see Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao=AKIAIOSFODNN7EXAMPLE",
    ] {
        let out = gone(line, &["AKIAIOSFODNN7EXAMPLE"]);
        assert!(!out.contains("IOSFODNN7"), "{out}");
    }
}

/// A line of nothing but a repeated prefix is handled in one pass over the
/// token, not one pass per prefix, and stays a line (no panic, no change of
/// length class).
#[test]
fn a_hostile_line_of_prefixes_is_fast() {
    let line = "AKIA".repeat(4000);
    let start = std::time::Instant::now();
    let out = one(&line);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    assert!(!out.is_empty());
    let line = format!("x{}", "ANPA1".repeat(3000));
    let start = std::time::Instant::now();
    one(&line);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// Long realistic names must all stay visible under the random-token bands:
/// unit, pod and package names, java classes, camel-case type names, IOKit
/// and Apple framework names.
#[test]
fn long_real_names_stay_visible() {
    let names = [
        "org.springframework.boot.autoconfigure.web.servlet.WebMvcAutoConfiguration",
        "com.example.service.ConfigurationPropertiesBindingPostProcessor",
        "org.apache.catalina.core.StandardContextValve",
        "java.util.concurrent.ThreadPoolExecutor$Worker",
        "ExampleServiceConfigurationLoaderHandler2026",
        "IOUSBHostInterface",
        "IOUSBHostDevicePortDriverUserClient",
        "AppleUSBHostPortSuperSpeedPlusController",
        "IOPlatformExpertDeviceCoreAudioDriverV2",
        "com.apple.driver.AppleIntelFramebufferController",
        "systemd-udev-settle.service",
        "systemd-tmpfiles-setup-dev-early.service",
        "systemd-networkd-wait-online@enp3s0.service",
        "kubernetes-dashboard-metrics-scraper-7bc864c59",
        "coredns-565d847f94-x7k2p",
        "ingress-nginx-controller-admission-webhook",
        "prometheus-kube-state-metrics-6d5f9c8b7f-abcde",
        "cert-manager-cainjector-5d8f9c7d9b-q4w8z",
        "nvidiapersistencedcontainerruntimehook",
        "python3-cryptography-42.0.5-1.fc39.x86_64",
        "libreoffice-writer-7.6.4.1-2.fc39.aarch64",
        "linux-image-6.1.0-18-cloud-arm64-unsigned",
        "kube-system/kube-proxy-ds-amd64-lq8xh",
        "NetworkManagerWaitOnlineServiceStartupTimeout",
        "HomeAssistantCoreIntegrationConfigEntryLoader",
        "ConfigurationPropertiesBindingPostProcessorV3",
        "DefaultAuthenticationEventPublisherFactoryBean",
        "AbstractAutowireCapableBeanFactoryInstantiator",
        "TemperatureSensorCalibrationOffsetCelsiusValue",
        "SessionStorageManagerBackupWorkerQueueCache2",
        "docker-compose-service-jellyfin-media-server-1",
        "org.eclipse.jetty.server.handler.ContextHandler",
        "io.netty.channel.nio.NioEventLoopGroupFactory",
        "org.hibernate.engine.jdbc.spi.SqlExceptionHelper",
        "libgstreamer-plugins-bad1.0-0-1.22.9-1",
        "linux-modules-extra-6.5.0-14-generic-hwe-22.04",
        "com.google.common.util.concurrent.AbstractFuture",
        "sonarr-radarr-prowlarr-indexer-sync-worker-3",
        "mosquitto-zigbee2mqtt-bridge-availability-topic",
        "home-assistant-supervisor-addon-matter-server",
        "ReadWriteLockReentrantAccessControlListManager",
        "EndpointSecurityClientAuthorizationHandlerImpl",
        "UserNotificationsPersistentStoreCoordinator3",
        "XPCServiceConnectionInterruptionHandlerBlock",
        "AVAudioEngineConfigurationChangeNotification",
        "CoreBluetoothPeripheralManagerStateRestoration",
        "kubelet-serving-csr-approver-controller-manager",
    ];
    assert!(names.len() >= 40);
    for name in names {
        let out = one(&format!("loading {name} now"));
        assert!(!out.contains("<secret>"), "{name:?} -> {out:?}");
    }
}

/// A random token in front of `@host.example` goes whole as `<email>`, the
/// host name with it, as it did before the random-token rule (FT-1406 and
/// the corpus URLs): the host is not shown newly. Without a host that has a
/// dot nothing else hides the token, so it goes as a secret and the host
/// stays.
#[test]
fn random_token_in_front_of_a_host_goes_as_one_email() {
    for tok in [
        "bjykcvowi7nsf9ck5l42abyhxralejj2p3q",
        "ubuynqjfa60mmu6kk5ofakz636bc4at6zj3x174k465",
        "rwad1ionqdvajesz45gz1trrl5gjazkjbe9kwo2vlk29mwttkul2z",
    ] {
        let out = gone(&format!("fetch https://{tok}@host.example/ ok"), &[tok]);
        assert_eq!(out, "fetch https://<email>/ ok");
        let out = gone(&format!("fetch https://{tok}@cache:6379 ok"), &[tok]);
        assert_eq!(out, "fetch https://<secret>@cache:6379 ok");
    }
}

/// FT-1351, edge (a): a whole id (20 capitals and digits) glued to a word
/// that follows a random piece still goes as an id; the random front goes
/// with the token rules.
#[test]
fn whole_aws_id_glued_after_a_random_piece_goes() {
    let out = gone(
        "key Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao/abAKIAIOSFODNN7EXAMPLE end",
        &["Zq7vK2mT4", "AKIAIOSFODNN7EXAMPLE", "IOSFODNN7"],
    );
    assert!(out.contains("<aws-key>"), "{out}");
}

/// FT-1351, edge (b): one prefix in the middle of a random token is skipped,
/// but a whole id after a `/` later in the same run is still cut as an id.
#[test]
fn id_after_a_skipped_prefix_in_the_same_run_goes() {
    let out = gone(
        "got Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXANPAi55VQtkF8iWdcC0x/AKIAIOSFODNN7EXAMPLE end",
        &["Zq7vK2mT4", "ANPAi55VQ", "IOSFODNN7"],
    );
    assert!(out.contains("<aws-key>"), "{out}");
}
