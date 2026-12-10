// The work overview call (/api/v1/work). The screen shows what this returns
// and nothing else: no number on it comes from anywhere but the server.

import { getJson } from './api';
import type { WorkResponse } from './types';

export function getWork(signal?: AbortSignal): Promise<WorkResponse> {
  return getJson<WorkResponse>('/work', signal);
}
