import { describe, expect, it } from 'vitest';
import type { Binding, Delivery, Room } from './bridge';
import { canRetry, needsReview } from './DeliveryJournal';

const entry: Delivery = {
  id: 'delivery', roomId: '!workshop:example.test', eventId: '$event',
  senderId: '@robin:example.test', alias: 'Lumen', threadId: 'original',
  state: 'Uncertain', createdAt: 0,
};
const room: Room = { id: entry.roomId, name: 'Workshop', encrypted: true, invited: false };
const binding: Binding = {
  alias: 'lumen', roomId: entry.roomId, threadId: entry.threadId, senders: [entry.senderId],
};

describe('delivery journal', () => {
  it('counts only failed and uncertain records as unresolved', () => {
    expect(needsReview(entry)).toBe(true);
    expect(needsReview({ ...entry, state: 'Failed' })).toBe(true);
    for (const state of ['Queued', 'Sending', 'Pending'] as const) {
      expect(needsReview({ ...entry, state })).toBe(false);
      expect(canRetry({ ...entry, state }, [room], [binding])).toBe(false);
    }
  });

  it('retries only while the original room and authorized binding are present', () => {
    expect(canRetry(entry, [room], [binding])).toBe(true);
    expect(canRetry({ ...entry, state: 'Failed' }, [room], [binding])).toBe(true);
    expect(canRetry(entry, [room], [])).toBe(false);
    expect(canRetry(entry, [room], [{ ...binding, threadId: 'replacement' }])).toBe(false);
    expect(canRetry(entry, [room], [{ ...binding, senders: [] }])).toBe(false);
    expect(canRetry(entry, [{ ...room, encrypted: false }], [binding])).toBe(false);
    expect(canRetry(entry, [{ ...room, invited: true }], [binding])).toBe(false);
  });
});
