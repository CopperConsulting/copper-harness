export type JevStatus =
  | { status: 'scored'; score: number; threshold: number; gate_pass: boolean; model: string }
  | { status: 'rules_only_fallback'; reason: string }
  | { status: 'not_scored'; reason: string }

export interface Health { status: string; version: string }

export interface HarnessInfo {
  harness: string
  command: string
  description: string
  verification: string
  source: string
  kind: string
}

export interface DoctorHarness extends HarnessInfo {
  installed: boolean
  path: string | null
  version: string | null
  detail: string | null
}

export interface JevConfig {
  enabled: boolean
  key_present: boolean
  threshold: number
  endpoint: string
  model: string
}

export interface DoctorResponse { harnesses: DoctorHarness[]; jev: JevConfig }

export interface RunRequest {
  harness: string
  prompt: string
  model?: string
  cwd?: string
  timeout_secs?: number
  dry_run?: boolean
  score?: boolean
}

export interface RaceRequest extends Omit<RunRequest, 'harness'> { harnesses: string[] }

export interface RunResult {
  harness: string
  model: string | null
  exit_code: number | null
  duration_ms: number
  stdout: string
  stderr: string
  timed_out: boolean
  argv: string[]
  notes: string[]
  jev: JevStatus | null
}

export interface RaceResponse { results: RunResult[]; errors: string[] }

export interface RouteRequest { prompt: string; candidates?: string[] }

export interface RouteResponse {
  recommended_harness: string
  source: string
  detail: string
  candidates: string[]
  confidence: number | null
  probabilities: Record<string, number> | null
  note: string | null
}

export interface HistoryEntry {
  ts_unix: number
  harness: string
  model: string | null
  exit_code: number | null
  duration_ms: number
  timed_out: boolean
  success: boolean
  prompt_preview: string
  jev: JevStatus | null
}

export class ApiError extends Error {
  readonly status: number
  constructor(status: number, message: string) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

async function request<T>(path: string, token: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers)
  headers.set('Accept', 'application/json')
  if (init.body !== undefined) headers.set('Content-Type', 'application/json')
  if (token) headers.set('Authorization', `Bearer ${token}`)

  let res: Response
  try {
    res = await fetch(path, { ...init, headers })
  } catch {
    throw new ApiError(0, 'Cannot reach the copper-harness server. Is it running on port 8787?')
  }

  const text = await res.text()
  let data: unknown = null
  if (text) {
    try { data = JSON.parse(text) } catch { /* handled below */ }
  }

  if (!res.ok) {
    const serverMsg =
      data !== null && typeof data === 'object' && 'error' in data &&
      typeof (data as { error: unknown }).error === 'string'
        ? (data as { error: string }).error
        : null
    if (res.status === 401) {
      throw new ApiError(401, serverMsg
        ? `Unauthorized (401): ${serverMsg}. Check the bearer token and try again.`
        : 'Unauthorized (401). Enter a valid bearer token and try again.')
    }
    throw new ApiError(res.status, serverMsg ?? `Request failed with HTTP ${res.status}.`)
  }

  if (data === null) throw new ApiError(res.status, 'Server returned an empty or non-JSON response.')
  return data as T
}

const post = (body: unknown): RequestInit => ({ method: 'POST', body: JSON.stringify(body) })

export const api = {
  health: () => request<Health>('/api/health', ''),
  harnesses: (token: string) =>
    request<{ harnesses: HarnessInfo[] }>('/api/harnesses', token),
  doctor: (token: string) => request<DoctorResponse>('/api/doctor', token),
  run: (token: string, body: RunRequest) => request<RunResult>('/api/run', token, post(body)),
  race: (token: string, body: RaceRequest) => request<RaceResponse>('/api/race', token, post(body)),
  route: (token: string, body: RouteRequest) => request<RouteResponse>('/api/route', token, post(body)),
  history: (token: string, limit = 50) =>
    request<{ entries: HistoryEntry[] }>(`/api/history?limit=${encodeURIComponent(limit)}`, token),
}
