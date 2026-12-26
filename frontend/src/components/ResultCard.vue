<script setup lang="ts">
import { computed } from 'vue'
import type { RunResult } from '../api'
import { formatDuration } from '../format'
import JevBadge from './JevBadge.vue'

const props = defineProps<{ result: RunResult }>()

const succeeded = computed(() => !props.result.timed_out && props.result.exit_code === 0)
const exitLabel = computed(() =>
  props.result.timed_out ? 'Timed out' : `Exit ${props.result.exit_code ?? '—'}`,
)
</script>

<template>
  <article class="card">
    <header>
      <h3>{{ result.harness }}</h3>
      <span v-if="result.model" class="model">{{ result.model }}</span>
      <span class="exit" :class="succeeded ? 'ok' : 'bad'">{{ exitLabel }}</span>
      <span class="duration">{{ formatDuration(result.duration_ms) }}</span>
      <JevBadge :jev="result.jev" />
    </header>

    <p v-if="result.jev && result.jev.status !== 'scored'" class="jev-reason">{{ result.jev.reason }}</p>

    <div v-if="result.argv.length" class="block">
      <h4>argv</h4>
      <pre>{{ result.argv.join(' ') }}</pre>
    </div>

    <div class="block">
      <h4>stdout</h4>
      <pre v-if="result.stdout">{{ result.stdout }}</pre>
      <p v-else class="empty">(empty)</p>
    </div>

    <div v-if="result.stderr" class="block">
      <h4>stderr</h4>
      <pre class="stderr">{{ result.stderr }}</pre>
    </div>

    <ul v-if="result.notes.length" class="notes">
      <li v-for="(note, i) in result.notes" :key="i">{{ note }}</li>
    </ul>
  </article>
</template>

<style scoped>
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 1rem;
  display: grid;
  gap: 0.75rem;
  min-width: 0;
}
header { display: flex; align-items: center; gap: 0.6rem; flex-wrap: wrap; }
h3 { margin: 0; font-size: 1rem; }
.model { color: var(--muted); font-size: 0.82rem; overflow-wrap: anywhere; }
.exit { font-weight: 700; font-size: 0.82rem; }
.exit.ok { color: var(--ok); }
.exit.bad { color: var(--bad); }
.duration { color: var(--muted); font-size: 0.82rem; margin-left: auto; }
.jev-reason { margin: 0; color: var(--warn); font-size: 0.82rem; }
.block h4 {
  margin: 0 0 0.3rem; font-size: 0.72rem; text-transform: uppercase;
  letter-spacing: 0.06em; color: var(--muted);
}
pre {
  margin: 0; padding: 0.75rem; background: var(--code-bg);
  border: 1px solid var(--border); border-radius: 8px;
  font-size: 0.8rem; line-height: 1.5;
  white-space: pre-wrap; overflow-wrap: anywhere;
  max-height: 24rem; overflow: auto;
}
pre.stderr { color: #f0b4b4; }
.empty { margin: 0; color: var(--muted); font-size: 0.82rem; }
.notes { margin: 0; padding-left: 1.1rem; color: var(--muted); font-size: 0.82rem; display: grid; gap: 0.2rem; }
</style>
