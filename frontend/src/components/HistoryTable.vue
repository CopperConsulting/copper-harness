<script setup lang="ts">
import type { HistoryEntry } from '../api'
import { formatDuration, formatTime } from '../format'
import JevBadge from './JevBadge.vue'

defineProps<{ entries: HistoryEntry[]; loading: boolean }>()
const emit = defineEmits<{ refresh: [] }>()
</script>

<template>
  <section class="panel" aria-labelledby="history-heading">
    <header>
      <h2 id="history-heading">History</h2>
      <button type="button" class="btn ghost" :disabled="loading" @click="emit('refresh')">
        {{ loading ? 'Refreshing…' : 'Refresh' }}
      </button>
    </header>

    <p v-if="!entries.length && !loading" class="empty">
      No runs recorded yet. Run or race a harness and it will appear here.
    </p>
    <p v-else-if="!entries.length && loading" class="empty">Loading history…</p>

    <div v-else class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>Time</th><th>Harness</th><th>Exit</th><th>Duration</th><th>JEV</th><th>Prompt</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(e, i) in entries" :key="`${e.ts_unix}-${e.harness}-${i}`">
            <td class="nowrap">{{ formatTime(e.ts_unix) }}</td>
            <td>
              {{ e.harness }}
              <span v-if="e.model" class="model">{{ e.model }}</span>
            </td>
            <td>
              <span :class="e.success && !e.timed_out ? 'ok' : 'bad'">
                {{ e.timed_out ? 'timeout' : (e.exit_code ?? '—') }}
              </span>
            </td>
            <td class="nowrap">{{ formatDuration(e.duration_ms) }}</td>
            <td><JevBadge :jev="e.jev" /></td>
            <td class="preview" :title="e.prompt_preview">{{ e.prompt_preview }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.panel {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 1rem;
}
header { display: flex; align-items: center; justify-content: space-between; gap: 0.75rem; margin-bottom: 0.75rem; }
h2 { margin: 0; font-size: 1.05rem; }
.empty { margin: 0; color: var(--muted); font-size: 0.88rem; }
.table-wrap { overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 0.85rem; }
th {
  text-align: left; color: var(--muted); font-weight: 600;
  font-size: 0.72rem; text-transform: uppercase; letter-spacing: 0.05em;
  padding: 0.45rem 0.6rem; border-bottom: 1px solid var(--border);
}
td { padding: 0.5rem 0.6rem; border-bottom: 1px solid var(--border); vertical-align: top; }
tbody tr:last-child td { border-bottom: none; }
.nowrap { white-space: nowrap; }
.model { display: block; color: var(--muted); font-size: 0.75rem; }
.ok { color: var(--ok); font-weight: 600; }
.bad { color: var(--bad); font-weight: 600; }
.preview { max-width: 22rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); }
</style>
