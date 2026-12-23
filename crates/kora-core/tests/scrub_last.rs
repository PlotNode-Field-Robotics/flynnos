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
