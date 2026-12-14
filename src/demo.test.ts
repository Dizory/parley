import { describe, expect, it } from 'vitest';
import { addressedMessage, aliasError } from './demo';

describe('agent addressing', () => {
  it('accepts names that can be used in a mention', () => {
    expect(aliasError('Маяк-2', ['Other'])).toBeUndefined();
    expect(aliasError('Invalid name', [])).toBe('invalidAlias');
  });

  it('rejects duplicate names after normalization and ignoring case', () => {
    expect(aliasError('lumen', ['Lumen'])).toBe('duplicateAlias');
    expect(aliasError('Ｌｕｍｅｎ', ['Lumen'])).toBe('duplicateAlias');
  });

  it('addresses a single message without sending empty text', () => {
    expect(addressedMessage(' test ', 'Lumen')).toBe('@Lumen test');
    expect(addressedMessage(' test ', '')).toBe('test');
    expect(addressedMessage('   ', 'Lumen')).toBe('');
  });
});
