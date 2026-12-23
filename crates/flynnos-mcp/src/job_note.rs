//! What a `device` job is about to do to units and packages (FT-1403), so
//! that Kora can say it on a row whose line falls inside the job
//! ([`kora::jobs`]). The note is words only: it quiets nothing.
//!
//! The command is read, never run or kept. Every simple command of the text
//! counts, and only what is certain: a unit verb of `systemctl` or
//! `service`, or a package manager installing, upgrading or removing. A
//! command with a variable or a glob says nothing. A text with a heredoc, a
//! command substitution, a group, a loop or an `if` says nothing at all. A
//! command after `||` may not run, so it says nothing, and neither does one
//! after `&&` unless what is left of it is known to work (a unit or package
//! command, `cd`, `rw` and the like). `ssh`, containers and
//! other wrappers that act elsewhere are just other commands. Never guess.

use std::collections::BTreeSet;
use std::iter::Peekable;
use std::str::Chars;

use kora::jobs::unit_ok;

/// What a command text is certain to work on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Work {
    pub units: BTreeSet<String>,
    pub package: bool,
}

#[derive(Debug, Default)]
struct Word {
    text: String,
    /// The shell would change it (a variable or a glob).
    unsure: bool,
}

/// The words that make which commands run a matter of the shell's logic.
const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "function", "select", "coproc", "{", "}", "!",
];

/// One simple command and how it is tied to its neighbours.
#[derive(Debug, Default)]
struct Simple {
    words: Vec<Word>,
    /// The first of a list: after `;`, a newline or `&`.
    starts: bool,
    /// `&&` follows: what comes next runs only if this one works.
    and_next: bool,
}

#[derive(Default)]
struct Lexer {
    commands: Vec<Simple>,
    /// Past the first command of a list.
    within: bool,
    /// After `&&`, `||` or `|`, where a newline only goes on.
    joined: bool,
    words: Vec<Word>,
    word: Option<Word>,
    /// The next word is a redirection's target.
    target: bool,
    /// In the part of a list after `||`.
    skip: bool,
}

impl Lexer {
    fn push(&mut self, c: char, unsure: bool) {
        let w = self.word.get_or_insert_default();
        w.text.push(c);
        w.unsure |= unsure;
    }

    fn end_word(&mut self) {
        if let Some(w) = self.word.take()
            && !std::mem::take(&mut self.target)
        {
            self.words.push(w);
        }
    }

    /// End the simple command. `None`: the whole text cannot be read.
    fn end_command(&mut self) -> Option<()> {
        self.end_word();
        let words = std::mem::take(&mut self.words);
        if let Some(first) = words.first() {
            if KEYWORDS.contains(&first.text.as_str()) {
                return None;
            }
            self.joined = false;
            let starts = !std::mem::replace(&mut self.within, true);
            if !self.skip {
                self.commands.push(Simple {
                    words,
                    starts,
                    and_next: false,
                });
            }
        }
        Some(())
    }

    /// `;`, a newline or `&`: what comes next does not depend on what was.
    fn end_list(&mut self) {
        self.skip = false;
        self.within = false;
        self.joined = false;
    }

    fn redirect(&mut self, chars: &mut Peekable<Chars<'_>>) {
        // `2>`: the number belongs to the redirection
        if self
            .word
            .as_ref()
            .is_some_and(|w| w.text.bytes().all(|b| b.is_ascii_digit()))
        {
            self.word = None;
        }
        self.end_word();
        while chars.next_if(|c| matches!(c, '>' | '&' | '|')).is_some() {}
        self.target = true;
    }
}

/// The simple commands of `text` that are certain to be tried. `None`: the
/// text cannot be read with certainty.
fn commands(text: &str) -> Option<Vec<Simple>> {
    let mut l = Lexer::default();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                l.word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => l.push(c, false),
                    }
                }
            }
            '"' => {
                l.word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        '$' if chars.peek() == Some(&'(') => return None,
                        '$' => l.push('$', true),
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c => l.push(c, false),
                        },
                        c => l.push(c, false),
                    }
                }
            }
            '\\' => match chars.next()? {
                '\n' => {}
                c => l.push(c, false),
            },
            '`' | '(' | ')' => return None,
            '$' if chars.peek() == Some(&'(') => return None,
            '$' | '*' | '?' | '[' => l.push(c, true),
            '{' | '}' => l.push(c, true),
            '#' if l.word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '<' if chars.peek() == Some(&'<') => return None,
            '<' | '>' => l.redirect(&mut chars),
            '&' if chars.peek() == Some(&'>') => l.redirect(&mut chars),
            '&' => {
                let and = chars.next_if_eq(&'&').is_some();
                l.end_word();
                // `>f && x`: whether x runs hangs on a redirection alone
                if and && l.words.is_empty() {
                    return None;
                }
                l.end_command()?;
                if and {
                    if let Some(c) = l.commands.last_mut() {
                        c.and_next = true;
                    }
                    l.joined = true;
                } else {
                    l.end_list();
                }
            }
            '|' => {
                let or = chars.next_if_eq(&'|').is_some();
                chars.next_if_eq(&'&');
                l.end_command()?;
                l.skip |= or;
                l.joined = true;
            }
            ';' | '\n' => {
                if c == ';' && chars.peek() == Some(&';') {
                    return None;
                }
                // `a ||` and then `b` on the next line is one list
                if c == '\n' && l.joined && l.word.is_none() && l.words.is_empty() {
                    continue;
                }
                l.end_command()?;
                l.end_list();
            }
            c if c.is_whitespace() => l.end_word(),
            c => l.push(c, false),
        }
    }
    l.end_command()?;
    Some(l.commands)
}

fn assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// The program and its arguments, past `sudo`, `env` and the like. `None`
/// for a wrapper with an option that is not known to leave the command here.
fn program<'a>(words: &[&'a str]) -> Option<(&'a str, Vec<&'a str>)> {
    let mut w = words.iter().copied().peekable();
    loop {
        let first = w.next()?;
        if assignment(first) {
            continue;
        }
        match first.rsplit('/').next().unwrap_or(first) {
            "sudo" | "doas" => {
                while let Some(o) = w.next_if(|o| o.starts_with('-')) {
                    match o {
                        "--" => break,
                        "-n" | "-E" | "-H" | "-S" | "--non-interactive" | "--preserve-env" => {}
                        "-u" if w.next() == Some("root") => {}
                        _ => return None,
                    }
                }
            }
            "env" | "nohup" => {}
            "nice" => {
                if w.next_if_eq(&"-n").is_some() {
                    w.next();
                }
            }
            "timeout" => {
                let time = w.next()?;
                if !time.starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }
            }
            base => return Some((base, w.collect())),
        }
    }
}

fn systemctl(args: &[&str]) -> Option<Vec<String>> {
    let (mut now, mut plain) = (false, Vec::new());
    for a in args {
        match *a {
            "--now" => now = true,
            "--no-block" | "--quiet" | "-q" | "--force" | "-f" | "--no-pager"
            | "--no-ask-password" | "--system" | "--wait" | "--no-wall" | "--no-reload"
            | "--no-warn" | "--full" | "-l" => {}
            o if o.starts_with("--job-mode=") => {}
            o if o.starts_with('-') => return None,
            w => plain.push(w),
        }
    }
    let (verb, units) = plain.split_first()?;
    let works = match *verb {
        "start" | "stop" | "restart" | "try-restart" | "reload-or-restart" => true,
        "enable" | "disable" => now,
        _ => false,
    };
    (works && units.iter().all(|u| unit_ok(u)))
        .then(|| units.iter().map(|u| (*u).to_string()).collect())
}

/// Is this a package manager changing what is installed?
fn packages(program: &str, args: &[&str]) -> bool {
    let mut plain = Vec::new();
    let mut mode = None;
    let mut a = args.iter().copied();
    while let Some(x) = a.next() {
        if !x.starts_with('-') {
            plain.push(x);
            continue;
        }
        let known = match program {
            "apt" | "apt-get" => match x {
                "-o" => a
                    .next()
                    .is_some_and(|v| v.starts_with("Dpkg::") || v.starts_with("DPkg::")),
                "-t" => a.next().is_some(),
                "--yes"
                | "--assume-yes"
                | "--quiet"
                | "--no-install-recommends"
                | "--install-recommends"
                | "--no-install-suggests"
                | "--reinstall"
                | "--purge"
                | "--autoremove"
                | "--auto-remove"
                | "--only-upgrade"
                | "--allow-downgrades"
                | "--allow-change-held-packages"
                | "--allow-releaseinfo-change"
                | "--fix-broken"
                | "--fix-missing"
                | "--no-upgrade"
                | "--with-new-pkgs" => true,
                _ => short(x, "yqfmV"),
            },
            "dnf" => {
                matches!(
                    x,
                    "--assumeyes"
                        | "--quiet"
                        | "--refresh"
                        | "--nogpgcheck"
                        | "--allowerasing"
                        | "--best"
                        | "--nobest"
                        | "--skip-broken"
                ) || x.starts_with("--enablerepo=")
                    || short(x, "yq")
            }
            "apk" => {
                matches!(
                    x,
                    "--update-cache" | "--no-cache" | "--quiet" | "--no-interactive"
                ) || short(x, "Uq")
            }
            "pacman" => {
                if let Some(rest) = x.strip_prefix("-S") {
                    mode = Some(('S', rest.contains('u')));
                    rest.chars().all(|c| matches!(c, 'y' | 'u' | 'q'))
                } else if let Some(rest) = x.strip_prefix("-R") {
                    mode = Some(('R', false));
                    rest.chars()
                        .all(|c| matches!(c, 'n' | 's' | 'u' | 'd' | 'c'))
                } else {
                    matches!(x, "--noconfirm" | "--needed" | "--quiet" | "-q")
                }
            }
            "nixos-rebuild" => match x {
                "--flake" | "-j" => a.next().is_some(),
                "--option" => a.next().is_some() && a.next().is_some(),
                "--upgrade" | "--upgrade-all" | "--fast" | "--show-trace" | "--impure"
                | "--use-remote-sudo" | "--no-build-nix" => true,
                _ => false,
            },
            _ => false,
        };
        // an option not known may mean another root, or only a dry run
        if !known {
            return false;
        }
    }
    let verb = plain.first().copied().unwrap_or("");
    match program {
        "apt" | "apt-get" => matches!(
            verb,
            "install"
                | "upgrade"
                | "remove"
                | "purge"
                | "dist-upgrade"
                | "full-upgrade"
                | "reinstall"
                | "autoremove"
        ),
        "dnf" => matches!(
            verb,
            "install"
                | "upgrade"
                | "update"
                | "remove"
                | "erase"
                | "reinstall"
                | "autoremove"
                | "distro-sync"
                | "downgrade"
        ),
        "apk" => matches!(verb, "add" | "del" | "upgrade"),
        "pacman" => match mode {
            // `-Sy` alone only fetches the lists
            Some(('S', upgrade)) => upgrade || !plain.is_empty(),
            Some(_) => !plain.is_empty(),
            None => false,
        },
        "nixos-rebuild" => plain.len() == 1 && matches!(verb, "switch" | "boot" | "test"),
        _ => false,
    }
}

/// `-yq`: a bundle of short options, all of them in `known`.
fn short(x: &str, known: &str) -> bool {
    x.strip_prefix('-')
        .is_some_and(|s| !s.is_empty() && s.chars().all(|c| known.contains(c)))
}

/// A command that changes no unit or package and can be taken to work, so
/// that what follows its `&&` still counts.
fn steady(name: &str, args: &[&str]) -> bool {
    let plain: Vec<&str> = args
        .iter()
        .copied()
        .filter(|a| !a.starts_with('-'))
        .collect();
    match name {
        "cd" | "rw" | "ro" | "sleep" => true,
        "apt" | "apt-get" | "apk" => plain == ["update"],
        "systemctl" => plain == ["daemon-reload"],
        _ => false,
    }
}

/// What `command` is certain to work on; `None`: nothing to say.
pub(crate) fn work_of(command: &str) -> Option<Work> {
    let mut work = Work::default();
    // the rest of this list runs only if something not known to work does
    let mut blocked = false;
    for c in commands(command)? {
        if c.starts {
            blocked = false;
        }
        let words: Vec<&str> = c.words.iter().map(|w| w.text.as_str()).collect();
        let read = program(&words);
        // what follows may never run
        if let Some(("exit" | "return", _)) = read {
            break;
        }
        let mut works = false;
        if let Some((name, args)) = read.filter(|_| !c.words.iter().any(|w| w.unsure)) {
            let units = match name {
                "systemctl" => systemctl(&args).unwrap_or_default(),
                "service" => match args[..] {
                    [unit, "start" | "stop" | "restart"] if unit_ok(unit) => vec![unit.to_string()],
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            let package = packages(name, &args);
            works = package || !units.is_empty() || steady(name, &args);
            if !blocked {
                work.units.extend(units);
                work.package |= package;
            }
        }
        blocked |= c.and_next && !works;
    }
    while work.units.len() > kora::jobs::MAX_UNITS {
        work.units.pop_last();
    }
    (work.package || !work.units.is_empty()).then_some(work)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(command: &str) -> Vec<String> {
        work_of(command).map_or_else(Vec::new, |w| w.units.into_iter().collect())
    }

    fn package(command: &str) -> bool {
        work_of(command).is_some_and(|w| w.package)
    }

    #[test]
    fn unit_verbs_of_every_simple_command_count() {
        for c in [
            "systemctl restart alpha",
            "sudo systemctl restart alpha",
            "sudo -n /usr/bin/systemctl --no-block try-restart alpha",
            "systemctl reload-or-restart alpha 2>&1 | tail -n 5",
            "systemctl enable --now alpha",
            "systemctl --now disable alpha",
            "service alpha restart > /dev/null",
            "cd /tmp && systemctl stop alpha; echo done",
            "systemctl start alpha # then look",
            "systemctl restart \\\n  alpha",
            "echo $HOME\nsystemctl restart alpha",
            "systemctl is-active alpha || true; systemctl restart alpha",
            "cd /x && systemctl restart alpha",
            "sudo rw && systemctl restart alpha",
            "systemctl daemon-reload &&\n systemctl restart alpha",
            "grep -q k f && echo yes\nsystemctl restart alpha",
        ] {
            assert_eq!(units(c), ["alpha"], "{c}");
        }
        assert_eq!(
            units("systemctl stop a b.service && systemctl start c; service d start"),
            ["a", "b.service", "c", "d"]
        );
        assert!(package("apt-get update && apt-get install -y x"));
        // the install runs; the restart behind the pipe may not
        let piped = "apt-get install -y x | grep -q new && systemctl restart alpha";
        assert!(package(piped) && units(piped).is_empty());
        let both = work_of("apt-get update; apt-get -y install x && systemctl restart x").unwrap();
        assert!(both.package);
        assert_eq!(both.units.len(), 1);
    }

    #[test]
    fn package_managers_changing_things_count() {
        for c in [
            "apt install -y thing",
            "sudo DEBIAN_FRONTEND=noninteractive apt-get -yq -o Dpkg::Options::=--force-confold upgrade",
            "apt-get remove thing",
            "dnf -y update",
            "apk add --no-cache thing",
            "apk upgrade",
            "pacman -S --noconfirm thing",
            "pacman -Syu",
            "pacman -Rns thing",
            "nixos-rebuild switch",
            "sudo nixos-rebuild test --flake /etc/nixos#box",
        ] {
            assert!(package(c), "{c}");
        }
    }

    #[test]
    fn what_is_not_certain_says_nothing() {
        for c in [
            "uptime",
            "systemctl status alpha",
            "systemctl enable alpha",
            "systemctl --user restart alpha",
            "systemctl -H box restart alpha",
            "systemctl restart $SVC",
            "systemctl restart \"${SVC}\"",
            "systemctl restart 'al*' al*",
            "systemctl restart $(cat list)",
            "systemctl restart `cat list`",
            "cat <<EOF\nsystemctl restart alpha\nEOF",
            "ssh box systemctl restart alpha",
            "ssh box 'cd /; systemctl restart alpha'",
            "docker exec box systemctl restart alpha",
            "nsenter -t 1 systemctl restart alpha",
            "sh -c 'systemctl restart alpha'",
            "echo systemctl restart alpha",
            "echo 'x; systemctl restart alpha'",
            "if false; then systemctl restart alpha; fi",
            "(systemctl restart alpha)",
            "true || systemctl restart alpha",
            "true; >f && systemctl restart alpha",
            "true ||\n systemctl restart alpha",
            "true || # so\n\n systemctl restart alpha",
            "grep -q k f && systemctl restart alpha",
            "grep -q k f &&\n systemctl restart alpha",
            "systemctl is-active alpha && systemctl restart alpha",
            "test -e f && cd /x && systemctl restart alpha",
            "exit 0; systemctl restart alpha",
            "systemctl restart 'unterminated",
            "apt-get -s upgrade",
            "apt-get --root /mnt install x",
            "apt-get update",
            "apt list --installed",
            "pacman -Ss thing",
            "pacman -Sy",
            "nixos-rebuild build",
            "nixos-rebuild switch --target-host box",
            "service alpha status",
        ] {
            assert_eq!(work_of(c), None, "{c}");
        }
    }
}
