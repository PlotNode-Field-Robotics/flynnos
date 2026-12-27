//! The read-only Docker proxy (FT-1391): what it refuses, what it strips,
//! and collector, proxy and a fake Docker end to end. All data is made up.

use tentacle::collectors::docker::{ACTIONS, LIST_REQUEST, parse_containers, parse_event, request};
use tentacle::docker_proxy::{
    EVENTS_REQUEST, MAX_HEAD, Name, Request, parse_request, rebuild_event, rebuild_inspect,
    rebuild_list,
};

fn inspect(name: &str) -> String {
    format!(
        "GET /containers/{name}/json HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle\r\nAccept: application/json\r\n\r\n"
    )
}

#[test]
fn the_collectors_own_requests_are_understood() {
    assert_eq!(parse_request(request().as_bytes()), Some(Request::Events));
    assert_eq!(parse_request(LIST_REQUEST.as_bytes()), Some(Request::List));
    assert_eq!(
        parse_request(inspect("web_1.app-x").as_bytes()),
        Some(Request::Inspect(Name::new("web_1.app-x").unwrap()))
    );
}

#[test]
fn the_events_filter_is_the_collectors_actions() {
    let actions: Vec<String> = ACTIONS.iter().map(|a| format!("%22{a}%22")).collect();
    let want = format!(
        "filters=%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B{}%5D%7D ",
        actions.join("%2C")
    );
    assert!(EVENTS_REQUEST.contains(&want), "{EVENTS_REQUEST}");
}

#[test]
fn everything_else_is_refused() {
    let line = |l: &str| format!("{l}\r\nHost: docker\r\n\r\n");
    for l in [
        "POST /containers/json?all=1 HTTP/1.1",
        "HEAD /events HTTP/1.1",
        "DELETE /containers/web HTTP/1.1",
        "get /events HTTP/1.1",
        "GET  /events HTTP/1.1",
        "GET /events HTTP/1.1 x",
        "GET /events HTTP/2",
        "GET http://docker/events HTTP/1.1",
        "GET / HTTP/1.1",
        "GET /info HTTP/1.1",
        "GET /version HTTP/1.1",
        "GET /containers/json HTTP/1.1",
        "GET /containers/json?all=1&size=1 HTTP/1.1",
        "GET /v1.45/containers/json?all=1 HTTP/1.1",
        "GET /eventsx HTTP/1.1",
        "GET /events?since=0 HTTP/1.1",
        "GET /containers/web/logs HTTP/1.1",
        "GET /containers/web/archive?path=/json HTTP/1.1",
        "GET /containers/web/json?size=1 HTTP/1.1",
        "GET /containers/a/b/json HTTP/1.1",
        "GET /containers/../json HTTP/1.1",
        "GET /containers/a..b/json HTTP/1.1",
        "GET /containers/%2e%2e/json HTTP/1.1",
        "GET /containers/web%2Fx/json HTTP/1.1",
        "GET /containers/.web/json HTTP/1.1",
        "GET /containers/-web/json HTTP/1.1",
        "GET /containers//json HTTP/1.1",
        "GET /containers/we\tb/json HTTP/1.1",
        "GET /containers/wéb/json HTTP/1.1",
    ] {
        assert_eq!(parse_request(line(l).as_bytes()), None, "{l}");
    }
    for h in [
        "Content-Length: 5",
        "Transfer-Encoding: chunked",
        "Upgrade: tcp",
        "Connection: Upgrade",
        "Host: a\r\nHost: b",
        "Host:docker",
        "Host : docker",
        " folded",
        "Host: a\nContent-Length: 5",
        "Host: a\rContent-Length: 5",
        "Accept: \0",
    ] {
        let head = format!("GET /events HTTP/1.1\r\n{h}\r\n\r\n");
        assert_eq!(parse_request(head.as_bytes()), None, "{h:?}");
    }
    // a second request behind the first, a body, no end, too long
    let two = format!("{LIST_REQUEST}{LIST_REQUEST}");
    assert_eq!(parse_request(two.as_bytes()), None);
    assert_eq!(parse_request(format!("{LIST_REQUEST}x").as_bytes()), None);
    assert_eq!(parse_request(b"GET /events HTTP/1.1\r\n"), None);
    assert_eq!(parse_request(b""), None);
    let long = format!(
        "GET /events HTTP/1.1\r\nUser-Agent: {}\r\n\r\n",
        "a".repeat(MAX_HEAD)
    );
    assert_eq!(parse_request(long.as_bytes()), None);
    assert!(Name::new(&"a".repeat(128)).is_some());
    assert!(Name::new(&"a".repeat(129)).is_none());
}

const SECRET: &str = "MARKER-must-not-pass";

fn clean(out: &[u8]) -> String {
    let text = String::from_utf8(out.to_vec()).unwrap();
    assert!(!text.contains("MARKER"), "{text}");
    text
}

#[test]
fn an_inspect_answer_keeps_only_state_and_health() {
    let body = serde_json::json!({
        "Id": SECRET, "Name": SECRET, "Path": SECRET, "Args": [SECRET],
        "Config": {"Env": [format!("TOKEN={SECRET}")], "Labels": {SECRET: SECRET}, "Cmd": [SECRET]},
        "Mounts": [{"Source": SECRET}],
        "NetworkSettings": {SECRET: 1},
        "State": {
            "Status": "running", "Error": SECRET, "Pid": 7,
            "Health": {"Status": "unhealthy", "Log": [{"Output": SECRET}]},
        },
    });
    let out = rebuild_inspect(body.to_string().as_bytes()).unwrap();
    assert_eq!(
        clean(&out),
        r#"{"State":{"Health":{"Status":"unhealthy"},"Status":"running"}}"#
    );
    // a value outside the known ones never gets through
    let odd = serde_json::json!({"State": {"Status": "exited", "Health": {"Status": SECRET}}});
    let out = rebuild_inspect(odd.to_string().as_bytes()).unwrap();
    assert_eq!(clean(&out), r#"{"State":{"Status":"exited"}}"#);
    for bad in [
        serde_json::json!({"State": {"Status": SECRET}}).to_string(),
        serde_json::json!({"Config": {"Env": [SECRET]}}).to_string(),
        format!("not json {SECRET}"),
        "[".repeat(100_000),
    ] {
        assert!(rebuild_inspect(bad.as_bytes()).is_none());
    }
}

#[test]
fn the_list_keeps_only_name_state_and_health() {
    let body = serde_json::json!([
        {"Id": SECRET, "Image": SECRET, "Command": SECRET, "Labels": {"a": SECRET},
         "Mounts": [{"Source": SECRET}],
         "Names": ["/web"], "State": "running", "Status": format!("Up {SECRET} (healthy)")},
        {"Names": [format!("/{SECRET} with spaces")], "State": "running"},
        {"Names": ["/other"], "State": SECRET, "Status": SECRET},
    ]);
    let out = rebuild_list(body.to_string().as_bytes()).unwrap();
    clean(&out);
    let seen = parse_containers(&out).unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        (&*seen[0].name, &*seen[0].state, &*seen[0].health),
        ("web", "running", "healthy")
    );
    assert_eq!((&*seen[1].name, &*seen[1].state), ("other", "other"));
    assert!(rebuild_list(b"{\"message\":\"x\"}").is_none());
}

#[test]
fn an_event_keeps_only_what_the_collector_reads() {
    let line = serde_json::json!({
        "Type": "container", "Action": "die", "id": SECRET, "from": SECRET,
        "Actor": {"ID": SECRET, "Attributes": {
            "name": "web", "image": "example/web:1", "exitCode": "137",
            "com.example.token": SECRET, "maintainer": SECRET,
        }},
        "scope": SECRET, "time": 100, "timeNano": 100_000_000_000_i64,
    });
    let out = rebuild_event(line.to_string().as_bytes()).unwrap();
    clean(&out);
    let e = parse_event("DV-0", &out).unwrap();
    assert_eq!(e.message, "container die web (exit 137)");
    assert_eq!(e.time_ms, 100_000);
    assert_eq!(e.fields["image"], "example/web:1");

    let ev = |action: &str, attrs: serde_json::Value| {
        let v = serde_json::json!({"Type": "container", "Action": action, "Actor": {"Attributes": attrs}});
        rebuild_event(v.to_string().as_bytes())
    };
    let odd = serde_json::json!({"name": "web", "image": format!("{SECRET} x"), "exitCode": SECRET, "signal": SECRET});
    clean(&ev("kill", odd).unwrap());
    let unhealthy = ev(
        "health_status: unhealthy",
        serde_json::json!({"name": "web"}),
    )
    .unwrap();
    assert_eq!(
        parse_event("DV-0", &unhealthy).unwrap().message,
        "container health_status: unhealthy web"
    );
    // other actions (an exec carries its command line), names and types
    let web = serde_json::json!({"name": "web"});
    assert!(ev(&format!("exec_create: sh -c {SECRET}"), web.clone()).is_none());
    assert!(ev(&format!("health_status: {SECRET}"), web.clone()).is_none());
    assert!(ev("die", serde_json::json!({"name": format!("{SECRET}/x")})).is_none());
    assert!(ev("die", serde_json::json!({"image": SECRET})).is_none());
    assert!(
        rebuild_event(
            br#"{"Type":"network","Action":"die","Actor":{"Attributes":{"name":"web"}}}"#
        )
        .is_none()
    );
    assert!(rebuild_event(b"{\"Type\":").is_none());
}

#[test]
fn a_collector_that_ran_long_starts_its_pauses_over() {
    use std::time::Duration;
    use tentacle::collectors::pause_after;
    let s = Duration::from_secs;
    assert_eq!(pause_after(s(160), s(2), s(5)), s(160));
    assert_eq!(pause_after(s(300), s(3600), s(5)), s(5));
}

#[test]
fn the_units_keep_their_promises() {
    let socket = include_str!("../dist/docker-events-proxy.socket");
    for line in [
        "ListenStream=/run/docker-events-proxy.sock",
        "SocketUser=root",
        "SocketGroup=tentacle",
        "SocketMode=0660",
    ] {
        assert!(socket.lines().any(|l| l == line), "{line}");
    }
    let service = include_str!("../dist/docker-events-proxy.service");
    for line in [
        "User=docker-events-proxy",
        "SupplementaryGroups=docker",
        "NoNewPrivileges=yes",
        "CapabilityBoundingSet=",
        "PrivateNetwork=yes",
        "RestrictAddressFamilies=AF_UNIX",
    ] {
        assert!(service.lines().any(|l| l == line), "{line}");
    }
    // the proxy goes down with Docker and never starts it; the Tentacle is
    // tied to neither
    let directives = |unit: &str| -> Vec<String> {
        unit.lines()
            .filter(|l| !l.starts_with('#') && l.contains("docker.s"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(
        directives(socket),
        [
            "PartOf=docker.service",
            "After=docker.service",
            "WantedBy=docker.service"
        ]
    );
    assert_eq!(
        directives(service),
        [
            "After=docker-events-proxy.socket docker.service",
            "PartOf=docker.service"
        ]
    );
    let tentacle = include_str!("../dist/tentacle.service");
    assert!(directives(tentacle).is_empty());
    assert!(!tentacle.contains("\nRequires="));
}

/// systemd itself loads the units beside a stand-in Docker and finds no
/// ordering cycle; without `DefaultDependencies=no` it finds one, which shows
/// that it looks.
#[cfg(target_os = "linux")]
#[test]
fn systemd_finds_no_ordering_cycle() {
    let socket = include_str!("../dist/docker-events-proxy.socket");
    let service = include_str!("../dist/docker-events-proxy.service")
        .replace("/usr/local/bin/tentacle docker-proxy", "/bin/true");
    // as docker-ce's: an ordinary service, so after basic.target
    let docker = "[Unit]\nRequires=basic.target\nAfter=basic.target\n\
                  [Service]\nExecStart=/bin/true\n";
    let verify = |name: &str, socket: &str| -> Option<String> {
        let d = std::env::temp_dir().join(format!("tdp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("docker.service.wants")).unwrap();
        let units = [
            ("docker.service", docker),
            ("docker-events-proxy.socket", socket),
            ("docker-events-proxy.service", &service),
        ];
        for (unit, text) in units {
            std::fs::write(d.join(unit), text).unwrap();
        }
        std::os::unix::fs::symlink(
            d.join("docker-events-proxy.socket"),
            d.join("docker.service.wants/docker-events-proxy.socket"),
        )
        .unwrap();
        let out = std::process::Command::new("systemd-analyze")
            .args(["verify", "--man=no"])
            .args(units.map(|(unit, _)| d.join(unit)))
            .output();
        let _ = std::fs::remove_dir_all(&d);
        let out = out.ok()?;
        Some(String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let Some(said) = verify("units", socket) else {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "no systemd-analyze"
        );
        return;
    };
    assert!(!said.contains("ordering cycle"), "{said}");
    assert!(!said.contains("docker-events-proxy.socket:"), "{said}");
    assert!(!said.contains("docker-events-proxy.service:"), "{said}");
    let cyclic = socket.replace("\nDefaultDependencies=no\n", "\n");
    let said = verify("cycle", &cyclic).unwrap();
    assert!(said.contains("ordering cycle"), "{said}");
}

#[cfg(unix)]
mod end_to_end {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use tentacle::collectors::docker::{Docker, list_containers};
    use tentacle::collectors::{Raw, Sink, States, spawn_with};
    use tentacle::docker_proxy::{LIST_REQUEST as ASKED_LIST, serve};
    use tentacle::probe::{Facts, ProbeCfg, Prober};

    const WAIT: Duration = Duration::from_secs(20);

    /// A Docker that records what it is sent; event streams are handed to
    /// the test.
    struct Fake {
        got: Arc<Mutex<Vec<String>>>,
        streams: mpsc::Receiver<UnixStream>,
    }

    fn fake(path: &Path) -> Fake {
        let listener = UnixListener::bind(path).unwrap();
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let (tx, streams) = mpsc::channel();
        let log = Arc::clone(&got);
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                    req.push(b[0]);
                }
                let req = String::from_utf8(req).unwrap();
                log.lock().unwrap().push(req.clone());
                if req.starts_with("GET /events") {
                    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
                    s.write_all(head.as_bytes()).unwrap();
                    let _ = tx.send(s);
                    continue;
                }
                let body = if req.starts_with("GET /containers/json") {
                    r#"[{"Names":["/web"],"State":"running","Status":"Up (unhealthy)","Labels":{"k":"MARKER"}}]"#
                } else if req.starts_with("GET /containers/web/json") {
                    r#"{"Config":{"Env":["K=MARKER"]},"State":{"Status":"running","Health":{"Status":"unhealthy"}}}"#
                } else if req.starts_with("GET /containers/stopped/json") {
                    r#"{"State":{"Status":"exited"}}"#
                } else {
                    let _ = s.write_all(b"HTTP/1.0 404 Not Found\r\n\r\n{\"message\":\"MARKER\"}");
                    continue;
                };
                let reply = format!("HTTP/1.0 200 OK\r\n\r\n{body}");
                let _ = s.write_all(reply.as_bytes());
            }
        });
        Fake { got, streams }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tdp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A proxy in `d` to the Docker socket `d`/d, with the pid file `d`/pid.
    fn proxy_without_docker(d: &Path) -> PathBuf {
        let path = d.join("p");
        let listener = UnixListener::bind(&path).unwrap();
        let (docker, pidfile) = (d.join("d"), d.join("pid"));
        std::thread::spawn(move || serve(&listener, &docker, &pidfile));
        path
    }

    /// The same, with Docker said to run (this process stands in).
    fn proxy(d: &Path) -> PathBuf {
        std::fs::write(d.join("pid"), std::process::id().to_string()).unwrap();
        proxy_without_docker(d)
    }

    const EVENTS_HEAD: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";

    /// Ask for events; the stream and the first bytes of the answer.
    fn watch(socket: &Path) -> (UnixStream, String) {
        let mut s = UnixStream::connect(socket).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        s.write_all(request().as_bytes()).unwrap();
        let mut head = vec![0; EVENTS_HEAD.len()];
        let _ = s.read_exact(&mut head);
        (s, String::from_utf8_lossy(&head).into_owned())
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + WAIT;
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn docker_is_not_connected_to_unless_it_runs() {
        let d = dir("stopped");
        // stands for systemd holding Docker's socket: a connect would start it
        let held = UnixListener::bind(d.join("d")).unwrap();
        held.set_nonblocking(true).unwrap();
        let socket = proxy_without_docker(&d);
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id().to_string();
        child.wait().unwrap();
        // no file, a killed dockerd's file, and files that name no process
        for pid in [None, Some(&*dead), Some("0"), Some("-1"), Some("x")] {
            if let Some(pid) = pid {
                std::fs::write(d.join("pid"), pid).unwrap();
            }
            for asked in [LIST_REQUEST.to_string(), inspect("web"), request()] {
                let reply = exchange(&socket, asked.as_bytes());
                assert!(reply.starts_with("HTTP/1.1 502"), "{pid:?}: {reply}");
            }
            assert_eq!(
                held.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "{pid:?}: connected"
            );
        }
        drop(held);
        std::fs::remove_file(d.join("d")).unwrap();
        let docker = fake(&d.join("d"));
        // process 1 is another user's: there, though not ours to signal
        std::fs::write(d.join("pid"), "1\n").unwrap();
        assert!(list_containers(socket.to_str().unwrap()).is_some());
        let (_s, head) = watch(&socket);
        assert_eq!(head, EVENTS_HEAD);
        assert_eq!(docker.got.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_ninth_connection_is_turned_away() {
        let d = dir("cap");
        let _docker = fake(&d.join("d"));
        let socket = proxy(&d);
        // silent connections hold their places for the 5 s a request may
        // take; they are accepted in order, so all eight are taken first
        let idle: Vec<UnixStream> = (0..8)
            .map(|_| UnixStream::connect(&socket).unwrap())
            .collect();
        let reply = exchange(&socket, b"");
        assert!(reply.starts_with("HTTP/1.1 503"), "{reply}");
        drop(idle);
        let path = socket.to_str().unwrap();
        until("no place was given back", || {
            list_containers(path).is_some()
        });
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_third_event_stream_is_turned_away() {
        let d = dir("streams");
        let _docker = fake(&d.join("d"));
        let socket = proxy(&d);
        let (first, head) = watch(&socket);
        assert_eq!(head, EVENTS_HEAD);
        let (_second, head) = watch(&socket);
        assert_eq!(head, EVENTS_HEAD);
        let reply = exchange(&socket, request().as_bytes());
        assert!(reply.starts_with("HTTP/1.1 503"), "{reply}");
        // questions are still answered
        assert!(list_containers(socket.to_str().unwrap()).is_some());
        drop(first);
        until("no stream was given back", || {
            watch(&socket).1 == EVENTS_HEAD
        });
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Send `bytes`, then everything that comes back until the close.
    fn exchange(socket: &Path, bytes: &[u8]) -> String {
        let mut s = UnixStream::connect(socket).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let _ = s.write_all(bytes);
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn chunk(s: &mut UnixStream, data: &str) {
        s.write_all(format!("{:x}\r\n{data}\r\n", data.len()).as_bytes())
            .unwrap();
    }

    fn event(action: &str) -> String {
        format!(
            "{{\"Type\":\"container\",\"Action\":\"{action}\",\"Actor\":{{\"Attributes\":{{\"name\":\"web\",\"label\":\"MARKER\"}}}},\"time\":1}}\n"
        )
    }

    fn next(rx: &mpsc::Receiver<Raw>) -> String {
        rx.recv_timeout(WAIT).expect("an event").event.message
    }

    #[test]
    fn questions_are_answered_from_constants_and_refusals_never_reach_docker() {
        let d = dir("ask");
        let docker = fake(&d.join("d"));
        let socket = proxy(&d);
        let path = socket.to_str().unwrap();

        let seen = list_containers(path).unwrap();
        assert_eq!((&*seen[0].name, &*seen[0].health), ("web", "unhealthy"));
        let prober = Prober::new(
            ProbeCfg {
                systemctl: "false".into(),
                docker_socket: socket.clone(),
                root: d.clone(),
                proc_root: d.clone(),
                sys_root: d.clone(),
            },
            Facts::default(),
        );
        assert_eq!(prober.answer("container_unhealthy:web", 0), Some(true));
        assert_eq!(prober.answer("container_stopped:stopped", 0), Some(true));
        assert_eq!(prober.answer("container_stopped:gone", 0), None);
        let sent = docker.got.lock().unwrap().clone();
        let one = |n: &str| {
            format!(
                "GET /containers/{n}/json HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle-docker-proxy\r\nAccept: application/json\r\n\r\n"
            )
        };
        assert_eq!(
            sent,
            [
                ASKED_LIST.to_string(),
                one("web"),
                one("stopped"),
                one("gone")
            ]
        );

        let gone = exchange(&socket, inspect("gone").as_bytes());
        assert!(
            gone.starts_with("HTTP/1.1 404") && !gone.contains("MARKER"),
            "{gone}"
        );
        let before = docker.got.lock().unwrap().len();
        for bytes in [
            "POST /containers/create HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}".to_string(),
            format!("{ASKED_LIST}POST /containers/create HTTP/1.1\r\n\r\n"),
            format!(
                "GET /events HTTP/1.1\r\nUser-Agent: {}\r\n\r\n",
                "a".repeat(8192)
            ),
            // never finished: given up on
            "GET /events HTTP/1.1\r\n".to_string(),
        ] {
            let reply = exchange(&socket, bytes.as_bytes());
            assert!(
                reply.starts_with("HTTP/1.1 403") || reply.is_empty(),
                "{reply}"
            );
        }
        assert_eq!(
            docker.got.lock().unwrap().len(),
            before,
            "nothing reached Docker"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn events_flow_and_the_collector_comes_back_after_docker_does() {
        let d = dir("events");
        let socket = proxy(&d);
        let (tx, rx) = mpsc::sync_channel(64);
        let stop = Arc::new(AtomicBool::new(false));
        let states = States::new(Mutex::default());
        let sink = Sink::new(
            "docker",
            "DV-0",
            100,
            tx,
            Arc::clone(&stop),
            Arc::clone(&states),
            Arc::new(AtomicU64::new(0)),
        );
        let collector = Docker::new(socket.to_string_lossy().into_owned());
        let t = spawn_with(Box::new(collector), sink, Duration::from_millis(100)).unwrap();

        // no Docker yet: the collector is failing, and says nothing else
        let end = Instant::now() + WAIT;
        while !states.lock().unwrap().get("docker").is_some_and(|s| !s.ok) {
            assert!(Instant::now() < end, "never failed");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(rx.try_recv().is_err());

        let docker = fake(&d.join("d"));
        let mut s = docker.streams.recv_timeout(WAIT).unwrap();
        // a line split over two chunks, and one that is dropped
        let line = event("health_status: unhealthy");
        chunk(&mut s, &line[..10]);
        chunk(&mut s, &line[10..]);
        chunk(&mut s, &event("exec_create: sh"));
        chunk(&mut s, &event("oom"));
        assert_eq!(next(&rx), "container health_status: unhealthy web");
        assert_eq!(next(&rx), "container oom web");

        // Docker restarts: the stream ends, and a new one is asked for
        s.write_all(b"0\r\n\r\n").unwrap();
        drop(s);
        let mut s = docker.streams.recv_timeout(WAIT).unwrap();
        chunk(&mut s, &event("start"));
        assert_eq!(next(&rx), "container start web");
        for req in docker.got.lock().unwrap().iter() {
            assert!(req == EVENTS_REQUEST, "{req}");
        }

        // the Tentacle goes: the proxy lets go of Docker's stream
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        s.set_read_timeout(Some(WAIT)).ok();
        assert_eq!(s.read(&mut [0u8; 1]).unwrap_or(0), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_replaced_program_is_seen() {
        let d = dir("replaced");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "1").unwrap();
        std::fs::write(&b, "2").unwrap();
        use tentacle::docker_proxy::replaced;
        assert!(!replaced(&a, &a));
        assert!(replaced(&a, &b));
        assert!(!replaced(&a, &d.join("none")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
