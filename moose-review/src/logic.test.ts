import { describe, expect, it } from 'vitest'
import { arrange, corrected, counts, eventParts, folderGroups, folderLabel, fromQuery, needsLook, select, toQuery, NO_FILTERS } from './filters'
import { labelForKey, order, toggle } from './labels'
import { clockText, stamp } from './timefmt'
import type { Photo } from './types'

const VOCAB = ['moose', 'deer', 'elk', 'human', 'dog', 'wild_canid', 'cougar', 'turkey', 'unidentified', 'no_animal', 'bobcat']
const EXCL = ['unidentified', 'no_animal']

function photo(id: number, over: Partial<Photo> = {}): Photo {
  return {
    id, rel: `Site 1/STC_${id}.JPG`, site: 'Site 1', v: 'abc', taken: '2024-10-08T18:14:54', labels: ['moose'], source: 'moosevision',
    model: { labels: ['moose'], unsure: false, inferred: {}, boxes: [] }, event: 'e', folder: 'e', applied: true, sortable: true, ...over,
  }
}

describe('labels', () => {
  it('toggles, keeps vocab order, and keeps exclusive labels alone', () => {
    expect(toggle([], 'deer', VOCAB, EXCL)).toEqual(['deer'])
    expect(toggle(['deer'], 'moose', VOCAB, EXCL)).toEqual(['moose', 'deer'])
    expect(toggle(['moose', 'deer'], 'deer', VOCAB, EXCL)).toEqual(['moose'])
    expect(toggle(['moose', 'deer'], 'no_animal', VOCAB, EXCL)).toEqual(['no_animal'])
    expect(toggle(['unidentified'], 'bobcat', VOCAB, EXCL)).toEqual(['bobcat'])
    expect(order(['zebra', 'bobcat', 'moose'], VOCAB)).toEqual(['moose', 'bobcat', 'zebra'])
  })
  it('maps keys 1-9 and 0 to the first ten labels', () => {
    expect(labelForKey('1', VOCAB)).toBe('moose')
    expect(labelForKey('0', VOCAB)).toBe('no_animal')
    expect(labelForKey('a', VOCAB)).toBeUndefined()
  })
})

describe('filters', () => {
  const photos = [
    photo(0),
    photo(1, { model: { labels: ['unidentified'], unsure: true, inferred: {}, boxes: [] }, labels: ['unidentified'], folder: 'unsure' }),
    photo(2, { model: { labels: ['moose'], unsure: false, inferred: { carried: ['moose'] }, boxes: [] } }),
    photo(3, { source: 'manual', labels: ['deer'], applied: false }),
    photo(4, { source: 'manual', labels: ['moose'] }),
    photo(5, { source: 'none', model: null, labels: [], site: 'Site 2', folder: null }),
  ]
  it('finds what needs a look among unlabelled photos only', () => {
    expect(photos.filter(needsLook).map((p) => p.id)).toEqual([1, 2, 5])
  })
  it('tells corrections from confirmations', () => {
    expect(photos.filter(corrected).map((p) => p.id)).toEqual([3])
  })
  it('combines filters', () => {
    const ids = (q: Record<string, string>) => select(photos, fromQuery(q)).map((p) => p.id)
    expect(ids({})).toEqual([0, 1, 2, 3, 4, 5])
    expect(ids({ label: 'moose' })).toEqual([0, 2, 4])
    // the label filter is the labels alone, whoever gave them; the state filter is separate
    expect(ids({ label: 'moose', state: 'unverified' })).toEqual([0, 2])
    expect(ids({ label: 'moose', state: 'verified' })).toEqual([4])
    expect(ids({ state: 'verified' })).toEqual([3, 4])
    expect(ids({ state: 'unverified' })).toEqual([0, 1, 2, 5])
    expect(ids({ pending: '1' })).toEqual([3])
    expect(ids({ site: 'Site 2' })).toEqual([5])
    expect(ids({ folder: 'unsure' })).toEqual([1])
    expect(ids({ q: 'stc_4' })).toEqual([4])
    expect(ids({ look: '1', site: 'Site 1' })).toEqual([1, 2])
  })
  it('round-trips through the URL and ignores junk', () => {
    const f = { ...NO_FILTERS, site: 'Site 3', look: true, state: 'verified' as const }
    expect(fromQuery(toQuery(f))).toEqual(f)
    expect(toQuery(NO_FILTERS)).toEqual({})
    expect(fromQuery({ state: 'nonsense', look: 'yes' })).toEqual(NO_FILTERS)
  })
  it('counts each choice with the other filters applied', () => {
    const c = counts(photos, fromQuery({ state: 'unverified' }), 'label')
    expect([...c]).toEqual([['moose', 2], ['unidentified', 1]])
    expect([...counts(photos, fromQuery({ label: 'moose' }), 'state')]).toEqual([['unverified', 2], ['verified', 1]])
  })
})

describe('event grouping', () => {
  const ps = [
    photo(1, { taken: '2024-08-24T18:56:00', folder: '2024-08-24_185600_deer' }),
    photo(2, { taken: '2024-08-24T19:00:00', folder: null, labels: ['no_animal'] }),
    photo(3, { taken: '2024-08-24T19:10:00', folder: 'unsure', labels: ['unidentified'] }),
    photo(4, { taken: '2024-08-24T19:20:00', folder: '2024-08-24_185600_deer' }),
    photo(5, { taken: '2024-08-23T10:00:00', folder: '2024-08-23_100000_human' }),
    photo(6, { site: 'Site 2', folder: '2024-01-01_000000_moose' }),
  ]
  it('orders sites, then events by time, then unsure, then no folder', () => {
    expect(arrange(ps, NO_FILTERS).map((p) => p.id)).toEqual([5, 1, 4, 3, 2, 6])
    expect(arrange(ps, { ...NO_FILTERS, group: 'site' }).map((p) => p.id)).toEqual([1, 2, 3, 4, 5, 6])
  })
  it('keeps grouping by site in the address only when asked', () => {
    expect(toQuery(NO_FILTERS)).toEqual({})
    expect(fromQuery({ group: 'site' }).group).toBe('site')
    expect(fromQuery({}).group).toBe('event')
  })
  it('reads event folder names', () => {
    expect(eventParts('2024-08-24_185702_dog-wild_canid-deer')).toEqual({ start: '2024-08-24 18:57:02', animals: ['dog', 'wild_canid', 'deer'] })
    expect(eventParts('unsure')).toBeNull()
  })
})

describe('folder names for people', () => {
  it('reads an event folder as date, time and animals', () => {
    expect(folderLabel('2024-08-24_185702_dog-wild_canid-deer', true)).toBe('Aug 24, 18:57 — dog, wild canid, deer')
    expect(folderLabel('2024-08-24_185702_dog-wild_canid-deer', false)).toBe('Aug 24, 6:57 PM — dog, wild canid, deer')
    expect(folderLabel('2025-02-03_070500_moose', true)).toBe('Feb 3, 07:05 — moose')
    expect(folderLabel('unsure')).toBe('Unsure (an animal, not named)')
    expect(folderLabel('something-else')).toBe('something-else')
  })
  it('groups the choices by month, in time order, unsure first', () => {
    const g = folderGroups([
      ['2024-09-19_180041_unidentified', 1],
      ['unsure', 4],
      ['2024-08-24_193131_deer', 10],
      ['2024-08-23_102203_human', 2],
    ])
    expect(g.map((x) => [x.month, x.options.map((o) => o.value)])).toEqual([
      ['', ['unsure']],
      ['August 2024', ['2024-08-23_102203_human', '2024-08-24_193131_deer']],
      ['September 2024', ['2024-09-19_180041_unidentified']],
    ])
  })
})

describe('24-hour and 12-hour times', () => {
  it('formats either way', () => {
    expect(clockText('18:57', false, true)).toBe('18:57')
    expect(clockText('18:57', false, false)).toBe('6:57 PM')
    expect(clockText('00:05', false, false)).toBe('12:05 AM')
    expect(clockText('12:00', false, false)).toBe('12:00 PM')
    expect(clockText('07:05:09', true, false)).toBe('7:05:09 AM')
    expect(stamp('2024-08-24T18:57:02', true, true)).toBe('2024-08-24 18:57:02')
    expect(stamp('2024-08-24T18:57:02', false, false)).toBe('2024-08-24 6:57 PM')
  })
})
