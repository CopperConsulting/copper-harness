<script setup lang="ts">
import type { DoctorHarness } from '../api'

defineProps<{
  harness: DoctorHarness
  selected: boolean
  raceChecked: boolean
}>()

const emit = defineEmits<{
  select: [name: string]
  toggleRace: [name: string, checked: boolean]
}>()
</script>

<template>
  <article
    class="card"
    :class="{ selected, missing: !harness.installed }"
    role="button"
    tabindex="0"
    :aria-pressed="selected"
    @click="emit('select', harness.harness)"
    @keydown.enter.prevent="emit('select', harness.harness)"
    @keydown.space.prevent="emit('select', harness.harness)"
  >
    <header>
      <h3>{{ harness.harness }}</h3>
      <span class="status" :class="harness.installed ? 'ok' : 'bad'">
        {{ harness.installed ? 'Installed' : 'Missing' }}
      </span>
    </header>
    <p class="desc">{{ harness.description }}</p>
    <dl>
      <div><dt>Kind</dt><dd>{{ harness.kind }}</dd></div>
      <div><dt>Command</dt><dd><code>{{ harness.command }}</code></dd></div>
      <div v-if="harness.version"><dt>Version</dt><dd>{{ harness.version }}</dd></div>
      <div v-if="harness.path"><dt>Path</dt><dd class="path" :title="harness.path">{{ harness.path }}</dd></div>
    </dl>
    <p v-if="harness.detail" class="detail">{{ harness.detail }}</p>
    <footer>
      <span class="badge" :title="`Source: ${harness.source}`">{{ harness.verification }}</span>
      <span class="source">{{ harness.source }}</span>
      <label class="race" @click.stop @keydown.stop>
        <input
          type="checkbox"
          :checked="raceChecked"
          :aria-label="`Include ${harness.harness} in race`"
          @change="emit('toggleRace', harness.harness, ($event.target as HTMLInputElement).checked)"
        />
        Race
      </label>
    </footer>
  </article>
</template>

<style scoped>
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 1rem;
  cursor: pointer;
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}
.card:hover { border-color: var(--accent-dim); }
.card:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.card.selected { border-color: var(--accent); box-shadow: 0 0 0 1px var(--accent) inset; }
.card.missing { opacity: 0.75; }
header { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; }
h3 { margin: 0; font-size: 1rem; overflow-wrap: anywhere; }
.status { font-size: 0.72rem; font-weight: 700; text-transform: uppercase; letter-spacing: 0.04em; }
.status.ok { color: var(--ok); }
.status.bad { color: var(--bad); }
.desc { margin: 0; color: var(--muted); font-size: 0.85rem; line-height: 1.45; flex: 1; }
dl { margin: 0; display: grid; gap: 0.25rem; font-size: 0.8rem; }
dl div { display: flex; gap: 0.5rem; min-width: 0; }
dt { color: var(--muted); min-width: 4.2rem; }
dd { margin: 0; overflow-wrap: anywhere; }
.path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.detail { margin: 0; font-size: 0.78rem; color: var(--muted); overflow-wrap: anywhere; }
footer { display: flex; align-items: center; gap: 0.5rem; flex-wrap: wrap; }
.badge {
  font-size: 0.72rem; font-weight: 600; padding: 0.12rem 0.5rem;
  border: 1px solid var(--border); border-radius: 999px; background: var(--surface-2);
}
.source { font-size: 0.72rem; color: var(--muted); }
.race { margin-left: auto; display: inline-flex; align-items: center; gap: 0.35rem; font-size: 0.82rem; cursor: pointer; }
.race input { accent-color: var(--accent); width: 1rem; height: 1rem; }
</style>
