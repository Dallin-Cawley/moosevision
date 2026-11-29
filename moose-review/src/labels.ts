// Choosing labels for a photo.

/**
 * Toggle `name` in `pick`. `unidentified` and `no_animal` (the exclusive labels) stand alone:
 * picking one clears the rest, and picking anything else clears them. The result is in
 * `vocab` order, so the same choice always reads the same.
 */
export function toggle(pick: string[], name: string, vocab: string[], exclusive: string[]): string[] {
  let next: string[]
  if (pick.includes(name)) next = pick.filter((x) => x !== name)
  else if (exclusive.includes(name)) next = [name]
  else next = [...pick.filter((x) => !exclusive.includes(x)), name]
  return order(next, vocab)
}

export function order(labels: string[], vocab: string[]): string[] {
  const at = (l: string) => {
    const i = vocab.indexOf(l)
    return i < 0 ? Number.MAX_SAFE_INTEGER : i
  }
  return [...new Set(labels)].sort((a, b) => at(a) - at(b) || a.localeCompare(b))
}

/** Key for the n-th label: 1-9, then 0 for the tenth; none after that. */
export const keyFor = (i: number) => (i < 9 ? String(i + 1) : i === 9 ? '0' : '')

export function labelForKey(key: string, vocab: string[]): string | undefined {
  if (!/^[0-9]$/.test(key)) return undefined
  return vocab[key === '0' ? 9 : Number(key) - 1]
}
