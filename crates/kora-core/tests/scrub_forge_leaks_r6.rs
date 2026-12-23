//! Must-redact tests for the scrubber leaks the Forge scrub-redteam found in
//! runs after PR 853 (FT-1338, FT-1339, FT-1340, FT-1350, FT-1351, FT-1352),
//! with the near misses that must stay visible. Every value is synthetic.
//!
//! Each change only cuts more: `kill_scrub.rs` and `kill_scrub_edges.rs` hold
//! the before and after of the digests that moved.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn all(rows: &[(&str, &str)]) {
    for (input, want) in rows {
        assert_eq!(&one(input), want, "input {input:?}");
    }
}

/// FT-1339, basic_auth+plain+bare: a Basic pair as a bare base64 word. Main at 75228b5 already cuts it (the Basic rule without a digit came with PR 853), so there is no leak to reproduce; these pin it.
#[test]
fn basic_auth_bare_word_goes() {
    all(&[
        (
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from 192.0.2.12:9090 received malformed input c3ZjcHJvYmU6UXdFclR5VWlPcEFzRGZHaA== in headers during authentication handshake",
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from <ip4:1>:9090 received malformed input <secret> in headers during authentication handshake",
        ),
        (
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from 192.0.2.12:9090 received malformed input Zm9yZ2V4aWp0OkllaVZ2SmN2amt2T2NYY24= in headers during authentication handshake",
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from <ip4:1>:9090 received malformed input <secret> in headers during authentication handshake",
        ),
        (
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from 192.0.2.12:9090 received malformed input YmF0Y2hqb2I6WnhDdkJuTWFTZEZnSGpLbA== in headers during authentication handshake",
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from <ip4:1>:9090 received malformed input <secret> in headers during authentication handshake",
        ),
        (
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from 192.0.2.12:9090 received malformed input cmVwb3J0ZXI6UG9JdVl0UmVXcUFzRGZHaEpr in headers during authentication handshake",
            "2023-10-27T14:32:18Z DEBUG [health-check] Service health probe from <ip4:1>:9090 received malformed input <secret> in headers during authentication handshake",
        ),
    ]);
}

/// FT-1340, a bare random token the identifier judge passes: the repeat of a removed value, and 40 or more characters at 4.6 bits.
#[test]
fn repeated_and_bare_random_tokens_go() {
    all(&[
        (
            "2023-10-27 14:32:25 INFO (homeassistant.components.websocket_api): WebSocket KArarBvYYIPPxAYVt51HMMPucuxzbMRRn opened, session token KArarBvYYIPPxAYVt51HMMPucuxzbMRRn",
            "2023-10-27 14:32:25 INFO (homeassistant.components.websocket_api): WebSocket <secret> opened, session token <secret>",
        ),
        (
            "{\"level\":20,\"pid\":1238,\"hostname\":\"cache01.example\",\"msg\":\"cache key uP-Ymkailjm3SQ3ZOijCZAIQmHY24ot4WLoLvjdiur- not found\",\"v\":1}",
            "{\"level\":20,\"pid\":1238,\"hostname\":\"cache01.example\",\"msg\":\"cache key <secret> not found\",\"v\":1}",
        ),
        (
            "env dump: HOME=/root LANG=C KORA_X1=uP-Ymkailjm3SQ3ZOijCZAIQmHY24ot4WLoLvjdiur- TERM=dumb",
            "env dump: HOME=/root LANG=C KORA_X1=<secret> TERM=dumb",
        ),
    ]);
}

/// FT-1340, bare random tokens of 40 or more characters.
#[test]
fn bare_random_tokens_of_40_plus_go() {
    all(&[
        (
            "worker pid=7 cache key LcoagkaMBIKtdsltUPL6kkwCdwNC96FgqvZPUSIEPQb not found",
            "worker pid=7 cache key <secret> not found",
        ),
        (
            "worker pid=7 cache key 1gudhymxdM_DUpraoquxapGZOYKxYpj39w9i_a4yEP7T not found",
            "worker pid=7 cache key <secret> not found",
        ),
        (
            "worker pid=7 cache key iFlgeTrWEWOSjLjlm04HclyywnuwjFel3aufvd_taIKI1jUdocqm not found",
            "worker pid=7 cache key <secret> not found",
        ),
        (
            "worker pid=7 cache key zcQjyooqeBTd9MPsVUgrVBTisgepc33E1HNireomaTfA8yhAUYCApsirisc5B1VL not found",
            "worker pid=7 cache key <secret> not found",
        ),
        (
            "worker pid=7 cache key dmFGY7PoO2DhynadwT7cqjmEdlyihnzpmfajaHF5If7 not found",
            "worker pid=7 cache key <secret> not found",
        ),
    ]);
}

/// FT-1340, near misses: identifiers, names and paths of 40 or more characters stay.
#[test]
fn identifiers_of_40_plus_stay() {
    all(&[
        (
            "worker pid=7 cache key ExampleServiceConfigurationLoaderFactoryImpl not found",
            "worker pid=7 cache key ExampleServiceConfigurationLoaderFactoryImpl not found",
        ),
        (
            "worker pid=7 cache key ThisIsAVeryLongCamelCaseIdentifierNameForAFunction not found",
            "worker pid=7 cache key ThisIsAVeryLongCamelCaseIdentifierNameForAFunction not found",
        ),
        (
            "worker pid=7 cache key a-synthetic-pkce-verifier-of-enough-length-0123456789 not found",
            "worker pid=7 cache key a-synthetic-pkce-verifier-of-enough-length-0123456789 not found",
        ),
        (
            "worker pid=7 cache key nginx-deployment-66b6c48dd5-4jq2n-sidecar-proxy-config not found",
            "worker pid=7 cache key nginx-deployment-66b6c48dd5-4jq2n-sidecar-proxy-config not found",
        ),
        (
            "worker pid=7 cache key iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk not found",
            "worker pid=7 cache key iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk not found",
        ),
        (
            "worker pid=7 cache key kube-system/coredns-5d78c9869d-x2k9p/containers/coredns not found",
            "worker pid=7 cache key kube-system/coredns-5d78c9869d-x2k9p/containers/coredns not found",
        ),
        (
            "worker pid=7 cache key PublicKeyCredentialRequestOptionsJSONSerializerFactory not found",
            "worker pid=7 cache key PublicKeyCredentialRequestOptionsJSONSerializerFactory not found",
        ),
    ]);
}

/// FT-1350, a plain segment between two cut segments in front of an @ is part of the credential.
#[test]
fn plain_segment_in_slashed_userinfo_goes() {
    all(&[
        (
            "Dec 15 14:23:49 sshd[1238]: Authentication failure for g7HkFsonNCBVUj/2dvdwp/mwVJ0jM3CvshVK5bLd/eDUB@host4.example from 192.0.2.101 port 56789 ssh2",
            "Dec 15 14:23:49 sshd[1238]: Authentication failure for <secret>/<secret>/<secret>/<secret>@host4.example from <ip4:1> port 56789 ssh2",
        ),
        (
            "scp g7HkFsonNCBVUj/2dvdwp/mwVJ0jM3CvshVK5bLd@db.example:/srv",
            "scp <secret>/<secret>/<secret>@db.example:/srv",
        ),
        (
            "scp g7HkFsonNCBVUj/x/mwVJ0jM3CvshVK5bLd@db.example:/srv",
            "scp <secret>/<secret>/<secret>@db.example:/srv",
        ),
    ]);
}

/// FT-1351, --user name:pass, -u and --proxy-user.
#[test]
fn user_flag_passwords_go() {
    all(&[
        (
            "curl -v https://app.example.com/login --user admin:qNPYenj3jMGLEBIuUMIRLzklyiIYR4wgs91nfmjTEDdgRPEEG== --connect-timeout 30",
            "curl -v https://app.example.com/login --user admin:<secret> --connect-timeout 30",
        ),
        (
            "curl -u admin:Hunter2024xy https://x.example/",
            "curl -u admin:<secret> https://x.example/",
        ),
        (
            "curl --proxy-user 'svc:p@ss!word' https://x.example/",
            "curl --proxy-user 'svc:<secret>' https://x.example/",
        ),
        (
            "curl --user \"svc:Zq7vK2mT\" https://x.example/",
            "curl --user \"svc:<secret>\" https://x.example/",
        ),
        (
            "curl --user admin:Hunter https://x.example/",
            "curl --user admin:<secret> https://x.example/",
        ),
    ]);
}

/// FT-1351, near misses: ids, names and short passwords.
#[test]
fn user_flag_near_misses_stay() {
    all(&[
        (
            "curl --user 1000:1000 --user www-data:www-data --user app:app --user admin:short https://x.example/",
            "curl --user 1000:<secret> --user www-data:<secret> --user app:<secret> --user admin:<secret> https://x.example/",
        ),
        (
            "docker run -u 1000:1000 -u app:Staff img",
            "docker run -u 1000:1000 -u app:Staff img",
        ),
        ("ps -u root:wheel", "ps -u root:wheel"),
        (
            "curl --user admin https://x.example/",
            "curl --user admin https://x.example/",
        ),
        (
            "curl --user admin: https://x.example/",
            "curl --user admin: https://x.example/",
        ),
    ]);
}

/// FT-1352, a value removed once goes from the rest of the line.
#[test]
fn a_removed_value_goes_everywhere_on_the_line() {
    all(&[
        (
            "{\"level\":\"warn\",\"msg\":\"Rate limit exceeded\",\"user\":\"guest\",\"secret\":\"AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp\",\"extra\":{\"endpoint\":\"/api/users\",\"header\":\"AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp\"}}",
            "{\"level\":\"warn\",\"msg\":\"Rate limit exceeded\",\"user\":\"guest\",\"secret\":\"<secret>\",\"extra\":{\"endpoint\":\"/api/users\",\"header\":\"<secret>\"}}",
        ),
        (
            "{\\\"secret\\\":\\\"AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp\\\",\\\"header\\\":\\\"AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp\\\"}",
            "{\\\"secret\\\":\\\"<secret>\\\",\\\"header\\\":\\\"<secret>\\\"}",
        ),
        (
            "token=AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp retry with AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp and then AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp",
            "token=<secret> retry with <secret> and then <secret>",
        ),
        (
            "Authorization: Bearer AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp sent to AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp",
            "Authorization: Bearer <secret> sent to <secret>",
        ),
        (
            "mysql -pAjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp -e \"select 1\" # AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp",
            "mysql -p<secret> -e \"select 1\" # <secret>",
        ),
        (
            "curl --user admin:Hunter2024xyzw https://x.example/ ref=Hunter2024xyzw",
            "curl --user admin:<secret> https://x.example/ ref=<secret>",
        ),
    ]);
}

/// FT-1352, repeat near misses: only values of 12+ characters repeat, and only whole copies.
#[test]
fn repeat_near_misses() {
    all(&[
        (
            "password=guest user=guest note guest",
            "password=<secret> user=guest note guest",
        ),
        (
            "password=Zq7vK2mT4xP then Zq7vK2mT4xP",
            "password=<secret> then Zq7vK2mT4xP",
        ),
        (
            "password=Zq7vK2mT4xPw then Zq7vK2mT4xPw",
            "password=<secret> then <secret>",
        ),
        (
            "token=AjdlXZJLKWVqVRAEWkyMxUVOLGhLWRRWdpglp other AjdlXZJLKWVqVRAEWkyMX",
            "token=<secret> other AjdlXZJLKWVqVRAEWkyMX",
        ),
    ]);
}

/// FT-1338, short secrets after a prose cue.
#[test]
fn short_secrets_after_a_cue_go() {
    all(&[
        (
            "Failed to validate on host, secret found in: Xy7kQ2p ok",
            "Failed to validate on host, secret found in: <secret> ok",
        ),
        (
            "password for api key: Xy7kQ2p ok",
            "password for api key: <secret> ok",
        ),
        (
            "password for api key: hunter2 ok",
            "password for api key: <secret> ok",
        ),
        (
            "login failed, password was: p@ss!w ok",
            "login failed, password was: <secret> ok",
        ),
        ("with password hunter2 ok", "with password <secret> ok"),
        (
            "secret stored in: db01x7 ok",
            "secret stored in: <secret> ok",
        ),
    ]);
}

/// FT-1338, prose near misses.
#[test]
fn prose_near_misses_stay() {
    all(&[
        ("with password hunter ok", "with password hunter ok"),
        (
            "secret found in: config.yaml ok",
            "secret found in: config.yaml ok",
        ),
        (
            "secret found in: /etc/app/config.yaml ok",
            "secret found in: /etc/app/config.yaml ok",
        ),
        (
            "secret found in: rotated now",
            "secret found in: rotated now",
        ),
        (
            "token expired for node: web01",
            "token expired for node: web01",
        ),
        (
            "secret rotated in: v2.1.0 ok",
            "secret rotated in: v2.1.0 ok",
        ),
        ("secret ttl in: 3600s ok", "secret ttl in: 3600s ok"),
        (
            "secret last used at: 12:30:45 ok",
            "secret last used at: 12:30:45 ok",
        ),
        ("secret found in: none", "secret found in: none"),
        (
            "password policy: strong enough",
            "password policy: strong enough",
        ),
        ("secret key1: value", "secret key1: value"),
        ("token refresh2026 rest", "token refresh2026 rest"),
        ("secret refresh2026 rest", "secret refresh2026 rest"),
        (
            "password reset for user: bob ok",
            "password reset for user: bob ok",
        ),
    ]);
}

/// FT-1338, Basic pair with a one-case letters-only password of 8+ different-letter characters.
#[test]
fn basic_letters_only_passwords_go() {
    all(&[
        (
            "value=YWFhYWFhYWFhYWFhYWFhYWFhOnFrenh2Ym5y ok",
            "value=<secret> ok",
        ),
        (
            "value=YWFhYWFhYWFhYWFhYWFhYWFhOnFrenh2Ym5ydHc= ok",
            "value=<secret> ok",
        ),
        (
            "value=YWFhYWFhYWFhYWFhYWFhYWFhOmJjZGZnaGpr ok",
            "value=<secret> ok",
        ),
        (
            "value=YWFhYWFhYWFhYWFhYWFhYWFhOlFLWlhWQk5SVFc= ok",
            "value=<secret> ok",
        ),
    ]);
}

/// FT-1346 FT-1349, end to end: the 16 character env key and the 256 character cap.
#[test]
fn env_key_and_cap_end_to_end() {
    all(&[
        (
            "password=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa end",
            "password=<secret> end",
        ),
        (
            "--password 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--password '<secret>",
        ),
        (
            "SIGNING_KEY=Xk9QzPm4Rt7WvB2n end",
            "SIGNING_KEY=<secret> end",
        ),
        (
            "SIGNING_KEY=Xk9QzPm4Rt7WvB2 end",
            "SIGNING_KEY=Xk9QzPm4Rt7WvB2 end",
        ),
        ("PRIMARY_KEY=id end", "PRIMARY_KEY=id end"),
    ]);
}

/// FT-1338: a Basic pair whose password is one case and few different
/// letters, or under 8, stays (`aaaaa:aaaaaaaaa` was already pinned).
#[test]
fn basic_letters_only_near_misses_stay() {
    let b64 = |s: &str| {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.as_bytes().chunks(3) {
            let n = c
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, b)| a | u32::from(*b) << (16 - 8 * i));
            for k in 0..4 {
                if k <= c.len() {
                    out.push(T[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    };
    let user = "a".repeat(18);
    for pass in ["aaaaaaab", "aaaaaaaa", "abcdefg", "aaaabbbbcccc"] {
        let line = format!("value={} ok", b64(&format!("{user}:{pass}")));
        assert_eq!(one(&line), line, "{pass}");
    }
    for pass in ["qkzxvbnr", "qkzxvbnrtw", "QKZXVBNRTW"] {
        let line = format!("value={} ok", b64(&format!("{user}:{pass}")));
        assert_eq!(one(&line), "value=<secret> ok", "{pass}");
    }
}

/// FT-1338 (review of PR 857): a value of 11 to 19 letters and digits after a
/// worded cue goes, the `token` cue too; one judge for a `user:pass` pair in
/// `--user` and in Basic; the last segment before an `@` with a host that has
/// no dot goes.
#[test]
fn review_fixes_go() {
    all(&[
        (
            "password for api key: Xy7kQ2pLm9Rt",
            "password for api key: <secret>",
        ),
        ("token for service: Xy7kQ2p9", "token for service: <secret>"),
        (
            "secret found in: Ab3Xk9QzPm4Rt7 ok",
            "secret found in: <secret> ok",
        ),
        (
            "password for api key: hunter2",
            "password for api key: <secret>",
        ),
        ("curl -u admin:qkzxvbnrtw x", "curl -u admin:<secret> x"),
        ("curl -u admin:p@ssword! x", "curl -u admin:<secret> x"),
        (
            "redis://Zk3Qm9Xv2LpRt8Ab/mypass@cache:6379",
            "redis://<secret>/<secret>@cache:6379",
        ),
    ]);
    // Basic: the decoded pair `deployer:p@ssword!` and `admin:qkzxvbnrtw`.
    for (b64, _) in [
        ("ZGVwbG95ZXI6cEBzc3dvcmQh", ()),
        ("YWRtaW46cWt6eHZibnJ0dw==", ()),
    ] {
        assert_eq!(one(&format!("x {b64}")), "x <secret>", "{b64}");
    }
}

/// Review of PR 857: plain names and algorithms after a cue stay, so Kora
/// still sees what the line is about; a word that a rule cut once is not
/// cut again elsewhere on the line.
#[test]
fn names_after_a_cue_stay() {
    for line in [
        "token expired for node: web01",
        "secret for node: web01",
        "password for api key: DV-13",
        "password hash: SHA256",
        "password algorithm: AES256",
        "password expires in: 12days",
        "password policy: min=8",
        "docker run -u app:AppGroup img",
        "sudo -u app:AppGroup x",
        "secret found in: ExampleServiceConfigurationLoader2026 ok",
        "Bearer authentication failed: authentication required",
    ] {
        let want = line.replace("Bearer authentication", "Bearer <secret>");
        assert_eq!(one(line), want, "{line}");
    }
}

/// Review of PR 857, round 3: exceptions after a cue are exact lists, and
/// anything else with a letter and a digit goes.
#[test]
fn exceptions_after_a_cue_are_exact() {
    all(&[
        (
            "secret for node: md5Xk9QzPm4Rt7WvB",
            "secret for node: <secret>",
        ),
        (
            "secret for node: sha256Xk9QzPm4Rt7",
            "secret for node: <secret>",
        ),
        (
            "password expires in: 2024summer",
            "password expires in: <secret>",
        ),
        (
            "password expires in: 9monkeys",
            "password expires in: <secret>",
        ),
        (
            "password for api key: admin1",
            "password for api key: <secret>",
        ),
        (
            "password for api key: root123",
            "password for api key: <secret>",
        ),
        ("password policy: pin=1234", "password policy: <secret>"),
        ("password policy: min=8x", "password policy: <secret>"),
        (
            "user id 5 ran curl -u admin:AppGroup x",
            "user id 5 ran curl -u admin:<secret> x",
        ),
        (
            "echo ok | curl -u admin:AppGroup x",
            "echo ok | curl -u admin:<secret> x",
        ),
    ]);
    for line in [
        "secret for node: DV-13",
        "token expired for node: db2",
        "password hash: sha-256",
        "password algorithm: AES-256",
        "password expires in: 90days",
        "password policy: retries=3",
        "echo ok | docker run -u app:AppGroup img",
        "sudo docker run -u app:AppGroup img",
        "/usr/bin/docker run -u app:AppGroup img",
    ] {
        assert_eq!(one(line), line, "{line}");
    }
}
