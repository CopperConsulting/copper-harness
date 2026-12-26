<script setup lang="ts">
import { computed } from 'vue'
import type { JevStatus } from '../api'
import { formatScore } from '../format'

const props = defineProps<{ jev: JevStatus | null | undefined }>()

const label = computed(() => {
  const j = props.jev
  if (!j) return 'JEV: not scored'
  switch (j.status) {
    case 'scored':
      return `JEV ${formatScore(j.score)} / ${formatScore(j.threshold)} — gate ${j.gate_pass ? 'PASS' : 'FAIL'}`
    case 'rules_only_fallback':
      return 'JEV: rules-only fallback'
    case 'not_scored':
      return 'JEV: not scored'
  }
})

const tone = computed(() => {
  const j = props.jev
  if (j?.status === 'scored') return j.gate_pass ? 'ok' : 'bad'
  if (j?.status === 'rules_only_fallback') return 'warn'
  return 'muted'
})

const title = computed(() => {
  const j = props.jev
  if (!j) return 'No JEV result returned'
  if (j.status === 'scored') return `Model: ${j.model}`
  return j.reason
})
</script>

<template>
  <span class="badge" :class="tone" :title="title">{{ label }}</span>
</template>

<style scoped>
.badge {
  display: inline-flex;
  align-items: center;
  padding: 0.15rem 0.55rem;
  border-radius: 999px;
  border: 1px solid var(--border);
  font-size: 0.75rem;
  font-weight: 600;
  white-space: nowrap;
}
.ok { color: var(--ok); border-color: color-mix(in srgb, var(--ok) 45%, transparent); background: color-mix(in srgb, var(--ok) 12%, transparent); }
.bad { color: var(--bad); border-color: color-mix(in srgb, var(--bad) 45%, transparent); background: color-mix(in srgb, var(--bad) 12%, transparent); }
.warn { color: var(--warn); border-color: color-mix(in srgb, var(--warn) 45%, transparent); background: color-mix(in srgb, var(--warn) 12%, transparent); }
.muted { color: var(--muted); background: var(--surface-2); }
</style>
