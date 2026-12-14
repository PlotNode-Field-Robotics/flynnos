// The devices call (GET /api/v1/devices) and its types. The screen shows what
// this returns and nothing else: up or off is only what the service's own look
// found, `null` when it was not looked at yet, and no command, reason or result
// is made up in the page (RL-16). Read only.

import { getJson } from './api';

/** A command that was run on a device (the ledger's own record of it). */
export interface DeviceJob {
  /** `J-41`. */
  job: string;
  by: string;
  at_ms: number;
  why: string;
  /** running, done, timeout, stopped, lost, not_started */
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
  notes: string;
}

interface DeviceBase {
  id: string;
}

/** A device that waits for Flynn's yes: only what it wrote about itself, none of it checked. */
export interface WaitingDevice extends DeviceBase {
  state: 'waiting';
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
  /** True or false from a recent look; null when not looked at yet or the look is too old. */
  up: boolean | null;
  /** When the last look was, even when it is too old to say. */
  checked_ms: number | null;
  last_used_ms: number | null;
  jobs: DeviceJob[];
}

export type Device = WaitingDevice | ReadyDevice;

export interface DevicesResponse {
  at_ms: number;
  /** False: this service has no way to reach devices, so up or off is unknown for all. */
  reach: boolean;
  devices: Device[];
}

export function getDevices(signal?: AbortSignal): Promise<DevicesResponse> {
  return getJson<DevicesResponse>('/devices', signal);
}
