import { describe, expect, it } from 'vitest'
import { corrected, counts, fromQuery, needsLook, select, toQuery, NO_FILTERS } from './filters'
import { labelForKey, order, toggle } from './labels'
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
    expect(ids({ label: 'moose', source: 'moosevision' })).toEqual([0, 2])
    expect(ids({ source: 'corrected' })).toEqual([3])
    expect(ids({ pending: '1' })).toEqual([3])
    expect(ids({ site: 'Site 2' })).toEqual([5])
    expect(ids({ folder: 'unsure' })).toEqual([1])
    expect(ids({ q: 'stc_4' })).toEqual([4])
    expect(ids({ look: '1', site: 'Site 1' })).toEqual([1, 2])
  })
  it('round-trips through the URL and ignores junk', () => {
    const f = { ...NO_FILTERS, site: 'Site 3', look: true, source: 'manual' as const }
    expect(fromQuery(toQuery(f))).toEqual(f)
    expect(toQuery(NO_FILTERS)).toEqual({})
    expect(fromQuery({ source: 'nonsense', look: 'yes' })).toEqual(NO_FILTERS)
  })
  it('counts each choice with the other filters applied', () => {
    const c = counts(photos, fromQuery({ source: 'moosevision' }), 'label')
    expect([...c]).toEqual([['moose', 2], ['unidentified', 1]])
  })
})
