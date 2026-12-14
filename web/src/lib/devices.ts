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
  notes: string;
}

export interface Device {
  id: string;
  state: 'waiting' | 'ready';
  /** Null for a device that is waiting; its words are in `says_about_itself`. */
  name: string | null;
  job: string | null;
  system: string | null;
  notes: string | null;
  addresses: string[];
  port: number;
  login: string | null;
  tags: string[];
  /** True or false from the last look, null when not looked at yet. */
  up: boolean | null;
  checked_ms: number | null;
  last_used_ms: number | null;
  jobs: DeviceJob[];
  says_about_itself?: DeviceSays;
}

export interface DevicesResponse {
  at_ms: number;
  /** False: this service has no way to reach devices, so up or off is unknown for all. */
  reach: boolean;
  devices: Device[];
}

export function getDevices(signal?: AbortSignal): Promise<DevicesResponse> {
  return getJson<DevicesResponse>('/devices', signal);
}
