import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { matrix, type Binding, type Delivery, type Room } from './bridge';
import type { Text } from './i18n';

const statusText = {
  Pending: 'deliveryPending',
  Sending: 'deliverySending',
  Queued: 'deliveryQueued',
  Uncertain: 'deliveryUncertain',
  Failed: 'deliveryFailed',
} as const satisfies Record<Delivery['state'], Text>;

export function needsReview(delivery: Delivery): boolean {
  return delivery.state === 'Uncertain' || delivery.state === 'Failed';
}

export function canRetry(delivery: Delivery, rooms: Room[], bindings: Binding[]): boolean {
  return needsReview(delivery)
    && rooms.some((room) => room.id === delivery.roomId && room.encrypted && !room.invited)
    && bindings.some((binding) => binding.roomId === delivery.roomId
      && binding.alias.toLowerCase() === delivery.alias.toLowerCase()
      && binding.threadId === delivery.threadId
      && binding.senders.includes(delivery.senderId));
}

type Props = {
  entries: Delivery[];
  rooms: Room[];
  bindings: Binding[];
  refresh: () => Promise<boolean>;
  unavailable: boolean;
  loading: boolean;
};

export function DeliveryJournal({ entries, rooms, bindings, refresh, unavailable, loading }: Props) {
  const { t, i18n } = useTranslation();
  const [unresolvedOnly, setUnresolvedOnly] = useState(false);
  const [action, setAction] = useState<{ id: string; delivered: boolean }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Text>();
  const target = action && entries.find((entry) => entry.id === action.id);
  const date = new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' });
  const selected = entries.filter((entry) => !unresolvedOnly || needsReview(entry))
    .sort((left, right) => right.createdAt - left.createdAt);
  const allowed = action && target && !unavailable && (action.delivered
    ? target.state === 'Uncertain' : canRetry(target, rooms, bindings));
  const roomName = (entry: Delivery) => rooms.find((room) => room.id === entry.roomId)?.name ?? entry.roomId;

  function begin(id: string, delivered: boolean) {
    setError(undefined);
    setAction({ id, delivered });
  }

  async function resolve() {
    if (!allowed || busy || !action) return;
    setBusy(true);
    setError(undefined);
    try {
      await matrix.resolve(action.id, action.delivered);
      setAction(undefined);
    } catch (reason) {
      setError(reason === 'queue_unconfirmed' ? 'uncertain' :
        reason === 'message_unavailable' ? 'deliveryMissingMessage' :
        reason === 'codex_missing' ? 'codexError' : 'deliveryActionError');
    } finally {
      await refresh();
      setBusy(false);
    }
  }

  if (action) return <>
    <h3>{t(action.delivered ? 'deliveryConfirm' : 'deliveryRetry')}</h3>
    {target && <p><strong className="mention">@{target.alias}</strong> · {roomName(target)}</p>}
    <p>{t(action.delivered ? 'deliveryConfirmPrompt' : target?.state === 'Uncertain' ? 'deliveryRetryWarning' : 'deliveryRetryPrompt')}</p>
    {!allowed && <p className="warn" role="status">{t('deliveryActionUnavailable')}</p>}
    {error && <p className="warn" role="alert">{t(error)}</p>}
    <div className="journalControls">
      <button disabled={busy} onClick={() => { setError(undefined); setAction(undefined); }}>{t('cancel')}</button>
      <button className="primary" disabled={!allowed || busy} onClick={() => void resolve()}>{t(action.delivered ? 'deliveryConfirmYes' : 'deliveryRetryYes')}</button>
    </div>
  </>;

  return <>
    <p>{t('deliveryJournalHelp')}</p>
    <div className="journalToolbar">
      <label className="check"><input type="checkbox" checked={unresolvedOnly} onChange={(event) => setUnresolvedOnly(event.target.checked)} />{t('deliveryUnresolvedOnly')}</label>
      <button disabled={loading || busy} onClick={() => void refresh()}>{t('deliveryRefresh')}</button>
    </div>
    {unavailable && <p className="warn" role="alert">{t('deliveryLoadError')}</p>}
    {!selected.length && !unavailable && <p role="status">{t(loading ? 'deliveryLoading' : unresolvedOnly ? 'deliveryNoUnresolved' : 'deliveryEmpty')}</p>}
    <ul className="journalList" aria-busy={loading}>
      {selected.map((entry) => <li className="journalEntry" key={entry.id}>
        <div className="journalHeading"><strong className="mention">@{entry.alias}</strong><time dateTime={new Date(entry.createdAt).toISOString()}>{date.format(entry.createdAt)}</time></div>
        <dl className="journalMeta">
          <dt>{t('deliveryRoom')}</dt><dd>{roomName(entry)}</dd>
          <dt>{t('deliverySender')}</dt><dd>{entry.senderId}</dd>
        </dl>
        <span className={'journalStatus status' + entry.state}>{t(statusText[entry.state])}</span>
        {needsReview(entry) && <div className="journalControls">
          {entry.state === 'Uncertain' && <button className="journalAction" disabled={unavailable || busy} onClick={() => begin(entry.id, true)}>{t('deliveryConfirm')}</button>}
          <button className="journalAction" disabled={unavailable || busy || !canRetry(entry, rooms, bindings)} onClick={() => begin(entry.id, false)}>{t('deliveryRetry')}</button>
        </div>}
      </li>)}
    </ul>
  </>;
}
