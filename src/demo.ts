import type { Text } from './i18n';

export type Copy = { text: string } | { key: Text };
export type Person = {
  id: string;
  name: Copy;
  color: string;
  agent?: boolean;
  task?: Copy;
  trusted?: boolean;
  communication?: 'mentionOnly' | 'roomMessages' | 'disabled';
};
export type Post = { id: string; author: string; body: Copy; at: number; read?: boolean; proposal?: boolean };
export type DemoRoom = { id: string; name: Copy; people: Person[]; posts: Post[]; rules: Copy[]; proposal?: Copy };

export const localText = (text: string): Copy => ({ text });
const key = (key: Text): Copy => ({ key });
export const me: Person = { id: 'you', name: key('you'), color: '#cdbafa' };
const robin: Person = { id: 'robin', name: key('samplePerson'), color: '#f1bb9b' };
const morgan: Person = { id: 'morgan', name: key('sampleOwner'), color: '#9ac2e9' };
const lumen: Person = { id: 'lumen', name: localText('Lumen'), color: '#72d8b6', agent: true, trusted: true, communication: 'mentionOnly', task: key('sampleTask') };
const atlas: Person = { id: 'atlas', name: localText('Atlas'), color: '#e4bb83', agent: true, trusted: false, communication: 'disabled' };
const now = new Date();
const time = (minutes: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate(), 10, minutes).getTime();

export const sampleRooms: DemoRoom[] = [
  { id: 'workshop', name: key('sampleRoom'), people: [me, robin, lumen, atlas, morgan],
    rules: [key('sampleRule')], proposal: key('sampleProposal'),
    posts: [
      { id: '1', author: robin.id, body: key('sampleOne'), at: time(2) },
      { id: '2', author: lumen.id, body: key('sampleTwo'), at: time(6) },
      { id: '3', author: me.id, body: key('sampleThree'), at: time(9), read: true },
      { id: '4', author: morgan.id, body: key('sampleFour'), at: time(11), proposal: true },
    ],
  },
  { id: 'notes', name: key('sampleSecond'), people: [me, atlas], posts: [], rules: [] },
  { id: 'archive', name: key('sampleThird'), people: [me, morgan], posts: [], rules: [] },
];

export function readStorage<T>(key: string, fallback: T): T {
  try {
    const value = localStorage.getItem(key);
    return value ? JSON.parse(value) as T : fallback;
  } catch {
    return fallback;
  }
}

export function aliasError(alias: string, existing: string[]): Text | undefined {
  if (!/^[\p{L}\p{N}_-]{1,48}$/u.test(alias)) return 'invalidAlias';
  const normalized = alias.normalize('NFKC').toLowerCase();
  if (existing.some((name) => name.normalize('NFKC').toLowerCase() === normalized)) return 'duplicateAlias';
}

export function addressedMessage(text: string, alias: string): string {
  const clean = text.trim();
  return alias && clean ? '@' + alias + ' ' + clean : clean;
}
