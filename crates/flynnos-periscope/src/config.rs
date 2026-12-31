//! The service's config file and the token files.
//!
//! ```toml
//! interval_s = 60                                   # 30..=3600
//! state_dir = "/var/lib/flynnos-periscope"          # absolute
//! [[tokens]]                                        # one read-only token per GitHub owner
//! owner = "example-org"
//! token_file = "/etc/flynnos/secrets/github-example-org"  # absolute; mode 0600 or 0400, ours
//! [[tokens]]
//! owner = "example-user"
//! token_file = "/etc/flynnos/secrets/github-example-user"
//! [repos]
//! "example-org/app" = "core"                        # owner/name = team; 1..=20
//! "example-user/tool" = "lab"
//! [ledger]                                          # optional: write into the ledger
//! door = ["/usr/bin/ssh", "-F", "/var/lib/flynnos-periscope/door/config", "flynnos-periscope-door"]
//! events_ticket = "FT-1"                            # optional: one comment per meaningful event
//! sched_parent = "FT-2"                             # optional: the epic a bad scheduled job's ticket goes under
//! deploy_state = "/usr/local/share/flynnos/arcade-build"  # optional: say "live on ARCADE"
//! [webhook]                                         # optional: GitHub webhooks hurry the poll
//! listen = "127.0.0.1:8790"                         # loopback only; Caddy proxies one path here
//! secret_file = "/etc/flynnos/secrets/github-webhook"  # absolute; mode 0600 or 0400, ours
//! min_gap_s = 30                                    # optional; 10..=interval_s
//! ```
//!
//! A fine-grained GitHub token covers one owner, so each `[[tokens]]` entry
//! names the owner (user or organisation, compared case-blind) whose
//! repositories it reads. A top-level `token_file` is the default token: it
//! reads every repository whose owner has no entry of its own (a config with
//! only `token_file` is the older one-token form and still works). Every
//! repository must end up with exactly one token, and every token must be
//! used by at least one repository.
//!
//! Unknown keys are errors. The config names the token files only; each
//! token is read by [`read_token`] and lives in a [`Secret`] that never
//! prints.

use crate::RepoCfg;
pub use crate::{owner_of, valid_owner, valid_repo, valid_team};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

pub const INTERVAL_MIN: u64 = 30;
pub const INTERVAL_MAX: u64 = 3600;
pub const MAX_REPOS: usize = 20;
/// The token file is one line; anything larger is not a token.
pub const MAX_TOKEN_FILE: u64 = 4096;
/// GitHub allows 5000 authenticated requests an hour per user account, and
/// every token that account made (fine-grained ones for an organisation too)
/// draws on that one pool. So the cap is for all tokens together; stay well
/// inside it.
pub const MAX_REQUESTS_PER_HOUR: u64 = 4000;

/// The most job lists one poll reads, whatever the headroom.
pub const MAX_JOB_READS: usize = 10;
/// The most check-run and review lists one poll reads, whatever the headroom.
pub const MAX_DETAIL_READS: usize = 10;

/// The lists one poll reads per repository: open and closed pull requests,
/// main's push runs, all recent runs, releases, and (FT-1357) main's
/// scheduled runs.
pub const LISTS_PER_POLL: u64 = 6;

/// Requests an hour for `repos` repositories polled every `interval_s`
/// seconds: [`LISTS_PER_POLL`] lists per repository per poll, rounded up.
pub fn requests_per_hour(repos: usize, interval_s: u64) -> u64 {
    (repos as u64 * LISTS_PER_POLL * 3600).div_ceil(interval_s.max(1))
}

/// Which token a repository is read with.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TokenId {
    /// A `[[tokens]]` entry; the owner in lower case.
    Owner(String),
    /// The top-level `token_file`.
    Default,
}

impl TokenId {
    /// For log lines and errors: `owner example-org` or `the default token`.
    /// Never the token.
    pub fn label(&self) -> String {
        match self {
            TokenId::Owner(o) => format!("owner {o}"),
            TokenId::Default => "the default token".into(),
        }
    }
}

/// One `[[tokens]]` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerToken {
    /// As written in the config.
    pub owner: String,
    pub token_file: PathBuf,
}

/// `[ledger]`: how PERISCOPE reaches the ledger. The door is a program and
/// its arguments (no shell), normally `ssh` to this machine's own sshd with
/// a key whose forced command is `flynnos-mcp --agent periscope`: no new
/// listener (RL-57), and every write is stamped `periscope`.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerCfg {
    pub door: Vec<String>,
    /// Where each meaningful event is also commented, if anywhere.
    pub events_ticket: Option<String>,
    /// The ticket (an epic) a new scheduled-job ticket goes under, if any
    /// (`sched_parent`, a ticket id like "FT-12").
    pub sched_parent: Option<String>,
    /// The file `scripts/arcade-update.sh` writes (`<sha> <epoch>`) when it
    /// deploys: with it, a merged ticket whose merge the deployed build
    /// holds is commented "live on ARCADE". None: that step is off.
    pub deploy_state: Option<PathBuf>,
}

/// The most arguments a door command may have.
pub const MAX_DOOR_ARGS: usize = 16;

/// The shortest webhook secret accepted (GitHub signs with whatever it is
/// given; a short one could be guessed).
pub const WEBHOOK_SECRET_MIN: usize = 20;
/// `[webhook] min_gap_s`: the default and the smallest allowed.
pub const MIN_GAP_DEFAULT: u64 = 30;
pub const MIN_GAP_MIN: u64 = 10;

/// `[webhook]`: the GitHub webhook intake (see [`crate::webhook`]). A signed
/// delivery only brings the next poll forward, never closer than
/// `min_gap_s` after the last poll of the same token; the poll stays the
/// only source of facts.
#[derive(Clone, Debug, PartialEq)]
pub struct WebhookCfg {
    /// A loopback address and port; Caddy proxies one exact path to it.
    pub listen: std::net::SocketAddr,
    /// The shared secret GitHub signs each delivery with.
    pub secret_file: PathBuf,
    pub min_gap_s: u64,
}

fn parse_webhook(v: Option<toml::Value>, interval_s: u64) -> Result<Option<WebhookCfg>, String> {
    let mut t = match v {
        None => return Ok(None),
        Some(toml::Value::Table(t)) => t,
        Some(_) => return Err("`[webhook]` must be a table".into()),
    };
    let listen = match t.remove("listen") {
        Some(toml::Value::String(s)) => match s.parse::<std::net::SocketAddr>() {
            Ok(a) if a.ip().is_loopback() && a.port() != 0 => a,
            _ => {
                return Err(
                    "webhook: `listen` must be a loopback address and port, like \
                     \"127.0.0.1:8790\" (no listener beyond loopback; Caddy is the door)"
                        .into(),
                );
            }
        },
        Some(_) => return Err("webhook: `listen` must be a string".into()),
        None => return Err("webhook: `listen` is required".into()),
    };
    let secret_file = required(
        abs_path(&mut t, "secret_file").map_err(|e| format!("webhook: {e}"))?,
        "secret_file",
    )
    .map_err(|e| format!("webhook: {e}"))?;
    let min_gap_s = match t.remove("min_gap_s") {
        None => MIN_GAP_DEFAULT.min(interval_s),
        Some(toml::Value::Integer(n)) if (MIN_GAP_MIN as i64..=interval_s as i64).contains(&n) => {
            n as u64
        }
        Some(_) => {
            return Err(format!(
                "webhook: `min_gap_s` must be a whole number from {MIN_GAP_MIN} to \
                 `interval_s` ({interval_s})"
            ));
        }
    };
    if let Some(k) = t.keys().next() {
        return Err(format!("webhook: unknown key `{}`", crate::clean(k)));
    }
    Ok(Some(WebhookCfg {
        listen,
        secret_file,
        min_gap_s,
    }))
}

fn parse_ledger(v: Option<toml::Value>) -> Result<Option<LedgerCfg>, String> {
    let mut t = match v {
        None => return Ok(None),
        Some(toml::Value::Table(t)) => t,
        Some(_) => return Err("`[ledger]` must be a table".into()),
    };
    let door: Vec<String> = match t.remove("door") {
        Some(toml::Value::Array(a)) => a
            .into_iter()
            .map(|x| match x {
                toml::Value::String(s) if !s.is_empty() && !s.contains('\0') => Ok(s),
                _ => Err("ledger: `door` must be a list of non-empty strings".to_string()),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("ledger: `door` must be a list of strings".into()),
        None => return Err("ledger: `door` is required".into()),
    };
    if door.is_empty() || door.len() > MAX_DOOR_ARGS {
        return Err(format!(
            "ledger: `door` must have 1 to {MAX_DOOR_ARGS} parts"
        ));
    }
    if !Path::new(&door[0]).is_absolute() {
        return Err("ledger: the door's program must be an absolute path".into());
    }
    let events_ticket = match t.remove("events_ticket") {
        None => None,
        Some(toml::Value::String(s)) if crate::ledger::valid_ticket(&s) => Some(s),
        Some(_) => return Err("ledger: `events_ticket` must be a ticket id like \"FT-12\"".into()),
    };
    let sched_parent = match t.remove("sched_parent") {
        None => None,
        Some(toml::Value::String(s)) if crate::ledger::valid_ticket(&s) => Some(s),
        Some(_) => return Err("ledger: `sched_parent` must be a ticket id like \"FT-12\"".into()),
    };
    let deploy_state = match t.remove("deploy_state") {
        None => None,
        Some(toml::Value::String(s)) if Path::new(&s).is_absolute() && !s.contains('\0') => {
            Some(PathBuf::from(s))
        }
        Some(_) => return Err("ledger: `deploy_state` must be an absolute path".into()),
    };
    if let Some(k) = t.keys().next() {
        return Err(format!("ledger: unknown key `{}`", crate::clean(k)));
    }
    Ok(Some(LedgerCfg {
        door,
        events_ticket,
        sched_parent,
        deploy_state,
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub interval_s: u64,
    pub state_dir: PathBuf,
    /// The default token (top-level `token_file`), for every repository whose
    /// owner has no `[[tokens]]` entry.
    pub token_file: Option<PathBuf>,
    pub tokens: Vec<OwnerToken>,
    pub repos: Vec<RepoCfg>,
    /// `[ledger]`, when PERISCOPE writes links and comments.
    pub ledger: Option<LedgerCfg>,
    /// `[webhook]`, when GitHub's signed deliveries hurry the poll.
    pub webhook: Option<WebhookCfg>,
}

fn abs_path(t: &mut toml::Table, key: &str) -> Result<Option<PathBuf>, String> {
    match t.remove(key) {
        Some(toml::Value::String(s)) if Path::new(&s).is_absolute() => Ok(Some(PathBuf::from(s))),
        Some(_) => Err(format!("`{key}` must be an absolute path")),
        None => Ok(None),
    }
}

fn required(p: Option<PathBuf>, key: &str) -> Result<PathBuf, String> {
    p.ok_or_else(|| format!("`{key}` is required"))
}

fn parse_tokens(v: Option<toml::Value>) -> Result<Vec<OwnerToken>, String> {
    let shape = || "`[[tokens]]` must be tables of `owner` and `token_file`".to_string();
    let list = match v {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a,
        Some(_) => return Err(shape()),
    };
    let mut out: Vec<OwnerToken> = Vec::new();
    for (i, item) in list.into_iter().enumerate() {
        let n = i + 1;
        let toml::Value::Table(mut t) = item else {
            return Err(shape());
        };
        let owner = match t.remove("owner") {
            Some(toml::Value::String(o)) if valid_owner(&o) => o,
            // the value is never echoed: a token pasted here must not reach a log
            Some(toml::Value::String(_)) => {
                return Err(format!(
                    "tokens: entry {n}: `owner` is not a GitHub owner (letters, digits and inner \
                     hyphens; up to 39)"
                ));
            }
            Some(_) => return Err(shape()),
            None => return Err(format!("tokens: entry {n} needs `owner`")),
        };
        let token_file = abs_path(&mut t, "token_file")
            .map_err(|e| format!("tokens: owner {owner}: {e}"))?
            .ok_or_else(|| format!("tokens: owner {owner}: `token_file` is required"))?;
        if let Some(k) = t.keys().next() {
            return Err(format!(
                "tokens: owner {owner}: unknown key `{}`",
                crate::clean(k)
            ));
        }
        if out.iter().any(|o| o.owner.eq_ignore_ascii_case(&owner)) {
            return Err(format!("tokens: owner {owner} is listed twice"));
        }
        out.push(OwnerToken { owner, token_file });
    }
    Ok(out)
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let mut t: toml::Table =
            toml::from_str(src).map_err(|e| format!("config is not valid TOML: {e}"))?;
        let interval_s = match t.remove("interval_s") {
            None => 60,
            Some(toml::Value::Integer(n))
                if (INTERVAL_MIN as i64..=INTERVAL_MAX as i64).contains(&n) =>
            {
                n as u64
            }
            Some(_) => {
                return Err(format!(
                    "`interval_s` must be a whole number from {INTERVAL_MIN} to {INTERVAL_MAX}"
                ));
            }
        };
        let state_dir = required(abs_path(&mut t, "state_dir")?, "state_dir")?;
        let token_file = abs_path(&mut t, "token_file")?;
        let tokens = parse_tokens(t.remove("tokens"))?;
        let ledger = parse_ledger(t.remove("ledger"))?;
        let webhook = parse_webhook(t.remove("webhook"), interval_s)?;
        let repos = match t.remove("repos") {
            Some(toml::Value::Table(r)) => r,
            Some(_) => return Err("`[repos]` must be a table of \"owner/name\" = \"team\"".into()),
            None => return Err("`[repos]` is required".into()),
        };
        if repos.is_empty() || repos.len() > MAX_REPOS {
            return Err(format!("`[repos]` must list 1 to {MAX_REPOS} repositories"));
        }
        let mut out: Vec<RepoCfg> = Vec::new();
        for (repo, team) in repos {
            if !valid_repo(&repo) {
                return Err(format!(
                    "repos: {:?} is not an owner/name repository",
                    crate::clean(&repo)
                ));
            }
            if out.iter().any(|c| c.repo.eq_ignore_ascii_case(&repo)) {
                return Err(format!("repos: {repo} is listed twice"));
            }
            match team {
                toml::Value::String(team) if valid_team(&team) => {
                    out.push(RepoCfg::new(&repo, &team));
                }
                _ => {
                    return Err(format!(
                        "repos: the team of {repo} must be a name (letters, digits, . _ -; up to 32)"
                    ));
                }
            }
        }
        if let Some(k) = t.keys().next() {
            return Err(format!("unknown key `{}`", crate::clean(k)));
        }
        let cfg = Config {
            interval_s,
            state_dir,
            token_file,
            tokens,
            repos: out,
            ledger,
            webhook,
        };
        cfg.check_tokens()?;
        cfg.check_rate()?;
        Ok(cfg)
    }

    /// The token `repo` is read with: its owner's `[[tokens]]` entry
    /// (case-blind), else the default `token_file`, else none.
    pub fn token_id(&self, repo: &str) -> Option<TokenId> {
        let owner = owner_of(repo);
        if self
            .tokens
            .iter()
            .any(|o| o.owner.eq_ignore_ascii_case(owner))
        {
            Some(TokenId::Owner(owner.to_ascii_lowercase()))
        } else {
            self.token_file.as_ref().map(|_| TokenId::Default)
        }
    }

    /// Every token and its file, owners first (in config order), then the
    /// default.
    pub fn token_files(&self) -> Vec<(TokenId, &Path)> {
        let mut v: Vec<(TokenId, &Path)> = self
            .tokens
            .iter()
            .map(|o| {
                (
                    TokenId::Owner(o.owner.to_ascii_lowercase()),
                    o.token_file.as_path(),
                )
            })
            .collect();
        if let Some(f) = &self.token_file {
            v.push((TokenId::Default, f.as_path()));
        }
        v
    }

    /// The file of one token.
    pub fn token_path(&self, id: &TokenId) -> Option<&Path> {
        self.token_files()
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, p)| p)
    }

    /// How many repositories each token reads.
    pub fn repos_per_token(&self) -> BTreeMap<TokenId, usize> {
        let mut m = BTreeMap::new();
        for r in &self.repos {
            if let Some(id) = self.token_id(&r.repo) {
                *m.entry(id).or_insert(0) += 1;
            }
        }
        m
    }

    /// Every repository has a token and every token reads a repository.
    pub fn check_tokens(&self) -> Result<(), String> {
        for r in &self.repos {
            if self.token_id(&r.repo).is_none() {
                return Err(format!(
                    "repos: {} has no token: add a `[[tokens]]` entry with owner = \"{}\" \
                     (or a top-level `token_file` for every owner without one)",
                    r.repo,
                    owner_of(&r.repo)
                ));
            }
        }
        let used = self.repos_per_token();
        for (id, _) in self.token_files() {
            if !used.contains_key(&id) {
                return Err(match id {
                    TokenId::Owner(o) => {
                        format!("tokens: owner {o} has no repository in `[repos]`")
                    }
                    TokenId::Default => "`token_file` reads no repository (every owner in \
                                         `[repos]` has its own `[[tokens]]` entry); remove it"
                        .into(),
                });
            }
        }
        Ok(())
    }

    /// The rate cap, for all tokens together (they may share one account's
    /// pool): every repository x 6 lists x polls an hour must stay within
    /// [`MAX_REQUESTS_PER_HOUR`].
    pub fn check_rate(&self) -> Result<(), String> {
        let n = self.repos.len();
        let rate = requests_per_hour(n, self.poll_spacing_s());
        if rate > MAX_REQUESTS_PER_HOUR {
            let min_interval = (n as u64 * LISTS_PER_POLL * 3600).div_ceil(MAX_REQUESTS_PER_HOUR);
            if let Some(w) = &self.webhook {
                return Err(format!(
                    "{n} repositories polled as often as every {}s (`[webhook] min_gap_s`) is \
                     {rate} requests an hour (6 lists each, all tokens together), over the \
                     limit of {MAX_REQUESTS_PER_HOUR}; use `min_gap_s` of {min_interval} or \
                     more (and `interval_s` at least that), or fewer repositories",
                    w.min_gap_s
                ));
            }
            return Err(format!(
                "{n} repositories every {}s is {rate} requests an hour (6 lists each, all \
                 tokens together), over the limit of {MAX_REQUESTS_PER_HOUR}; use `interval_s` \
                 of {min_interval} or more, or fewer repositories",
                self.interval_s
            ));
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read the config file ({:?})", e.kind()))?;
        Config::parse(&text)
    }

    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    pub fn events_file(&self) -> PathBuf {
        self.state_dir.join("events.jsonl")
    }

    /// The ledger outbox: writes still to send, and the keys done.
    pub fn outbox_file(&self) -> PathBuf {
        self.state_dir.join("outbox.json")
    }

    /// The closest two polls of one token can be: `interval_s`, or with
    /// `[webhook]` its `min_gap_s` (a delivery can bring a poll that far
    /// forward). The rate cap and the job budget count with this, so
    /// webhooks never push a config past the cap.
    pub fn poll_spacing_s(&self) -> u64 {
        self.webhook
            .as_ref()
            .map_or(self.interval_s, |w| w.min_gap_s.min(self.interval_s))
    }

    /// Job lists a poll of `polled` repositories may read: its share
    /// (rounded down) of [`Config::job_budget`]. Each token's repositories
    /// are polled on their own schedule, so each poll takes only the share
    /// of the repositories it reads: in one interval the shares add up to
    /// at most the whole budget, however the schedules drift.
    pub fn job_budget_for(&self, polled: usize) -> usize {
        let n = self.repos.len().max(1);
        self.job_budget().saturating_mul(polled.min(n)) / n
    }

    /// Job lists all repositories together may read per interval: what the
    /// rate cap leaves after the six lists per repository, at most
    /// [`MAX_JOB_READS`]. So adding jobs never makes a config the cap
    /// accepted send more than the cap.
    pub fn job_budget(&self) -> usize {
        self.spare_per_poll().min(MAX_JOB_READS)
    }

    /// Check-run and review lists all repositories together may read per
    /// interval: what is left after the six lists and the job lists, at most
    /// [`MAX_DETAIL_READS`].
    pub fn detail_budget(&self) -> usize {
        (self.spare_per_poll() - self.job_budget()).min(MAX_DETAIL_READS)
    }

    /// Like [`Config::job_budget_for`], of [`Config::detail_budget`].
    pub fn detail_budget_for(&self, polled: usize) -> usize {
        let n = self.repos.len().max(1);
        self.detail_budget().saturating_mul(polled.min(n)) / n
    }

    /// Requests per interval that the rate cap leaves after the six lists.
    fn spare_per_poll(&self) -> usize {
        let spacing = self.poll_spacing_s();
        let used = requests_per_hour(self.repos.len(), spacing);
        let spare_per_hour = MAX_REQUESTS_PER_HOUR.saturating_sub(used);
        usize::try_from(spare_per_hour * spacing / 3600).unwrap_or(usize::MAX)
    }
}

/// A string that never prints: the token. No `Display`; `Debug` is a fixed
/// placeholder.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    /// The only way to read it: where it is handed to the network.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<hidden>)")
    }
}

/// Whether a file of this `mode` and owner `uid` may hold the token for the
/// user `me`: nobody else may read or write it (0600 or 0400), and it is
/// ours.
pub fn token_file_ok(mode: u32, uid: u32, me: u32) -> Result<(), String> {
    private_file_ok(mode, uid, me, "token file")
}

/// [`token_file_ok`] for any private file; `what` names it in the error
/// ("token file", "webhook secret file").
pub fn private_file_ok(mode: u32, uid: u32, me: u32, what: &str) -> Result<(), String> {
    if mode & 0o177 != 0 {
        return Err(format!(
            "the {what} must be mode 0600 or 0400 (it is {:04o})",
            mode & 0o7777
        ));
    }
    if uid != me {
        return Err(format!(
            "the {what} must belong to the user running the service"
        ));
    }
    Ok(())
}

/// The token text checked: one line of visible ASCII, no spaces (so it can
/// never break a header). The error never quotes it.
pub fn token_from_text(text: &str) -> Result<Secret, String> {
    secret_from_text(text, "token file")
}

fn secret_from_text(text: &str, what: &str) -> Result<Secret, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(format!("the {what} is empty"));
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!("the {what} holds more than one token-shaped line"));
    }
    Ok(Secret::new(t))
}

/// Open `path` for reading without following a symlink at the last
/// component (and without blocking on a FIFO). The caller checks the opened
/// file's own metadata, so nothing can change between the check and the read.
pub fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

/// Read at most `max` bytes from `file`; `None` when it holds more.
pub fn read_limited(file: std::fs::File, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut buf = Vec::new();
    file.take(max + 1).read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= max).then_some(buf))
}

/// Read the token file: one open (no symlink), then the owner, mode, type
/// and size are checked on that open file, then it is read through a limit.
pub fn read_token(path: &Path) -> Result<Secret, String> {
    read_private(path, "token file")
}

/// Read the webhook secret file the same way as a token file (one word,
/// mode 0600 or 0400, ours, no symlink), and at least
/// [`WEBHOOK_SECRET_MIN`] characters long. The error never quotes it.
pub fn read_webhook_secret(path: &Path) -> Result<Secret, String> {
    let s = read_private(path, "webhook secret file")?;
    if s.expose().len() < WEBHOOK_SECRET_MIN {
        return Err(format!(
            "the webhook secret file must hold at least {WEBHOOK_SECRET_MIN} characters \
             (make one with `openssl rand -hex 32`)"
        ));
    }
    Ok(s)
}

fn read_private(path: &Path, what: &str) -> Result<Secret, String> {
    use std::os::unix::fs::MetadataExt;
    let file =
        open_nofollow(path).map_err(|e| format!("cannot read the {what} ({:?})", e.kind()))?;
    let m = file
        .metadata()
        .map_err(|e| format!("cannot read the {what} ({:?})", e.kind()))?;
    if !m.is_file() {
        return Err(format!("the {what} is not a regular file"));
    }
    if m.len() > MAX_TOKEN_FILE {
        return Err(format!("the {what} is too large"));
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    private_file_ok(m.mode(), m.uid(), me, what)?;
    let bytes = read_limited(file, MAX_TOKEN_FILE)
        .map_err(|e| format!("cannot read the {what} ({:?})", e.kind()))?
        .ok_or_else(|| format!("the {what} is too large"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("the {what} is not text"))?;
    secret_from_text(&text, what)
}

/// The tokens in use, each under its [`TokenId`], and which ids the config
/// declares (so routing follows [`Config::token_id`]: an owner with its own
/// entry never falls back to the default). `Debug` names the ids, never a
/// token.
#[derive(Clone, Default)]
pub struct Tokens {
    declared: BTreeSet<TokenId>,
    held: BTreeMap<TokenId, Secret>,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.held.keys().map(TokenId::label))
            .finish()
    }
}

impl Tokens {
    /// No token held yet; `declared` are the config's ids
    /// ([`Config::token_files`]).
    pub fn new(declared: impl IntoIterator<Item = TokenId>) -> Tokens {
        Tokens {
            declared: declared.into_iter().collect(),
            held: BTreeMap::new(),
        }
    }

    /// Add or replace one token.
    pub fn set(&mut self, id: TokenId, secret: Secret) {
        self.held.insert(id, secret);
    }

    pub fn ids(&self) -> impl Iterator<Item = &TokenId> {
        self.held.keys()
    }

    /// The token for a request path `/repos/{owner}/…`: the owner's own
    /// (case-blind) when the config declares one, else the default when it
    /// declares that; then only if that exact token is held. `None` means
    /// the request is not sent.
    pub fn for_path(&self, path: &str) -> Option<(&TokenId, &Secret)> {
        let owner = path.strip_prefix("/repos/")?.split('/').next()?;
        if owner.is_empty() {
            return None;
        }
        let own = TokenId::Owner(owner.to_ascii_lowercase());
        let id = if self.declared.contains(&own) {
            own
        } else if self.declared.contains(&TokenId::Default) {
            TokenId::Default
        } else {
            return None;
        };
        self.held.get_key_value(&id)
    }
}

/// Read every token file of `cfg` with [`read_token`]. An error names the
/// token's owner (or the default token), never the token.
pub fn read_tokens(cfg: &Config) -> Result<Tokens, String> {
    let mut t = Tokens::new(cfg.token_files().into_iter().map(|(id, _)| id));
    for (id, path) in cfg.token_files() {
        let s = read_token(path).map_err(|e| format!("{}: {e}", id.label()))?;
        t.set(id, s);
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
interval_s = 120
state_dir = "/var/lib/flynnos-periscope"
token_file = "/etc/flynnos/secrets/github-readonly"
[repos]
"example-org/app" = "core"
"example-org/lab.site" = "lab"
"#;

    #[test]
    fn a_good_config_parses() {
        let c = Config::parse(OK).unwrap();
        assert_eq!(c.interval_s, 120);
        assert_eq!(c.state_dir, PathBuf::from("/var/lib/flynnos-periscope"));
        assert_eq!(
            c.repos,
            vec![
                RepoCfg::new("example-org/app", "core"),
                RepoCfg::new("example-org/lab.site", "lab"),
            ]
        );
        assert_eq!(
            c.state_file(),
            PathBuf::from("/var/lib/flynnos-periscope/state.json")
        );
        // interval_s defaults to 60
        let d = Config::parse(&OK.replace("interval_s = 120\n", "")).unwrap();
        assert_eq!(d.interval_s, 60);
    }

    #[test]
    fn bad_configs_are_refused() {
        let bad = [
            OK.replace("120", "29"),
            OK.replace("120", "3601"),
            OK.replace("120", "\"60\""),
            OK.replace("\"/var/lib/flynnos-periscope\"", "\"var/periscope\""),
            OK.replace("\"/etc/flynnos/secrets/github-readonly\"", "\"token\""),
            OK.replace("token_file", "token"),
            OK.replace("interval_s = 120", "interval_s = 120\nextra = 1"),
            OK.replace("\"example-org/app\"", "\"no-slash\""),
            OK.replace("\"example-org/app\"", "\"-bad/app\""),
            OK.replace("\"example-org/app\"", "\"a/b/c\""),
            OK.replace("\"example-org/app\"", "\"example-org/..\""),
            OK.replace("\"example-org/app\"", "\"example-org/a..b\""),
            OK.replace("\"example-org/app\"", "\"example-org/..a\""),
            OK.replace("\"core\"", "\"has space\""),
            OK.replace("\"core\"", "3"),
            OK.replace("\"example-org/lab.site\"", "\"Example-Org/App\""),
            "state_dir = \"/x\"\ntoken_file = \"/y\"\n[repos]\n".to_string(),
            "state_dir = \"/x\"\ntoken_file = \"/y\"\n".to_string(),
            "not toml [".to_string(),
        ];
        for b in &bad {
            assert!(Config::parse(b).is_err(), "accepted: {b}");
        }
        let many: String = (0..21).map(|i| format!("\"o/r{i}\" = \"t\"\n")).collect();
        let text = format!("state_dir = \"/x\"\ntoken_file = \"/y\"\n[repos]\n{many}");
        assert!(Config::parse(&text).is_err());
    }

    #[test]
    fn too_many_requests_an_hour_is_refused_with_a_clear_message() {
        // 20 repos x 6 lists x 60 polls an hour = 7200: over the limit
        let many: String = (0..20).map(|i| format!("\"o/r{i}\" = \"t\"\n")).collect();
        let head = "state_dir = \"/x\"\ntoken_file = \"/y\"\n";
        let at = |interval: u64| format!("interval_s = {interval}\n{head}[repos]\n{many}");
        let e = Config::parse(&at(60)).unwrap_err();
        assert!(e.contains("7200 requests an hour"), "{e}");
        assert!(e.contains("`interval_s` of 108 or more"), "{e}");
        // exactly at the limit is fine: 20 x 6 x 3600 / 108 = 4000
        assert!(Config::parse(&at(108)).is_ok());
        assert!(Config::parse(&at(107)).is_err());
        assert_eq!(requests_per_hour(1, 30), 720);
        assert_eq!(requests_per_hour(2, 60), 720);
    }

    const TWO: &str = r#"
interval_s = 60
state_dir = "/var/lib/flynnos-periscope"
[[tokens]]
owner = "example-org"
token_file = "/etc/flynnos/secrets/github-example-org"
[[tokens]]
owner = "Example-User"
token_file = "/etc/flynnos/secrets/github-example-user"
[repos]
"example-org/app" = "core"
"Example-Org/site" = "core"
"example-user/tool" = "lab"
"#;

    #[test]
    fn one_token_per_owner_parses_and_routes_case_blind() {
        let c = Config::parse(TWO).unwrap();
        assert_eq!(c.token_file, None);
        assert_eq!(c.tokens.len(), 2);
        let org = TokenId::Owner("example-org".into());
        let user = TokenId::Owner("example-user".into());
        assert_eq!(c.token_id("example-org/app"), Some(org.clone()));
        assert_eq!(c.token_id("Example-Org/site"), Some(org.clone()));
        assert_eq!(c.token_id("example-user/tool"), Some(user.clone()));
        assert_eq!(c.token_id("someone-else/x"), None);
        assert_eq!(
            c.repos_per_token(),
            BTreeMap::from([(org.clone(), 2), (user.clone(), 1)])
        );
        assert_eq!(
            c.token_path(&user),
            Some(Path::new("/etc/flynnos/secrets/github-example-user"))
        );
        assert_eq!(c.token_path(&TokenId::Default), None);
    }

    #[test]
    fn the_single_token_file_is_the_default_for_owners_without_one() {
        // the older one-token form: every repository reads with it
        let c = Config::parse(OK).unwrap();
        assert_eq!(
            c.token_file,
            Some(PathBuf::from("/etc/flynnos/secrets/github-readonly"))
        );
        assert!(c.tokens.is_empty());
        assert_eq!(c.token_id("example-org/app"), Some(TokenId::Default));
        assert_eq!(c.token_files().len(), 1);
        // mixed: one owner has its own, the rest fall back to the default
        let mixed = TWO.replace(
            "[[tokens]]\nowner = \"Example-User\"\ntoken_file = \"/etc/flynnos/secrets/github-example-user\"\n",
            "",
        );
        let mixed = mixed.replace(
            "state_dir = \"/var/lib/flynnos-periscope\"\n",
            "state_dir = \"/var/lib/flynnos-periscope\"\ntoken_file = \"/etc/flynnos/secrets/github-default\"\n",
        );
        let c = Config::parse(&mixed).unwrap();
        assert_eq!(
            c.token_id("example-org/app"),
            Some(TokenId::Owner("example-org".into()))
        );
        assert_eq!(c.token_id("example-user/tool"), Some(TokenId::Default));
        assert_eq!(
            c.token_files()
                .into_iter()
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            vec![TokenId::Owner("example-org".into()), TokenId::Default]
        );
    }

    #[test]
    fn bad_token_tables_are_refused_with_the_reason() {
        let refuse = |src: &str, want: &str| {
            let e = Config::parse(src).unwrap_err();
            assert!(e.contains(want), "{want:?} not in {e:?}");
        };
        // the same owner twice, in any case
        refuse(
            &TWO.replace("owner = \"Example-User\"", "owner = \"EXAMPLE-ORG\""),
            "owner EXAMPLE-ORG is listed twice",
        );
        // a repository whose owner has no token, and no default: names the repo
        let no_user = TWO.replace(
            "[[tokens]]\nowner = \"Example-User\"\ntoken_file = \"/etc/flynnos/secrets/github-example-user\"\n",
            "",
        );
        let e = Config::parse(&no_user).unwrap_err();
        assert!(e.contains("example-user/tool has no token"), "{e}");
        assert!(
            !e.contains("/etc/flynnos"),
            "names the repo, not a file: {e}"
        );
        // an owner that is not a GitHub login
        for bad in ["-x", "x-", "a b", "a/b", "", &"o".repeat(40)] {
            refuse(
                &TWO.replace("owner = \"Example-User\"", &format!("owner = {bad:?}")),
                "is not a GitHub owner",
            );
        }
        // an owner with no repository (a typo would otherwise go unnoticed)
        refuse(
            &TWO.replace("owner = \"Example-User\"", "owner = \"example-usr\""),
            "example-user/tool has no token",
        );
        let extra = TWO.replace(
            "[repos]",
            "[[tokens]]\nowner = \"example-other\"\ntoken_file = \"/t\"\n[repos]",
        );
        refuse(&extra, "owner example-other has no repository");
        // a default nobody uses
        refuse(
            &TWO.replace(
                "interval_s = 60\n",
                "interval_s = 60\ntoken_file = \"/etc/flynnos/secrets/github-default\"\n",
            ),
            "`token_file` reads no repository",
        );
        // shape: relative path, missing parts, unknown keys, not a table
        refuse(
            &TWO.replace(
                "\"/etc/flynnos/secrets/github-example-org\"",
                "\"relative\"",
            ),
            "owner example-org: `token_file` must be an absolute path",
        );
        refuse(
            &TWO.replace(
                "token_file = \"/etc/flynnos/secrets/github-example-org\"\n",
                "",
            ),
            "owner example-org: `token_file` is required",
        );
        refuse(
            &TWO.replace("owner = \"example-org\"\n", ""),
            "needs `owner`",
        );
        refuse(
            &TWO.replace(
                "owner = \"example-org\"\n",
                "owner = \"example-org\"\ntoken = \"x\"\n",
            ),
            "owner example-org: unknown key `token`",
        );
        refuse(
            &TWO.replace("owner = \"example-org\"", "owner = 7"),
            "must be tables",
        );
        refuse(
            "state_dir = \"/x\"\ntokens = \"/y\"\n[repos]\n\"o/r\" = \"t\"\n",
            "must be tables",
        );
        refuse(
            "state_dir = \"/x\"\ntokens = [\"/y\"]\n[repos]\n\"o/r\" = \"t\"\n",
            "must be tables",
        );
        // no token at all
        refuse(
            "state_dir = \"/x\"\n[repos]\n\"o/r\" = \"t\"\n",
            "o/r has no token",
        );
    }

    #[test]
    fn the_rate_cap_counts_all_tokens_together() {
        // GitHub's limit is per account and every token of it shares the
        // pool: 10 + 10 repositories on two tokens at 60s is 6000 in all
        let mut repos = String::new();
        for i in 0..10 {
            repos.push_str(&format!("\"example-org/r{i}\" = \"t\"\n"));
            repos.push_str(&format!("\"example-user/r{i}\" = \"t\"\n"));
        }
        let tokens = "[[tokens]]\nowner = \"example-org\"\ntoken_file = \"/a\"\n\
                      [[tokens]]\nowner = \"example-user\"\ntoken_file = \"/b\"\n";
        let at = |interval: u64| {
            format!("interval_s = {interval}\nstate_dir = \"/x\"\n{tokens}[repos]\n{repos}")
        };
        let e = Config::parse(&at(60)).unwrap_err();
        assert!(e.starts_with("20 repositories every 60s"), "{e}");
        assert!(e.contains("7200 requests an hour"), "{e}");
        assert!(e.contains("`interval_s` of 108 or more"), "{e}");
        assert!(Config::parse(&at(107)).is_err());
        assert!(Config::parse(&at(108)).is_ok());
    }

    #[test]
    fn tokens_route_by_owner_case_blind_and_never_print() {
        let mut t = Tokens::new([
            TokenId::Owner("example-org".into()),
            TokenId::Owner("example-user".into()),
        ]);
        t.set(
            TokenId::Owner("example-org".into()),
            Secret::new("tok-SYNTHETIC-ORG"),
        );
        t.set(
            TokenId::Owner("example-user".into()),
            Secret::new("tok-SYNTHETIC-USER"),
        );
        let pick = |t: &Tokens, p: &str| {
            t.for_path(p)
                .map(|(i, s)| (i.clone(), s.expose().to_string()))
        };
        assert_eq!(
            pick(&t, "/repos/Example-Org/app/pulls?state=open"),
            Some((
                TokenId::Owner("example-org".into()),
                "tok-SYNTHETIC-ORG".into()
            ))
        );
        assert_eq!(
            pick(&t, "/repos/example-user/tool/releases"),
            Some((
                TokenId::Owner("example-user".into()),
                "tok-SYNTHETIC-USER".into()
            ))
        );
        // an owner with no token and no default: nothing is sent
        assert_eq!(pick(&t, "/repos/example-other/x/releases"), None);
        assert_eq!(pick(&t, "/repos//x"), None);
        assert_eq!(pick(&t, "/user"), None);
        // a default held but not declared by the config is never used
        t.set(TokenId::Default, Secret::new("tok-SYNTHETIC-DEFAULT"));
        assert_eq!(pick(&t, "/repos/example-other/x/releases"), None);
        let d = format!("{t:?}");
        assert!(
            d.contains("owner example-org") && !d.contains("SYNTHETIC"),
            "{d}"
        );
    }

    #[test]
    fn an_owner_with_its_own_entry_never_falls_back_to_the_default() {
        let org = TokenId::Owner("example-org".into());
        let mut t = Tokens::new([org.clone(), TokenId::Default]);
        t.set(TokenId::Default, Secret::new("tok-SYNTHETIC-DEFAULT"));
        // the org's own token is not held: its requests are refused, not
        // sent with the default
        assert!(t.for_path("/repos/example-org/app/pulls").is_none());
        assert!(t.for_path("/repos/Example-Org/app/pulls").is_none());
        // owners without an entry use the default
        assert_eq!(
            t.for_path("/repos/example-user/tool/pulls")
                .map(|(i, _)| i.clone()),
            Some(TokenId::Default)
        );
        t.set(org.clone(), Secret::new("tok-SYNTHETIC-ORG"));
        assert_eq!(
            t.for_path("/repos/example-org/app/pulls")
                .map(|(_, s)| s.expose()),
            Some("tok-SYNTHETIC-ORG")
        );
    }

    #[test]
    fn a_bad_owner_is_reported_by_entry_never_echoed() {
        let src = TWO.replace("owner = \"Example-User\"", "owner = \"ghp_SYNTHETIC/x\"");
        let e = Config::parse(&src).unwrap_err();
        assert!(e.contains("entry 2"), "{e}");
        assert!(!e.contains("SYNTHETIC") && !e.contains("ghp_"), "{e}");
        let e = Config::parse(&TWO.replace("owner = \"example-org\"\n", "")).unwrap_err();
        assert!(e.contains("entry 1 needs `owner`"), "{e}");
    }

    #[test]
    fn every_token_file_is_read_and_an_error_names_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("periscope-toks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "tok-SYNTHETIC-A\n").unwrap();
        std::fs::write(&b, "tok-SYNTHETIC-B\n").unwrap();
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
        let src = format!(
            "state_dir = \"/x\"\n\
             [[tokens]]\nowner = \"example-org\"\ntoken_file = {:?}\n\
             [[tokens]]\nowner = \"example-user\"\ntoken_file = {:?}\n\
             [repos]\n\"example-org/app\" = \"t\"\n\"example-user/tool\" = \"t\"\n",
            a.to_str().unwrap(),
            b.to_str().unwrap()
        );
        let c = Config::parse(&src).unwrap();
        // the second file is too open: the error names its owner, no token
        let e = read_tokens(&c).unwrap_err();
        assert!(e.starts_with("owner example-user: "), "{e}");
        assert!(e.contains("0600") && !e.contains("SYNTHETIC"), "{e}");
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o400)).unwrap();
        let t = read_tokens(&c).unwrap();
        assert_eq!(t.ids().count(), 2);
        assert_eq!(
            t.for_path("/repos/example-user/tool/releases")
                .map(|(_, s)| s.expose()),
            Some("tok-SYNTHETIC-B")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repo_and_team_names() {
        assert!(valid_repo("example/app"));
        assert!(valid_repo("a-b/c_d.e"));
        for r in [
            "", "/", "a/", "/b", "a-/b", "a/b c", "a/b?x=1", "a/b#c", "a/.", "a/..", "a/b..c",
            "a/..b", "a/b..", "../b", "a../b",
        ] {
            assert!(!valid_repo(r), "{r}");
        }
        assert!(valid_team("core"));
        assert!(!valid_team(""));
        assert!(!valid_team(&"x".repeat(33)));
    }

    #[test]
    fn the_token_file_must_be_private_and_ours() {
        assert!(token_file_ok(0o100600, 7, 7).is_ok());
        assert!(token_file_ok(0o100400, 7, 7).is_ok());
        assert!(token_file_ok(0o100644, 7, 7).is_err());
        assert!(token_file_ok(0o100640, 7, 7).is_err());
        assert!(token_file_ok(0o100700, 7, 7).is_err());
        assert!(token_file_ok(0o100600, 8, 7).is_err());
    }

    #[test]
    fn token_text_is_one_word_and_never_quoted() {
        assert_eq!(
            token_from_text("tok-SYNTHETIC\n").unwrap().expose(),
            "tok-SYNTHETIC"
        );
        assert!(token_from_text("  \n").is_err());
        let e = token_from_text("tok-SYNTHETIC\nother").unwrap_err();
        assert!(!e.contains("SYNTHETIC"), "{e}");
        let s = Secret::new("tok-SYNTHETIC");
        assert!(!format!("{s:?}").contains("SYNTHETIC"));
    }

    #[test]
    fn a_real_token_file_is_read_only_when_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("periscope-tok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("token");
        std::fs::write(&f, "tok-SYNTHETIC\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = read_token(&f).unwrap_err();
        assert!(e.contains("0600") && !e.contains("SYNTHETIC"), "{e}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(&f).unwrap().expose(), "tok-SYNTHETIC");
        assert!(read_token(&dir.join("missing")).is_err());
        // a symlink is refused even when it points at a good file
        let link = dir.join("link");
        std::os::unix::fs::symlink(&f, &link).unwrap();
        assert!(read_token(&link).is_err());
        // a directory is not a token file
        assert!(read_token(&dir).is_err());
        // an oversize file is refused
        let big = dir.join("big");
        std::fs::write(&big, "x".repeat(MAX_TOKEN_FILE as usize + 1)).unwrap();
        std::fs::set_permissions(&big, std::fs::Permissions::from_mode(0o600)).unwrap();
        let e = read_token(&big).unwrap_err();
        assert!(e.contains("too large"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_are_limited() {
        let dir = std::env::temp_dir().join(format!("periscope-lim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f");
        std::fs::write(&f, "12345").unwrap();
        let read = |max| read_limited(open_nofollow(&f).unwrap(), max).unwrap();
        assert_eq!(read(5), Some(b"12345".to_vec()));
        assert_eq!(read(4), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ledger_section_is_checked() {
        assert_eq!(Config::parse(OK).unwrap().ledger, None);
        let with = |l: &str| Config::parse(&format!("{OK}[ledger]\n{l}\n"));
        let c = with(
            "door = [\"/usr/bin/ssh\", \"-F\", \"/var/lib/flynnos-periscope/door/config\", \"door\"]\nevents_ticket = \"FT-12\"",
        )
        .unwrap();
        let l = c.ledger.unwrap();
        assert_eq!(l.door.len(), 4);
        assert_eq!(l.events_ticket.as_deref(), Some("FT-12"));
        assert!(with("door = [\"/usr/bin/ssh\"]").unwrap().ledger.is_some());
        for (bad, says) in [
            ("", "`door` is required"),
            ("door = []", "1 to 16"),
            ("door = \"/usr/bin/ssh door\"", "list of strings"),
            ("door = [\"ssh\", \"door\"]", "absolute path"),
            ("door = [\"/usr/bin/ssh\", \"\"]", "non-empty"),
            (
                "door = [\"/usr/bin/ssh\"]\nevents_ticket = \"FT-01\"",
                "ticket id",
            ),
            (
                "door = [\"/usr/bin/ssh\"]\nclose = true",
                "unknown key `close`",
            ),
        ] {
            let e = with(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn job_reads_only_use_the_headroom_under_the_cap() {
        let mut c = Config::parse(OK).unwrap();
        // 2 repositories every 120 s: 300 an hour of 4000; plenty left
        assert_eq!(c.job_budget(), MAX_JOB_READS);
        // 20 repositories every 108 s: exactly the cap, nothing left
        c.repos = (0..20)
            .map(|i| RepoCfg::new(&format!("example-org/r{i}"), "core"))
            .collect();
        c.interval_s = 108;
        assert_eq!(requests_per_hour(20, 108), MAX_REQUESTS_PER_HOUR);
        assert_eq!(c.job_budget(), 0);
        // whatever the budget, lists plus job reads stay within the cap
        for n in 1..=MAX_REPOS {
            for interval in [30, 60, 90, 120, 300, 3600] {
                c.repos = (0..n)
                    .map(|i| RepoCfg::new(&format!("example-org/r{i}"), "core"))
                    .collect();
                c.interval_s = interval;
                if c.check_rate().is_err() {
                    continue;
                }
                let per_hour = requests_per_hour(n, interval)
                    + (c.job_budget() as u64 * 3600).div_ceil(interval);
                assert!(per_hour <= MAX_REQUESTS_PER_HOUR, "{n} {interval}");
            }
        }
    }

    #[test]
    fn the_webhook_section_is_checked() {
        assert_eq!(Config::parse(OK).unwrap().webhook, None);
        let with = |w: &str| Config::parse(&format!("{OK}[webhook]\n{w}\n"));
        let good =
            "listen = \"127.0.0.1:8790\"\nsecret_file = \"/etc/flynnos/secrets/github-webhook\"";
        let w = with(good).unwrap().webhook.unwrap();
        assert_eq!(w.listen, "127.0.0.1:8790".parse().unwrap());
        assert_eq!(
            w.secret_file,
            PathBuf::from("/etc/flynnos/secrets/github-webhook")
        );
        assert_eq!(w.min_gap_s, MIN_GAP_DEFAULT);
        let v6 = good.replace("127.0.0.1:8790", "[::1]:8790");
        assert!(with(&v6).unwrap().webhook.is_some());
        let gap = with(&format!("{good}\nmin_gap_s = 15")).unwrap();
        assert_eq!(gap.webhook.unwrap().min_gap_s, 15);
        for (bad, says) in [
            (good.replace("127.0.0.1:8790", "0.0.0.0:8790"), "loopback"),
            (
                good.replace("127.0.0.1:8790", "192.0.2.10:8790"),
                "loopback",
            ),
            (good.replace("127.0.0.1:8790", "[::]:8790"), "loopback"),
            (good.replace("127.0.0.1:8790", "127.0.0.1:0"), "loopback"),
            (good.replace("127.0.0.1:8790", "localhost:8790"), "loopback"),
            (
                good.replace("\"127.0.0.1:8790\"", "8790"),
                "must be a string",
            ),
            (good.replace("listen", "address"), "`listen` is required"),
            (
                good.replace("\"/etc/flynnos/secrets/github-webhook\"", "\"secret\""),
                "absolute path",
            ),
            (
                "listen = \"127.0.0.1:8790\"".to_string(),
                "`secret_file` is required",
            ),
            (format!("{good}\nmin_gap_s = 9"), "`min_gap_s`"),
            (format!("{good}\nmin_gap_s = 121"), "`min_gap_s`"),
            (format!("{good}\nmin_gap_s = \"30\""), "`min_gap_s`"),
            (format!("{good}\npath = \"/x\""), "unknown key `path`"),
        ] {
            let e = with(&bad).unwrap_err();
            assert!(e.starts_with("webhook: ") && e.contains(says), "{bad}: {e}");
        }
        let e = Config::parse(&format!("webhook = 1\n{OK}")).unwrap_err();
        assert!(e.contains("`[webhook]` must be a table"), "{e}");
    }

    #[test]
    fn the_webhook_keys_list_is_the_parser() {
        let value = |k: &str| match k {
            "listen" => "\"127.0.0.1:8790\"",
            "secret_file" => "\"/etc/flynnos/secrets/github-webhook\"",
            "min_gap_s" => "20",
            other => panic!("a listed key the test does not know: {other}"),
        };
        let all: String = crate::WEBHOOK_KEYS
            .iter()
            .map(|(k, _)| format!("{k} = {}\n", value(k)))
            .collect();
        let w = Config::parse(&format!("{OK}[webhook]\n{all}"))
            .unwrap()
            .webhook
            .unwrap();
        assert_eq!(w.min_gap_s, 20);
        // every listed key is one the parser reads: dropping it changes the
        // result (an error for a required key, the default for min_gap_s)
        for (k, help) in crate::WEBHOOK_KEYS {
            assert!(!help.is_empty());
            let without: String = crate::WEBHOOK_KEYS
                .iter()
                .filter(|(o, _)| o != k)
                .map(|(o, _)| format!("{o} = {}\n", value(o)))
                .collect();
            let r = Config::parse(&format!("{OK}[webhook]\n{without}"));
            assert_ne!(r.map(|c| c.webhook), Ok(Some(w.clone())), "{k}");
        }
    }

    #[test]
    fn webhooks_count_against_the_rate_cap() {
        let repos: String = (0..20)
            .map(|i| format!("\"example-org/r{i}\" = \"core\"\n"))
            .collect();
        let base = format!(
            "interval_s = 108\nstate_dir = \"/var/lib/p\"\ntoken_file = \"/etc/t\"\n[repos]\n{repos}"
        );
        let plain = Config::parse(&base).unwrap();
        assert_eq!(plain.poll_spacing_s(), 108);
        // with webhooks a poll can come every min_gap_s: 20 repositories at
        // 30 s is 12000 an hour, refused, and the error says what to change
        let hook = "[webhook]\nlisten = \"127.0.0.1:8790\"\nsecret_file = \"/etc/w\"\n";
        let e = Config::parse(&format!("{base}{hook}")).unwrap_err();
        assert!(
            e.contains("min_gap_s") && e.contains("of 108 or more"),
            "{e}"
        );
        let ok = Config::parse(&format!("{base}{hook}min_gap_s = 108\n")).unwrap();
        assert_eq!(ok.poll_spacing_s(), 108);
        // a small config: the job budget counts with the shorter spacing
        let small = OK.replace("interval_s = 120", "interval_s = 60");
        let c = Config::parse(&small).unwrap();
        // (11 s: two repositories at the smallest gap, 10 s, are 4320 an
        // hour with six lists each, over the cap)
        let h = Config::parse(&format!("{small}{hook}min_gap_s = 11\n")).unwrap();
        assert_eq!(h.poll_spacing_s(), 11);
        assert!(h.job_budget() <= c.job_budget());
        let per_hour =
            requests_per_hour(h.repos.len(), 11) + h.job_budget() as u64 * 3600u64.div_ceil(11);
        assert!(per_hour <= MAX_REQUESTS_PER_HOUR, "{per_hour}");
    }

    #[test]
    fn the_webhook_secret_file_is_private_long_and_never_quoted() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("periscope-whs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("secret");
        let secret = "synthetic-webhook-secret-0123456789";
        std::fs::write(&f, format!("{secret}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        let e = read_webhook_secret(&f).unwrap_err();
        assert!(
            e.contains("webhook secret file") && e.contains("0600"),
            "{e}"
        );
        assert!(!e.contains(secret));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(read_webhook_secret(&f).unwrap().expose(), secret);
        let short = dir.join("short");
        std::fs::write(&short, "synthetic-short").unwrap();
        std::fs::set_permissions(&short, std::fs::Permissions::from_mode(0o600)).unwrap();
        let e = read_webhook_secret(&short).unwrap_err();
        assert!(
            e.contains("at least 20") && !e.contains("synthetic-short"),
            "{e}"
        );
        let link = dir.join("link");
        std::os::unix::fs::symlink(&f, &link).unwrap();
        assert!(read_webhook_secret(&link).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
