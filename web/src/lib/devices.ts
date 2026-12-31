// The devices call (GET /api/v1/devices) and its types. The screen shows what
// this returns and nothing else: up or off is only what the service's own look
// found, `null` when it was not looked at yet, and no command, reason or result
// is made up in the page (RL-16). Read only.

import { getJson } from './api';
import { asOwner } from './auth';

/** A command that was run on a device (the ledger's own record of it). */
export interface DeviceJob {
  /** `J-41`. */
  job: string;
  by: string;
  at_ms: number;
  why: string;
  /** running, done, timeout, stopped, lost, not_started, unknown */
  state: string;
  ok: boolean | null;
  /** The one line the record gave: "finished", "ended with code 2", ... */
  summary: string | null;
  /** Already masked by the server. */
  command: string;
}

/** What a device that waits for Flynn's yes says about itself: nothing in it is checked. */
export interface DeviceSays {
  name: string;
  job: string;
  system: string;
  addresses: string[];
  login: string;
  port: number | null;
  tags: string[];
  /** As `ssh-keygen -l` prints them; the raw keys never come. */
  host_key_fingerprints: string[];
  /** `screen`: a TV with the FlynnOS app, which shows things and runs no commands. */
  reach: Reach;
  /** A screen's TLS certificate SHA-256; empty for others. */
  screen_pin: string;
  /** A screen's Home Assistant media player; empty for others. */
  ha_entity: string;
  notes: string;
}

export type Reach = 'ssh' | 'screen';

interface DeviceBase {
  id: string;
  /** The record's version, sent back with an approval so it applies only to what was shown. */
  v: string;
}

/** A device that waits for Flynn's yes: only what it wrote about itself, none of it checked. */
export interface WaitingDevice extends DeviceBase {
  state: 'waiting';
  /** When it asked to join. */
  asked_ms: number;
  says_about_itself: DeviceSays;
}

export interface ReadyDevice extends DeviceBase {
  state: 'ready';
  name: string;
  job: string;
  system: string;
  notes: string;
  addresses: string[];
  port: number;
  login: string;
  tags: string[];
  host_key_fingerprints: string[];
  reach: Reach;
  screen_pin: string;
  ha_entity: string;
  /** True or false from a recent look; null when not looked at yet or the look is too old. */
  up: boolean | null;
  /** Marked as one that should always be on. Missing from an older server. */
  always_on?: boolean;
  /** Marked always on and silent for long enough (FT-1798). */
  down?: boolean;
  /** On (a watched address answers) but its login does not. */
  login_silent?: boolean;
  /** When the last look was, even when it is too old to say. */
  checked_ms: number | null;
  last_used_ms: number | null;
  jobs: DeviceJob[];
  /**
   * The Codex articles linked to it (a `relates`, `about` or `references`
   * link, either way round), in id order. Missing from an older server.
   */
  codex?: CodexLink[];
  /** The asset record this device is (FT-2012). Null or missing: none. */
  asset?: { id: string; title: string; closed?: boolean } | null;
}

/** A Codex article linked to a device. */
export interface CodexLink {
  /** `CDX-83`. */
  id: string;
  title: string;
}

export type Device = WaitingDevice | ReadyDevice;

export interface DevicesResponse {
  at_ms: number;
  /** False: this service has no way to reach devices, so up or off is unknown for all. */
  reach: boolean;
  devices: Device[];
}

/**
 * The counts line of the Devices screen ("5 up, 5 off, 3 screens"). Home shows
 * the same words from the same answer, so the two cannot disagree (FT-1670).
 */
export function devicesSummary(devices: Device[]): string {
  const ready = devices.filter((d): d is ReadyDevice => d.state === 'ready');
  const machines = ready.filter((d) => d.reach !== 'screen');
  const up = machines.filter((d) => d.up === true).length;
  const silent = machines.filter((d) => d.up === false).length;
  const down = machines.filter((d) => d.up === false && d.down).length;
  const off = silent - down;
  const notKnown = machines.length - up - silent;
  const screens = ready.length - machines.length;
  const waiting = devices.length - ready.length;
  return [
    `${up} up`,
    `${off} off`,
    down ? `${down} down` : '',
    notKnown ? `${notKnown} not known yet` : '',
    `${screens} screen${screens === 1 ? '' : 's'}`,
    waiting ? `${waiting} waiting` : '',
  ]
    .filter(Boolean)
    .join(', ');
}

export function getDevices(signal?: AbortSignal): Promise<DevicesResponse> {
  return getJson<DevicesResponse>('/devices', signal);
}

/**
 * Flynn's yes to a waiting device, with a fresh passkey check for exactly this
 * one (the owner step-up). `replaces`: the same device set up again. Nothing
 * else about a device can be changed this way.
 */
export function approveDevice(w: { id: string; v: string }, older?: { id: string; v: string }): Promise<void> {
  const op: Record<string, unknown> = { op: 'accept_device', id: w.id, expected_version: w.v };
  if (older) Object.assign(op, { replaces: older.id, replaces_version: older.v });
  const shown = older ? [older.id, w.id] : [w.id];
  return asOwner(op, 'Flynn approved a new device in the Portal', shown);
}

/** The picture a device tile draws (DeviceIcon.svelte). */
export type DeviceKind = 'server' | 'pi' | 'tablet' | 'hub' | 'laptop' | 'thinkpad' | 'kvm' | 'tv' | 'minipc' | 'sensor' | 'device';

/**
 * Which picture fits a device, guessed only from what it already has: how it
 * is reached, its name, job, system and tags. Nothing is stored; a device the
 * words do not match draws the plain one. The first rule that matches wins.
 */
export function deviceKind(d: Device): DeviceKind {
  const f = d.state === 'waiting' ? d.says_about_itself : d;
  if (f.reach === 'screen') return 'tv';
  const words = [f.name, f.job, f.system, ...(f.tags ?? [])].join(' ').toLowerCase();
  const has = (re: RegExp) => re.test(words);
  if (has(/\b(sensor|cm4|chip|brain)\b/)) return 'sensor';
  if (has(/kvm/)) return 'kvm';
  if (has(/home assistant|smart.?home|\bhub\b/)) return 'hub';
  if (has(/thinkpad|\bt\d{3}s?\b|\bx\d{3}\b/)) return 'thinkpad';
  if (has(/tablet|ipad|slate/)) return 'tablet';
  if (has(/laptop|macbook|notebook/)) return 'laptop';
  if (has(/raspberry|\bpi\b|\bpi ?\d\b|\brpi/)) return 'pi';
  if (has(/\bnuc\b|mini ?pc|media server/)) return 'minipc';
  if (has(/server|\bnas\b|backups?|runs flynnos/)) return 'server';
  if (has(/\btv\b|screen|fire ?stick/)) return 'tv';
  return 'device';
}
