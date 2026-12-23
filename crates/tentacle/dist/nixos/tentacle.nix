# The Tentacle on NixOS (FT-1239). A module for the machine's own flake.
#
#   imports = [ ./tentacle.nix ];
#   services.tentacle = {
#     enable = true;
#     configFile = ./tentacle.toml;   # same format as dist/tentacle.example.toml
#     koraPubFile = ./kora.pub;       # Kora's public key (public, not a secret)
#   };
#
# Put this file, tentacle-pin.json and the two files above in the flake's
# directory (/etc/nixos) and `git add` them: a flake sees only tracked files.
#
# The binary is the release's static musl build, fetched with
# `pkgs.fetchurl`, which REFUSES a tarball whose sha256 differs from the pin.
# It runs on NixOS with no library patching (static), so there is no fixup.
# The version and hashes live in tentacle-pin.json, the only file ARCADE's
# `tentacle-fleet` changes on an update; the update then runs
# `nixos-rebuild build`, `switch`, a health check, and commits the pin, or
# `switch --rollback` and `git checkout`s the pin. Nothing else is touched.
{ config, lib, pkgs, ... }:

let
  cfg = config.services.tentacle;
  pin = builtins.fromJSON (builtins.readFile ./tentacle-pin.json);
  system = pkgs.stdenv.hostPlatform.system;
  targets = {
    x86_64-linux = "x86_64-unknown-linux-musl";
    aarch64-linux = "aarch64-unknown-linux-musl";
  };
  target = targets.${system} or (throw "tentacle: no release build for ${system}");

  plannedScript = pkgs.writeShellScript "tentacle-planned" ''
    case "$(${pkgs.systemd}/bin/systemctl is-system-running)" in
      running|degraded)
        n=$(${pkgs.coreutils}/bin/date +%s)
        printf 'tentacle-planned/1\nwho=nixos\nwhat=nixos\nunits=tentacle.service\nstart=%s\nend=%s\n' "$n" "$((n + 600))" > /run/tentacle-planned.new &&
          ${pkgs.coreutils}/bin/chmod 0644 /run/tentacle-planned.new &&
          ${pkgs.coreutils}/bin/mv -f /run/tentacle-planned.new /run/tentacle-planned
        ;;
    esac
    exit 0
  '';

  tentacle = pkgs.stdenvNoCC.mkDerivation {
    pname = "tentacle";
    version = pin.version;
    src = pkgs.fetchurl {
      url = "https://github.com/${pin.repo}/releases/download/tentacle-v${pin.version}/tentacle-${pin.version}-${target}.tar.gz";
      sha256 = pin.${system}.sha256;
    };
    dontConfigure = true;
    dontBuild = true;
    dontFixup = true; # static musl: nothing to patch
    installPhase = ''
      runHook preInstall
      install -Dm755 tentacle $out/bin/tentacle
      runHook postInstall
    '';
    meta.description = "Kora's device probe (static release build)";
  };
in
{
  options.services.tentacle = {
    enable = lib.mkEnableOption "the FlynnOS Tentacle (Kora's device probe)";
    configFile = lib.mkOption {
      type = lib.types.path;
      description = "The Tentacle's config (tentacle.toml); installed as /etc/tentacle/tentacle.toml.";
    };
    koraPubFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Kora's public key file, installed as /etc/tentacle/kora.pub.";
    };
    package = lib.mkOption {
      type = lib.types.package;
      default = tentacle;
      readOnly = true;
      description = "The pinned release build (read only: change tentacle-pin.json).";
    };
  };

  config = lib.mkIf cfg.enable {
    users.users.tentacle = {
      isSystemUser = true;
      group = "tentacle";
    };
    users.groups.tentacle = { };

    # `tentacle --version` works in a shell: the update's health check uses it.
    environment.systemPackages = [ cfg.package ];

    environment.etc."tentacle/tentacle.toml" = {
      source = cfg.configFile;
      mode = "0640";
      user = "root";
      group = "tentacle";
    };
    environment.etc."tentacle/kora.pub" = lib.mkIf (cfg.koraPubFile != null) {
      source = cfg.koraPubFile;
      mode = "0644";
    };

    systemd.services.tentacle = {
      description = "Tentacle (Kora device probe, warn mode)";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" "systemd-journald.service" ];
      wants = [ "network-online.target" ];
      # the system path carries `zpool` where ZFS is on
      path = [ pkgs.systemd "/run/current-system/sw" ];
      # a changed config or a new pin restarts it on switch
      restartTriggers = [ cfg.configFile cfg.package ];
      serviceConfig = {
        # FT-1367: a start while the system is already up is a switch, a
        # restart or a rollback: say so for ten minutes, with an end that
        # always comes. Root writes it (the "+"); at boot the system is
        # "starting" and nothing is written. The Tentacle believes only a
        # root-owned file.
        ExecStartPre = "+${plannedScript}";
        Type = "notify";
        NotifyAccess = "main";
        ExecStart = "${cfg.package}/bin/tentacle --config /etc/tentacle/tentacle.toml";
        Restart = "always";
        RestartSec = 10;
        WatchdogSec = 60;
        TimeoutStopSec = 20;
        User = "tentacle";
        Group = "tentacle";
        SupplementaryGroups = [ "systemd-journal" ];
        StateDirectory = "tentacle";
        StateDirectoryMode = "0700";
        LogsDirectory = "tentacle";
        LogsDirectoryMode = "0750";
        AmbientCapabilities = [ "CAP_SYSLOG" ];
        CapabilityBoundingSet = [ "CAP_SYSLOG" ];
        # Measured limits, see dist/tentacle.service (FT-1109, FT-1768).
        MemoryHigh = "224M";
        MemoryMax = "256M";
        MemorySwapMax = 0;
        CPUQuota = "25%";
        TasksMax = 64;
        Nice = 10;
        IOSchedulingClass = "best-effort";
        IOSchedulingPriority = 7;
        NoNewPrivileges = true;
        ProtectSystem = "strict";
        # read-only, not hidden, so that /home can be measured (see
        # dist/tentacle.service)
        ProtectHome = "read-only";
        InaccessiblePaths = [ "-/root" "-/run/user" ];
        PrivateTmp = true;
        ProtectKernelTunables = true;
        ProtectKernelModules = true;
        ProtectControlGroups = true;
        ProtectClock = true;
        ProtectHostname = true;
        RestrictSUIDSGID = true;
        RestrictRealtime = true;
        RestrictNamespaces = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        SystemCallArchitectures = "native";
        RestrictAddressFamilies = [ "AF_UNIX" "AF_INET" "AF_INET6" "AF_NETLINK" ];
        UMask = "0077";
      };
    };
  };
}
