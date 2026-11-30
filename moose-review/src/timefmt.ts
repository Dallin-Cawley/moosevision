// How times are shown: 24-hour ("18:57", the default) or 12-hour ("6:57 PM"). A toggle in the header
// switches it, remembered in this browser. Only times shown to people change: folder and file names
// (2024-08-24_185702_deer) stay as they are.

import { reactive } from 'vue'

const KEY = 'moose-review.clock'
const saved = typeof localStorage !== 'undefined' ? localStorage.getItem(KEY) : null

export const clock = reactive({ h24: saved !== '12' })

export function toggleClock() {
  clock.h24 = !clock.h24
  if (typeof localStorage !== 'undefined') localStorage.setItem(KEY, clock.h24 ? '24' : '12')
}

/** "18:57" / "18:57:02" as "18:57" (24-hour) or "6:57 PM" ("6:57:02 PM" with seconds). */
export function clockText(hms: string, seconds = false, h24 = clock.h24): string {
  const [h, m, s = '00'] = hms.split(':')
  if (h24) return seconds ? `${h}:${m}:${s}` : `${h}:${m}`
  const hour = Number(h)
  const twelve = hour % 12 === 0 ? 12 : hour % 12
  return `${twelve}:${m}${seconds ? `:${s}` : ''} ${hour < 12 ? 'AM' : 'PM'}`
}

/** "2024-08-24T18:57:02" as "2024-08-24 18:57" (or "… 6:57 PM"); `seconds` keeps them. */
export function stamp(iso: string, seconds = false, h24 = clock.h24): string {
  return `${iso.slice(0, 10)} ${clockText(iso.slice(11, 19), seconds, h24)}`
}
