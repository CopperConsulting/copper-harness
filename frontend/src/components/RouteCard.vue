<script setup lang="ts">
import { computed } from 'vue'
import type { RouteResponse } from '../api'
import { formatScore } from '../format'

const props = defineProps<{ route: RouteResponse }>()
const emit = defineEmits<{ use: [harness: string] }>()

const isFallback = computed(() => props.route.source !== 'jev')
const probabilityRows = computed(() => {
  const p = props.route.probabilities
  if (!p) return []
  return Object.entries(p)
    .map(([name, value]) => ({ name, value }))
    .sort((a, b) => b.value - a.value)
})
</script>

<template>
  <article class="card" aria-live="polite">
    <header>
      <h3>Route recommendation</h3>
      <span class="badge" :class="isFallback ? 'warn' : 'ok'">
        {{ isFallback ? `Fallback (${route.source})` : 'JEV-routed' }}
      </span>
    </header>
    <p class="pick">
      Recommended: <strong>{{ route.recommended_harness }}</strong>
      <span v-if="route.confidence !== null" class="confidence">
        confidence {{ formatScore(route.confidence) }}
      </span>
    </p>
    <p v-if="route.detail" class="detail">{{ route.detail }}</p>
    <p v-if="route.note" class="note">{{ route.note }}</p>

    <ul v-if="probabilityRows.length" class="probs">
      <li v-for="row in probabilityRows" :key="row.name">
        <span class="name">{{ row.name }}</span>
        <span class="bar"><span :style="{ width: `${Math.min(100, Math.max(0, row.value * 100))}%` }" /></span>
        <span class="value">{{ formatScore(row.value) }}</span>
      </li>
    </ul>
    <p v-else-if="route.candidates.length" class="candidates">
      Candidates: {{ route.candidates.join(', ') }}
    </p>

    <button type="button" class="btn" @click="emit('use', route.recommended_harness)">
      Use {{ route.recommended_harness }} for Run
    </button>
  </article>
</template>

<style scoped>
.card {
  background: var(--surface);
  border: 1px solid var(--accent-dim);
  border-radius: 12px;
  padding: 1rem;
  display: grid;
  gap: 0.6rem;
}
header { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; flex-wrap: wrap; }
h3 { margin: 0; font-size: 1rem; }
.badge {
  font-size: 0.72rem; font-weight: 700; padding: 0.15rem 0.55rem;
  border-radius: 999px; border: 1px solid var(--border);
}
.badge.ok { color: var(--ok); background: color-mix(in srgb, var(--ok) 12%, transparent); }
.badge.warn { color: var(--warn); background: color-mix(in srgb, var(--warn) 12%, transparent); }
.pick { margin: 0; }
.confidence { color: var(--muted); margin-left: 0.5rem; font-size: 0.85rem; }
.detail, .note, .candidates { margin: 0; color: var(--muted); font-size: 0.85rem; line-height: 1.45; }
.note { color: var(--warn); }
.probs { list-style: none; margin: 0; padding: 0; display: grid; gap: 0.35rem; font-size: 0.82rem; }
.probs li { display: grid; grid-template-columns: minmax(6rem, 10rem) 1fr 3rem; align-items: center; gap: 0.6rem; }
.name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.bar { height: 0.5rem; background: var(--surface-2); border-radius: 999px; overflow: hidden; }
.bar span { display: block; height: 100%; background: var(--accent); border-radius: 999px; }
.value { text-align: right; color: var(--muted); }
.btn { justify-self: start; }
@media (max-width: 480px) {
  .probs li { grid-template-columns: minmax(4.5rem, 7rem) 1fr 2.6rem; }
}
</style>
