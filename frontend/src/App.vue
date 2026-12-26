<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import {
  api,
  ApiError,
  type DoctorHarness,
  type Health,
  type HistoryEntry,
  type JevConfig,
  type RaceRequest,
  type RouteResponse,
  type RunRequest,
  type RunResult,
} from './api'
import HarnessCard from './components/HarnessCard.vue'
import HistoryTable from './components/HistoryTable.vue'
import ResultCard from './components/ResultCard.vue'
import RouteCard from './components/RouteCard.vue'

const TOKEN_KEY = 'copper-harness-token'
const AUTO = '__auto__'

const token = ref(sessionStorage.getItem(TOKEN_KEY) ?? '')
const authState = ref<'none' | 'set' | 'verified' | 'rejected'>(
  token.value ? 'set' : 'none',
)

const health = ref<Health | null>(null)
const healthError = ref('')
const harnesses = ref<DoctorHarness[]>([])
const jev = ref<JevConfig | null>(null)
const history = ref<HistoryEntry[]>([])
const results = ref<RunResult[]>([])
const raceErrors = ref<string[]>([])
const routeResult = ref<RouteResponse | null>(null)

const selectedHarness = ref(AUTO)
const raceSelection = ref<string[]>([])
const prompt = ref('')
const model = ref('')
const cwd = ref('')
const timeoutSecs = ref<number | string | null>(null)
const dryRun = ref(false)
const score = ref(true)

const loadingDoctor = ref(false)
const loadingHistory = ref(false)
const running = ref(false)
const racing = ref(false)
const routing = ref(false)
const error = ref('')

const busy = computed(() => running.value || racing.value || routing.value)
const installedCount = computed(() => harnesses.value.filter((h) => h.installed).length)

const authLabel = computed(() => {
  switch (authState.value) {
    case 'verified': return 'Authenticated'
    case 'rejected': return 'Token rejected (401)'
    case 'set': return 'Token set — not yet verified'
    case 'none': return 'No token entered'
  }
})

const jevLabel = computed(() => {
  const j = jev.value
  if (!j) return 'JEV: unknown'
  if (!j.enabled) return 'JEV: disabled (rules-only)'
  if (!j.key_present) return 'JEV: enabled, no key (rules-only fallback)'
  return `JEV: on · ${j.model} · gate ≥ ${j.threshold.toFixed(2)}`
})

const jevTone = computed(() => {
  const j = jev.value
  if (!j || !j.enabled) return 'muted'
  return j.key_present ? 'ok' : 'warn'
})

function reportError(err: unknown) {
  if (err instanceof ApiError) {
    error.value = err.message
    if (err.status === 401) authState.value = 'rejected'
  } else {
    error.value = err instanceof Error ? err.message : 'Unexpected error.'
  }
}

function markVerified() {
  if (token.value) authState.value = 'verified'
}

async function loadHealth() {
  try {
    health.value = await api.health()
    healthError.value = ''
  } catch (err) {
    health.value = null
    healthError.value = err instanceof Error ? err.message : 'Server unreachable.'
  }
}

async function loadDoctor() {
  loadingDoctor.value = true
  try {
    const data = await api.doctor(token.value)
    harnesses.value = data.harnesses
    jev.value = data.jev
    markVerified()
    if (
      selectedHarness.value !== AUTO &&
      !data.harnesses.some((h) => h.harness === selectedHarness.value)
    ) {
      selectedHarness.value = AUTO
    }
    raceSelection.value = raceSelection.value.filter((name) =>
      data.harnesses.some((h) => h.harness === name),
    )
  } catch (err) {
    reportError(err)
  } finally {
    loadingDoctor.value = false
  }
}

async function loadHistory() {
  loadingHistory.value = true
  try {
    const data = await api.history(token.value, 50)
    history.value = data.entries
    markVerified()
  } catch (err) {
    reportError(err)
  } finally {
    loadingHistory.value = false
  }
}

async function connect() {
  error.value = ''
  if (token.value) {
    sessionStorage.setItem(TOKEN_KEY, token.value)
    if (authState.value === 'none' || authState.value === 'rejected') authState.value = 'set'
  } else {
    sessionStorage.removeItem(TOKEN_KEY)
    authState.value = 'none'
  }
  await Promise.all([loadHealth(), loadDoctor(), loadHistory()])
}

function clearToken() {
  token.value = ''
  sessionStorage.removeItem(TOKEN_KEY)
  authState.value = 'none'
  error.value = ''
}

function onTokenInput() {
  if (authState.value === 'verified' || authState.value === 'rejected') {
    authState.value = token.value ? 'set' : 'none'
  }
}

function selectHarness(name: string) {
  selectedHarness.value = name
}

function toggleRace(name: string, checked: boolean) {
  raceSelection.value = checked
    ? [...new Set([...raceSelection.value, name])]
    : raceSelection.value.filter((n) => n !== name)
}

function basePayload(): Omit<RunRequest, 'harness'> | null {
  const text = prompt.value.trim()
  if (!text) {
    error.value = 'Enter a prompt first.'
    return null
  }
  const payload: Omit<RunRequest, 'harness'> = {
    prompt: text,
    dry_run: dryRun.value,
    score: score.value,
  }
  if (model.value.trim()) payload.model = model.value.trim()
  if (cwd.value.trim()) payload.cwd = cwd.value.trim()
  if (typeof timeoutSecs.value === 'number' && Number.isFinite(timeoutSecs.value) && timeoutSecs.value > 0) {
    payload.timeout_secs = Math.round(timeoutSecs.value)
  }
  return payload
}

async function doRoute(): Promise<RouteResponse | null> {
  const text = prompt.value.trim()
  if (!text) {
    error.value = 'Enter a prompt first.'
    return null
  }
  routing.value = true
  error.value = ''
  try {
    const data = await api.route(token.value, {
      prompt: text,
      ...(raceSelection.value.length ? { candidates: [...raceSelection.value] } : {}),
    })
    routeResult.value = data
    markVerified()
    return data
  } catch (err) {
    reportError(err)
    return null
  } finally {
    routing.value = false
  }
}

async function doRun() {
  const base = basePayload()
  if (!base) return
  error.value = ''
  raceErrors.value = []

  let harness = selectedHarness.value
  if (harness === AUTO) {
    const routed = await doRoute()
    if (!routed) return
    harness = routed.recommended_harness
  }

  running.value = true
  try {
    const result = await api.run(token.value, { ...base, harness })
    results.value = [result]
    markVerified()
    void loadHistory()
  } catch (err) {
    reportError(err)
  } finally {
    running.value = false
  }
}

async function doRace() {
  const base = basePayload()
  if (!base) return
  if (!raceSelection.value.length) {
    error.value = 'Check at least one harness card (Race) before racing — two or more to compare.'
    return
  }
  error.value = ''
  raceErrors.value = []
  racing.value = true
  try {
    const body: RaceRequest = { ...base, harnesses: [...raceSelection.value] }
    const data = await api.race(token.value, body)
    results.value = data.results
    raceErrors.value = data.errors
    markVerified()
    void loadHistory()
  } catch (err) {
    reportError(err)
  } finally {
    racing.value = false
  }
}

onMounted(async () => {
  await loadHealth()
  if (token.value) {
    await Promise.all([loadDoctor(), loadHistory()])
  }
})
</script>

<template>
  <div class="shell">
    <header class="topbar">
      <div class="title">
        <h1>Copper Harness</h1>
        <p>Run, race, and route prompts across installed agent harnesses.</p>
      </div>
      <div class="statuses">
        <span class="pill" :class="health ? 'ok' : 'bad'">
          <span class="dot" aria-hidden="true" />
          {{ health ? `Server ${health.status} · v${health.version}` : 'Server unreachable' }}
        </span>
        <span class="pill" :class="jevTone">{{ jevLabel }}</span>
      </div>
    </header>

    <p v-if="healthError" class="banner warn-banner" role="alert">{{ healthError }}</p>
    <div v-if="error" class="banner error-banner" role="alert">
      <span>{{ error }}</span>
      <button type="button" class="dismiss" aria-label="Dismiss error" @click="error = ''">×</button>
    </div>

    <section class="panel auth" aria-labelledby="auth-heading">
      <div class="auth-text">
        <h2 id="auth-heading">API token</h2>
        <p>
          Bearer token for <code>/api/*</code>. Stored in <code>sessionStorage</code> only —
          cleared when this tab closes, never written to <code>localStorage</code>.
        </p>
        <p class="auth-state" :class="authState">{{ authLabel }}</p>
      </div>
      <form class="auth-form" @submit.prevent="connect">
        <label class="sr-only" for="token">Bearer token</label>
        <input
          id="token"
          v-model="token"
          type="password"
          autocomplete="off"
          spellcheck="false"
          placeholder="Bearer token"
          @input="onTokenInput"
        />
        <button type="submit" class="btn" :disabled="loadingDoctor">
          {{ loadingDoctor ? 'Connecting…' : 'Connect' }}
        </button>
        <button type="button" class="btn ghost" :disabled="!token" @click="clearToken">Clear</button>
      </form>
    </section>

    <section aria-labelledby="harnesses-heading">
      <div class="section-head">
        <h2 id="harnesses-heading">Harnesses</h2>
        <span v-if="harnesses.length" class="muted">
          {{ installedCount }} of {{ harnesses.length }} installed · click a card to select it for Run ·
          check Race to include it in a race
        </span>
        <button type="button" class="btn ghost" :disabled="loadingDoctor" @click="loadDoctor">
          {{ loadingDoctor ? 'Checking…' : 'Re-check' }}
        </button>
      </div>
      <p v-if="loadingDoctor && !harnesses.length" class="muted">Checking installed harnesses…</p>
      <p v-else-if="!harnesses.length" class="muted">
        No harness data yet. Enter the API token above and choose Connect.
      </p>
      <div v-else class="grid">
        <HarnessCard
          v-for="h in harnesses"
          :key="h.harness"
          :harness="h"
          :selected="selectedHarness === h.harness"
          :race-checked="raceSelection.includes(h.harness)"
          @select="selectHarness"
          @toggle-race="toggleRace"
        />
      </div>
    </section>

    <section class="panel" aria-labelledby="composer-heading">
      <h2 id="composer-heading">Prompt</h2>
      <label class="field">
        <span>Prompt</span>
        <textarea
          v-model="prompt"
          rows="5"
          placeholder="Describe the task for the harness…"
        />
      </label>

      <div class="fields">
        <label class="field">
          <span>Harness</span>
          <select v-model="selectedHarness">
            <option :value="AUTO">auto (JEV-routed)</option>
            <option v-for="h in harnesses" :key="h.harness" :value="h.harness">
              {{ h.harness }}{{ h.installed ? '' : ' (missing)' }}
            </option>
          </select>
        </label>
        <label class="field">
          <span>Model <em>(optional)</em></span>
          <input v-model="model" type="text" autocomplete="off" placeholder="Server default" />
        </label>
        <label class="field">
          <span>Working directory <em>(optional)</em></span>
          <input v-model="cwd" type="text" autocomplete="off" placeholder="Server default" />
        </label>
        <label class="field">
          <span>Timeout, seconds <em>(optional)</em></span>
          <input
            v-model.number="timeoutSecs"
            type="number"
            min="1"
            step="1"
            placeholder="Server default"
          />
        </label>
      </div>

      <div class="toggles">
        <label>
          <input v-model="dryRun" type="checkbox" />
          Dry run <span class="muted">(show argv, do not execute)</span>
        </label>
        <label>
          <input v-model="score" type="checkbox" />
          Score with JEV
        </label>
        <span class="muted race-count">
          {{ raceSelection.length }} selected for race{{ raceSelection.length === 1 ? ' — pick at least one more to compare' : '' }}
        </span>
      </div>

      <div class="actions">
        <button type="button" class="btn" :disabled="busy" @click="doRun">
          {{ running ? 'Running…' : routing && selectedHarness === AUTO ? 'Routing…' : 'Run' }}
        </button>
        <button type="button" class="btn secondary" :disabled="busy" @click="doRace">
          {{ racing ? 'Racing…' : `Race selected (${raceSelection.length})` }}
        </button>
        <button type="button" class="btn secondary" :disabled="busy" @click="doRoute">
          {{ routing ? 'Routing…' : 'Route (JEV)' }}
        </button>
      </div>
    </section>

    <RouteCard
      v-if="routeResult"
      :route="routeResult"
      @use="selectHarness"
    />

    <section v-if="results.length || raceErrors.length" aria-labelledby="results-heading">
      <h2 id="results-heading">Results</h2>
      <div v-if="raceErrors.length" class="banner error-banner" role="alert">
        <ul>
          <li v-for="(e, i) in raceErrors" :key="i">{{ e }}</li>
        </ul>
      </div>
      <div class="results">
        <ResultCard
          v-for="(r, i) in results"
          :key="`${r.harness}-${i}`"
          :result="r"
        />
      </div>
    </section>

    <HistoryTable :entries="history" :loading="loadingHistory" @refresh="loadHistory" />

    <footer>
      <p>
        Runs execute on the copper-harness server with its configured safeguards.
        This UI never requests elevated (<code>yolo</code>) execution.
      </p>
    </footer>
  </div>
</template>

<style scoped>
.shell {
  max-width: 72rem;
  margin: 0 auto;
  padding: 1.25rem 1rem 2.5rem;
  display: grid;
  gap: 1.25rem;
}
.topbar {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 1rem;
  flex-wrap: wrap;
}
.title h1 { margin: 0; font-size: 1.6rem; letter-spacing: -0.01em; }
.title p { margin: 0.25rem 0 0; color: var(--muted); font-size: 0.9rem; }
.statuses { display: flex; gap: 0.5rem; flex-wrap: wrap; }
.pill {
  display: inline-flex; align-items: center; gap: 0.45rem;
  font-size: 0.8rem; font-weight: 600;
  padding: 0.35rem 0.75rem; border-radius: 999px;
  border: 1px solid var(--border); background: var(--surface);
}
.pill .dot { width: 0.55rem; height: 0.55rem; border-radius: 50%; background: currentColor; }
.pill.ok { color: var(--ok); }
.pill.bad { color: var(--bad); }
.pill.warn { color: var(--warn); }
.pill.muted { color: var(--muted); }

.banner {
  display: flex; align-items: flex-start; justify-content: space-between; gap: 0.75rem;
  padding: 0.75rem 1rem; border-radius: 10px; font-size: 0.9rem; margin: 0;
}
.error-banner {
  background: color-mix(in srgb, var(--bad) 12%, transparent);
  border: 1px solid color-mix(in srgb, var(--bad) 45%, transparent);
  color: #fecaca;
}
.warn-banner {
  background: color-mix(in srgb, var(--warn) 10%, transparent);
  border: 1px solid color-mix(in srgb, var(--warn) 40%, transparent);
  color: #fde68a;
}
.banner ul { margin: 0; padding-left: 1.1rem; }
.dismiss {
  background: none; border: none; color: inherit; font-size: 1.15rem;
  line-height: 1; cursor: pointer; padding: 0 0.15rem;
}

.panel {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 1rem;
  display: grid;
  gap: 0.9rem;
}
.panel h2, .section-head h2, section > h2 { margin: 0; font-size: 1.05rem; }

.auth { grid-template-columns: minmax(14rem, 1fr) minmax(16rem, 1.2fr); align-items: center; }
.auth-text p { margin: 0.35rem 0 0; color: var(--muted); font-size: 0.85rem; }
.auth-state { font-weight: 650; }
.auth-state.verified { color: var(--ok); }
.auth-state.rejected { color: var(--bad); }
.auth-state.set { color: var(--warn); }
.auth-state.none { color: var(--muted); }
.auth-form { display: flex; gap: 0.5rem; }
.auth-form input { flex: 1; min-width: 0; }

.section-head { display: flex; align-items: center; gap: 0.75rem; flex-wrap: wrap; margin-bottom: 0.75rem; }
.section-head .btn { margin-left: auto; }
.muted { color: var(--muted); font-size: 0.85rem; }
.grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(17rem, 100%), 1fr));
  gap: 0.9rem;
}

.field { display: grid; gap: 0.35rem; font-size: 0.85rem; font-weight: 600; }
.field em { color: var(--muted); font-weight: 400; font-style: normal; }
.fields {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(13rem, 100%), 1fr));
  gap: 0.9rem;
}
.toggles { display: flex; gap: 1.25rem; flex-wrap: wrap; align-items: center; font-size: 0.9rem; }
.toggles label { display: inline-flex; align-items: center; gap: 0.45rem; cursor: pointer; }
.toggles input { accent-color: var(--accent); width: 1rem; height: 1rem; }
.race-count { margin-left: auto; }
.actions { display: flex; gap: 0.6rem; flex-wrap: wrap; }

.results { display: grid; gap: 0.9rem; margin-top: 0.75rem; }
section > h2 { margin-bottom: 0.25rem; }

footer p { margin: 0; color: var(--muted); font-size: 0.82rem; }
.sr-only {
  position: absolute; width: 1px; height: 1px; overflow: hidden;
  clip: rect(0 0 0 0); white-space: nowrap;
}

@media (max-width: 640px) {
  .auth { grid-template-columns: 1fr; }
  .auth-form { flex-wrap: wrap; }
  .auth-form input { flex-basis: 100%; }
  .actions .btn { flex: 1 1 auto; }
  .race-count { margin-left: 0; flex-basis: 100%; }
  .title h1 { font-size: 1.35rem; }
}
</style>
