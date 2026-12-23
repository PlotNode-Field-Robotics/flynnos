#!/bin/sh
# HydraP0id setup: lets FlynnOS work on this device. Run it as the admin:
#
#   curl -fsSL @ORIGIN@/api/v1/setup | sudo sh -s -- "name" "what it is for"
#
# It makes the login "claude" with full admin rights, lets FlynnOS's key in,
# turns SSH on and puts this device on FlynnOS's list as "waiting". Nothing
# reaches it before Flynn says yes in a chat. There is no password or secret
# in here. Run it again any time, also after a wipe.
set -eu
ORIGIN='@ORIGIN@'
KEY='@KEY@'
LOGIN=claude
NAME="${1:-}"
JOB="${2:-}"

say() { echo "FlynnOS setup: $*"; }
die() { say "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

[ "$(id -u)" = 0 ] || die "this needs the admin: put sudo in front of sh"
has curl || die "curl is missing: install it first"
OS=$(uname -s)

add_key() { # home
  mkdir -p "$1/.ssh"
  touch "$1/.ssh/authorized_keys"
  # FlynnOS's key is in here once, anything else stays
  grep -vF "$(echo "$KEY" | cut -d ' ' -f 2)" "$1/.ssh/authorized_keys" > "$1/.ssh/authorized_keys.new" || true
  echo "no-agent-forwarding,no-port-forwarding,no-X11-forwarding $KEY" >> "$1/.ssh/authorized_keys.new"
  mv "$1/.ssh/authorized_keys.new" "$1/.ssh/authorized_keys"
  chmod 700 "$1/.ssh"
  chmod 600 "$1/.ssh/authorized_keys"
  chown -R "$LOGIN" "$1/.ssh"
}

admin_rights() {
  has sudo || die "sudo is missing: install it, then run this again"
  mkdir -p /etc/sudoers.d
  echo "$LOGIN ALL=(ALL) NOPASSWD: ALL" > /etc/sudoers.d/flynnos-claude.new
  chmod 440 /etc/sudoers.d/flynnos-claude.new
  if has visudo && ! visudo -cf /etc/sudoers.d/flynnos-claude.new >/dev/null; then
    rm -f /etc/sudoers.d/flynnos-claude.new
    die "the admin rights could not be set"
  fi
  mv /etc/sudoers.d/flynnos-claude.new /etc/sudoers.d/flynnos-claude
}

setup_linux() {
  if ! id "$LOGIN" >/dev/null 2>&1; then
    if has useradd; then
      useradd -m -s "$(command -v bash || echo /bin/sh)" "$LOGIN"
    else
      adduser -D "$LOGIN"
    fi
    # no password fits this, but the login is not "locked", which some SSH
    # servers refuse even with a key
    if has usermod; then usermod -p '*' "$LOGIN"; fi
  fi
  admin_rights
  HOME_DIR=$(awk -F: -v u="$LOGIN" '$1 == u { print $6 }' /etc/passwd)
  add_key "$HOME_DIR"
  if has restorecon; then restorecon -R "$HOME_DIR/.ssh" || true; fi
  if ! has sshd && [ ! -x /usr/sbin/sshd ]; then
    say "installing the SSH server"
    if has apt-get; then
      apt-get update -q </dev/null >/dev/null &&
        DEBIAN_FRONTEND=noninteractive apt-get install -yq openssh-server </dev/null >/dev/null
    elif has dnf; then
      dnf install -yq openssh-server </dev/null
    else
      die "no SSH server here, and no known way to install one"
    fi
  fi
  if has systemctl; then
    systemctl enable --now ssh >/dev/null 2>&1 || systemctl enable --now sshd >/dev/null 2>&1 ||
      die "the SSH server could not be turned on"
  fi
  if has firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then
    firewall-cmd -q --permanent --add-service=ssh && firewall-cmd -q --reload || true
  fi
  # shellcheck disable=SC1091
  SYSTEM=$([ -r /etc/os-release ] && . /etc/os-release; echo "${PRETTY_NAME:-Linux}")
  HOST=$(hostname 2>/dev/null || cat /etc/hostname)
  HOST=${HOST%%.*}
  # the address this device uses to reach FlynnOS's network
  ADDR=$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1)
}

setup_mac() {
  if ! dscl . -read "/Users/$LOGIN" >/dev/null 2>&1; then
    # a random password nobody knows: the login is only ever used with the key
    sysadminctl -addUser "$LOGIN" -fullName Claude -password "$(openssl rand -base64 30)" -admin </dev/null >/dev/null 2>&1 ||
      die "the login could not be made"
    dscl . -create "/Users/$LOGIN" IsHidden 1
  fi
  HOME_DIR=$(dscl . -read "/Users/$LOGIN" NFSHomeDirectory | sed 's/^[^ ]* //')
  [ -d "$HOME_DIR" ] || createhomedir -c -u "$LOGIN" >/dev/null 2>&1 || true
  mkdir -p "$HOME_DIR"
  chown "$LOGIN" "$HOME_DIR"
  admin_rights
  add_key "$HOME_DIR"
  launchctl enable system/com.openssh.sshd || true
  launchctl bootstrap system /System/Library/LaunchDaemons/ssh.plist 2>/dev/null || true
  # when SSH is limited to some logins, this one is one of them
  if dscl . -read /Groups/com.apple.access_ssh >/dev/null 2>&1; then
    dseditgroup -o edit -a "$LOGIN" -t user com.apple.access_ssh
  fi
  SYSTEM="macOS $(sw_vers -productVersion)"
  HOST=$(scutil --get LocalHostName 2>/dev/null || hostname -s)
  IF=$(route -n get default 2>/dev/null | sed -n 's/.*interface: //p')
  ADDR=$(ipconfig getifaddr "${IF:-en0}" 2>/dev/null || true)
}

main() {
  case "$OS" in
    Linux) setup_linux ;;
    Darwin) setup_mac ;;
    *) die "$OS is not supported yet" ;;
  esac

  [ -n "$NAME" ] || NAME=$HOST
  HOSTKEY=$(cut -d ' ' -f 1,2 /etc/ssh/ssh_host_ed25519_key.pub 2>/dev/null || true)
  if [ -z "$HOSTKEY" ]; then
    ssh-keygen -A >/dev/null 2>&1 || true
    HOSTKEY=$(cut -d ' ' -f 1,2 /etc/ssh/ssh_host_ed25519_key.pub) || die "this device has no SSH identity"
  fi
  # the port SSH listens on, so a device set up again is not left with an old
  # one; 22 when it is one of several, nothing when it cannot be told
  PORT=$({ sshd -T || /usr/sbin/sshd -T; } 2>/dev/null |
    awk '$1 == "port" { if (!p || $2 == 22) p = $2 } END { print p }')
  SYSTEM=$(echo "$SYSTEM" | tr -cd 'A-Za-z0-9 ._,()+/-' | cut -c 1-80)
  # the answer, then its code on a line of its own (--fail-with-body is too new
  # for some systems)
  SAYS=$(curl -sS --max-time 60 -w '\n%{http_code}' "$ORIGIN/api/v1/setup/join" \
    --data-urlencode "name=$NAME" \
    --data-urlencode "job=$JOB" \
    --data-urlencode "system=$SYSTEM" \
    --data-urlencode "login=$LOGIN" \
    --data-urlencode "port=$PORT" \
    --data-urlencode "address=$HOST.local" \
    --data-urlencode "address=$ADDR" \
    --data-urlencode "host_key=$HOSTKEY") || true
  echo "$SAYS" | sed '$d'
  [ "$(echo "$SAYS" | tail -n 1)" = 200 ] ||
    die "the login is ready, but FlynnOS did not take this device on its list"
}

# all of it has arrived when this line runs
main
