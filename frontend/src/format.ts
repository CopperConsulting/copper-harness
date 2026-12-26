export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms)) return '—'
  if (ms < 1000) return `${Math.round(ms)} ms`
  const s = ms / 1000
  if (s < 60) return `${s.toFixed(s < 10 ? 2 : 1)} s`
  const m = Math.floor(s / 60)
  return `${m}m ${Math.round(s % 60)}s`
}

export function formatTime(tsUnix: number): string {
  const d = new Date(tsUnix * 1000)
  return Number.isNaN(d.getTime()) ? '—' : d.toLocaleString()
}

export function formatScore(score: number): string {
  return score.toFixed(2)
}
