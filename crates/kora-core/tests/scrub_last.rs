//! A login after a container command (FT-1389) and a token in front of
//! `@host` in a URL (FT-1445). Synthetic data only, built at run time.

use kora_core::scrub::{Scrubber, cut_password_values};

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

#[test]
fn a_login_after_a_container_command_hides_a_wordy_password() {
    let pw = ["Hunter", "Two"].concat();
    for cmd in [
        "docker login -u",
        "podman login -u",
        "nerdctl login -u",
        "docker login registry.example -u",
        "sudo docker login -u",
        "sudo -E podman login -u",
        "docker --debug login -u",
        "kubectl exec x -- curl -u",
        "kubectl exec x -- wget -u",
        "docker exec app /usr/bin/curl -s -u",
        "docker run curlimages/curl:8 -u",
        "kubectl exec x -- sh -c 'curl -u",
        "sudo -E curl -u",
    ] {
        let out = clean(&format!("{cmd} admin:{pw} x"));
        assert!(!out.contains(&pw), "{cmd} -> {out}");
        assert!(out.contains("admin:<secret>"), "{cmd} -> {out}");
    }
}

#[test]
fn a_user_and_group_stays() {
    for line in [
        "docker run -u app:AppGroup img",
        "docker run -u app:AppGroup curlimages/curl",
        "docker exec -u app:AppGroup web ls",
        "podman run --name login-box -u app:AppGroup img",
        "sudo -u app:AppGroup x",
    ] {
        assert_eq!(clean(line), line);
    }
}

/// Random-looking and plain tokens with every kind of character that used to
/// leave a part showing. No part of one may be left.
#[test]
fn a_token_before_a_host_leaves_no_part() {
    let head = ["zq7vk2mt", "4xpw9rbn"].concat();
    let tail = ["gcydls8h", "fjgue5ao"].concat();
    let long = [head.as_str(), &"mnbvcxz".repeat(9), &tail].concat();
    let mut tokens = vec![long.clone(), "qwertyuiop".repeat(8)];
    for c in [
        "_", "-", ".", "+", "%", "~", "!", "$", "&", "*", ",", ";", "=", "(",
    ] {
        tokens.push(format!("{head}{c}{tail}"));
        tokens.push(format!("{c}{head}{tail}"));
        tokens.push(format!("{head}{c}{long}"));
    }
    for tok in tokens {
        let url = format!("fetch https://{tok}@host.example/ ok");
        let out = clean(&url);
        for part in [&head[..8], &tail[8..], "mnbvcxz", "qwertyuiop"] {
            assert!(!out.contains(part), "{url} -> {out}");
        }
    }
}

#[test]
fn ordinary_addresses_are_as_before() {
    for (line, want) in [
        ("mail alice@example.com now", "mail <email> now"),
        ("to=bob.smith+x@mail.example.org,", "to=<email>,"),
        ("<carol@example.com>", "<<email>>"),
        (
            "git clone https://git@example.com/a.git",
            "git clone https://<email>/a.git",
        ),
        (
            "see https://example.com/users/dan@example.com",
            "see https://example.com/users/<email>",
        ),
    ] {
        assert_eq!(clean(line), want);
    }
}

#[test]
fn the_server_rules_cut_passwords_and_cookies_only() {
    let v = ["Qm7x", ",Lp2z"].concat();
    assert_eq!(
        cut_password_values(&format!("password={v} user=bob from 192.0.2.1")),
        "password=<secret> user=bob from 192.0.2.1"
    );
    assert_eq!(
        cut_password_values("alice@example.com authorization denied"),
        "alice@example.com authorization denied"
    );
}

#[test]
fn in_a_login_whatever_follows_the_user_goes() {
    for cmd in [
        "docker login",
        "podman login",
        "nerdctl login",
        "buildah login",
        "curl",
        "wget",
        "kubectl exec x -- curl",
        "curl 'https://x.example/?a=1&b=2'",
        "curl \"https://x.example/?a=1;b=2\"",
    ] {
        for pass in ["qzv", "secret", "1000", "Qz-7", "AppGroup"] {
            for flag in [
                "-u admin:",
                "--user admin:",
                "--user=admin:",
                "--proxy-user admin:",
                "-uadmin:",
                "-u=admin:",
                "-su admin:",
            ] {
                let line = format!("{cmd} {flag}{pass} -v");
                let out = clean(&line);
                assert_eq!(out, format!("{cmd} {flag}<secret> -v"), "{line}");
            }
        }
    }
    for (line, want) in [
        (
            "curl -u \"admin:two words\" x",
            "curl -u \"admin:<secret>\" x",
        ),
        ("curl -u 'admin:qzv' x", "curl -u 'admin:<secret>' x"),
        ("curl -u admin:'q z' x", "curl -u admin:<secret> x"),
        (
            "sh -c 'curl -u admin:qzv'",
            "sh -c 'curl -u admin:<secret>'",
        ),
        (
            "curl -u \"admin:qzv never closed",
            "curl -u \"admin:<secret>",
        ),
        ("curl -uadmin:ab;c&d) x", "curl -uadmin:<secret> x"),
        (
            "curl -u CORP\\admin:qzv x",
            "curl -u CORP\\admin:<secret> x",
        ),
    ] {
        assert_eq!(clean(line), want, "{line}");
    }
}

#[test]
fn a_user_and_group_outside_a_login_stays() {
    for line in [
        "docker run -u app:AppGroup img",
        "docker exec -u root:root web curl http://x.example/",
        "sudo -u app:staff curl http://x.example/",
        "echo curl ok; docker run -u app:AppGroup img",
        "chown -R app:AppGroup /srv/data",
        "rsync --chown=app:staff a b",
        "curl --username:abc",
        "date -u +%H:%M",
    ] {
        assert_eq!(clean(line), line);
    }
}

#[test]
fn a_token_with_no_scheme_leaves_no_front() {
    let head = ["zq7vk2mt", "4xpw9rbn"].concat();
    let tail = ["gcydls8h", "fjgue5ao"].concat();
    for c in ["~", "!", "=", "==", "!~"] {
        for tok in [
            format!("{head}{c}{tail}"),
            format!("{c}{head}{tail}"),
            format!("{head}{c}"),
            format!("{head}{c}{}", "mnbvcxz".repeat(11)),
        ] {
            let line = format!("login {tok}@host.example ok");
            let out = clean(&line);
            for part in [&head[..8], &tail[8..], "mnbvcxz"] {
                assert!(!out.contains(part), "{line} -> {out}");
            }
        }
    }
}

#[test]
fn a_name_in_front_of_an_address_stays() {
    for (line, want) in [
        ("to=bob@example.com", "to=<email>"),
        ("--author=bob@example.com", "--author=<email>"),
        ("user.email=bob@example.com", "user.email=<email>"),
        ("EMAIL2=bob@example.com x", "EMAIL2=<email> x"),
        ("SMTP2GO_USER=bob@example.com", "SMTP2GO_USER=<email>"),
        ("?a=1&reply-to=bob@example.com", "?a=1&reply-to=<email>"),
        ("from = bob@example.com!", "from = <email>!"),
    ] {
        assert_eq!(clean(line), want, "{line}");
    }
}

/// What the collectors say about waiting updates and unreadable drives stays
/// readable (#1015).
#[test]
fn update_and_drive_messages_stay() {
    for line in [
        "3 security updates pending: openssl, libssl3, passwd and 1 more (automatic updates have not installed them). Reboot required",
        "1 security updates pending: pg-ssl. Other updates: 1: pg-editor. Reboot required",
        "2 packages have been kept back: linux-image-amd64, libcurl4",
        "*** System restart required *** for: linux-base, libc6, dbus",
        "dpkg was interrupted, you must manually run 'dpkg --configure -a' to correct the problem.",
        "this device can't check for updates (apt-get failed)",
        "apt-get -s upgrade failed (exit 100)",
        "smartctl cannot check the drives: Smartctl open device: /dev/x failed: Permission denied",
        "this device checks for updates again",
    ] {
        assert_eq!(clean(line), line);
    }
}

/// Hostile shapes of a login: none of the marked parts may show.
#[test]
fn hostile_logins_show_no_password() {
    let cases: &[(&str, &[&str])] = &[
        // An escaped quote inside the quoted pair.
        (
            r#"curl -u "admin:Pa55\"word123" https://h.example/x"#,
            &["Pa55", "word123"],
        ),
        (
            r#"curl --user "admin:ab\"cdEF9!tail" https://h.example/x"#,
            &["cdEF9", "tail"],
        ),
        (r#"curl -u admin:Pa55\"word123 h"#, &["Pa55", "word123"]),
        (r#"curl -u 'admin:Pa55'\''word123' h"#, &["Pa55", "word123"]),
        (r#"curl -u "admin:"qzvpw h"#, &["qzvpw"]),
        (r#"curl -u admin:ab"c d"ef h"#, &["c d", "ef h"]),
        // The command glued to a key or a bracket.
        (r#"msg="curl -u admin:qzv http://h""#, &["qzv"]),
        (r#"msg="docker login -u admin:qzv failed""#, &["qzv"]),
        ("cmd=curl -u admin:qzv", &["qzv"]),
        (r#"{"cmd":"curl -u admin:qzv http://h"}"#, &["qzv"]),
        (r#"["CMD-SHELL","curl -u admin:qzv http://h"]"#, &["qzv"]),
        ("argv=[curl -u admin:qzv]", &["qzv"]),
        (r#"["curl","-u","admin:qzv"]"#, &["qzv"]),
        (r#"["curl", "-u", "admin:qzv", "http://h"]"#, &["qzv"]),
        (r#"['curl', '-u', 'admin:qzv']"#, &["qzv"]),
        (r#"argv=[curl, -u, admin:qzv]"#, &["qzv"]),
        (
            r#"{\"cmd\":\"curl -u \\\"admin:q\\\\\\\"zv9\\\" h\"}"#,
            &["zv9"],
        ),
        (r#"{"argv":["docker","login","-u","admin:qzv"]}"#, &["qzv"]),
        // `.exe` and paths.
        ("curl.exe -u admin:qzv h", &["qzv"]),
        ("docker.exe login -u admin:qzv", &["qzv"]),
        (r"C:\tools\curl.exe -u admin:qzv h", &["qzv"]),
        ("/usr/local/bin/WGET --user=admin:qzv h", &["qzv"]),
        // Combined short flags.
        ("curl -sIu admin:qzv h", &["qzv"]),
        ("curl -4u admin:qzv h", &["qzv"]),
        ("curl -gu admin:qzv h", &["qzv"]),
        ("curl -Nu admin:qzv h", &["qzv"]),
        ("curl -kfsSLuadmin:qzv h", &["qzv"]),
        ("curl -U proxy:qzv h", &["qzv"]),
        // No user.
        ("curl -u :qzvtok h", &["qzvtok"]),
        ("curl --user :qzvtok h", &["qzvtok"]),
        ("curl -u:qzvtok h", &["qzvtok"]),
        ("curl --user=:qzvtok h", &["qzvtok"]),
        // Separators and quotes in earlier arguments.
        ("curl https://h/x?a=1&b=2 -u admin:qzv", &["qzv"]),
        ("curl https://h/x;v=2 -u admin:qzv", &["qzv"]),
        ("curl https://h/(a) -u admin:qzv", &["qzv"]),
        (r#"curl -H "Cookie: a=1; b=2" -u admin:qzv h"#, &["qzv"]),
        (r#"curl -d "a && b" -u admin:qzv h"#, &["qzv"]),
        (r#"curl -d "say \"hi" -u admin:qzv h"#, &["qzv"]),
        (r#"curl -H "t: $(date -u +%H:%M)" -u admin:qzv h"#, &["qzv"]),
        (r#"curl $(cat url) -u admin:qzv"#, &["qzv"]),
        (r#"sh -c "date; curl -u admin:qzv h""#, &["qzv"]),
        ("true && sudo curl -u admin:qzv h", &["qzv"]),
        ("x=$(curl -su admin:qzv h)", &["qzv"]),
        ("curl h |& tee log; curl -u admin:qzv h", &["qzv"]),
        // A password with what ends things elsewhere.
        ("curl -u admin:q;z&v|w) h", &["q;z", "v|w"]),
        ("curl -u CORP\\admin:qzv h", &["qzv"]),
        ("curl -u \"admin:qzv,w]x\" h", &["qzv", "w]x"]),
    ];
    for (line, parts) in cases {
        for out in [clean(line), cut_password_values(line)] {
            for part in *parts {
                assert!(!out.contains(part), "{line} -> {out}");
            }
        }
    }
}

/// And what stays as it was written.
#[test]
fn hostile_keep_shapes_stay() {
    for line in [
        "docker run -u app:AppGroup img",
        r#"["docker","run","-u","app:AppGroup","img"]"#,
        "/usr/bin/docker exec -u root:root web ls",
        r#"sh -c "curl -s http://h && docker run -u app:AppGroup img""#,
        "curl -s http://h; docker run -u app:AppGroup img",
        "curl -s http://h || sudo -u app:staff ls",
        "sh -c 'wget -q h; date -u +%H:%M'",
        "wget -q h && date -u +%H:%M",
        "curl -s h | sort -u",
        r#"curl -H "t: $(date -u +%H:%M)" h"#,
        "x=$(date -u +%H:%M)",
        "curl h\ndocker run -u app:AppGroup img",
        r#"curl -u "apikey:" -H "X-Thing: 1" h"#,
        r#"["curl","-u","apikey:","-H","X-Thing: 1"]"#,
        r#"curl --user-agent "x:y" h"#,
        "curl --username:abc",
        "date -u +%H:%M",
        "chown -R app:AppGroup /srv/data",
        "curl -u admin h",
    ] {
        assert_eq!(clean(line), line);
    }
}

#[test]
fn a_random_run_before_a_host_shows_no_front() {
    let head = ["zq7vk2mt", "4xpw"].concat();
    let tail = ["gcyd", "ls8h"].concat();
    for c in [
        "$", "&", "*", ",", ";", "(", "#", "?", "^", "|", "{", "~", "!", "=",
    ] {
        let line = format!("login {head}{c}{tail}@host.example ok");
        let out = clean(&line);
        assert!(!out.contains(&head), "{line} -> {out}");
        assert!(!out.contains(&tail), "{line} -> {out}");
    }
    let vowelless = ["zqvkmtxp", "wrbngcyd"].concat();
    for line in [
        format!("{vowelless}=@host.example"),
        format!("to={head}{tail}!@host.example"),
    ] {
        let out = clean(&line);
        assert!(
            !out.contains(&vowelless) && !out.contains(&head),
            "{line} -> {out}"
        );
    }
}

#[test]
fn ordinary_text_before_an_address_stays() {
    for (line, want) in [
        ("(bob@example.com)", "(<email>)"),
        ("a,b@example.com", "a,<email>"),
        ("x!=bob@example.com", "x!=<email>"),
        ("(JohnSmith2024@example.com", "(<email>"),
        ("alice,mwright@example.com", "alice,<email>"),
    ] {
        assert_eq!(clean(line), want, "{line}");
    }
}

/// A password key inside the run in front of `@host` leaves the whole value
/// to the password rule, the part after the domain too.
#[test]
fn a_password_key_before_a_host_takes_the_whole_value() {
    let (a, b) = (["zq7vk", "2mt"].concat(), ["4xp", "wgc"].concat());
    for key in ["pw", "pass", "psk"] {
        for sep in [";", "&", ","] {
            for tail in ["/TailPart", ""] {
                for eq in ["=", ":"] {
                    let line = format!("db=1{sep}{key}{eq}{a}!{b}@x.de{tail}");
                    let out = clean(&line);
                    // `;pw:x@x.de` reads as `user:password@host` to an earlier
                    // rule, as on main: the password goes, the path stays.
                    let tail_stays = eq == ":" && sep != "&";
                    let gone = if tail_stays { "" } else { "TailPart" };
                    for part in [a.as_str(), b.as_str(), gone] {
                        if part.is_empty() {
                            continue;
                        }
                        assert!(!out.contains(part), "{line} -> {out}");
                    }
                }
            }
        }
    }
}
