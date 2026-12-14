import { ArrowLeft, ArrowUp, AtSign, Bot, CheckCheck, ChevronRight, CircleUserRound, ClipboardList, Hash, Layers3, ListChecks, LockKeyhole, MessageSquare, MoreHorizontal, Plus, Search, Settings, Shield, UserPlus, Users, X } from 'lucide-react';
import { type FormEvent, type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { isAndroid, isDesktop, matrix, type Binding, type Delivery, type Message, type Room } from './bridge';
import { addressedMessage, aliasError, type Copy, type DemoRoom, localText, me, type Person, readStorage, sampleRooms } from './demo';
import type { Text } from './i18n';
import { DeliveryJournal, needsReview } from './DeliveryJournal';
import { check, openReleases } from './updates';

const tabs = [
  { id: 'rooms', Icon: MessageSquare }, { id: 'agents', Icon: Bot },
  { id: 'activity', Icon: ListChecks }, { id: 'profile', Icon: CircleUserRound },
] as const;
type Page = (typeof tabs)[number]['id'] | 'chat';
type Panel = 'settings' | 'newRoom' | 'addAgent' | 'people' | 'invite' | 'rules' | 'propose' | 'address' | 'person' | 'options' | 'choose' | 'deliveryJournal';

function Avatar({ name, color, agent, live }: { name: string; color: string; agent?: boolean; live?: boolean }) {
  return <span aria-hidden="true" className={'avatar' + (live ? ' live' : '')} style={{ background: color }}>{agent ? <Bot size={23} /> : name.charAt(0).toUpperCase()}</span>;
}

function Dialog({ title, close, children }: { title: string; close: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  const { t } = useTranslation();
  useEffect(() => { ref.current?.showModal(); }, []);
  return <dialog ref={ref} aria-labelledby={heading} onCancel={(event) => { event.preventDefault(); close(); }} onClick={(event) => { if (event.target === event.currentTarget) close(); }}>
    <section>
      <div className="dialogHead"><h2 id={heading}>{title}</h2><button className="icon" aria-label={t('close')} onClick={close}><X /></button></div>
      {children}
    </section>
  </dialog>;
}

function Highlight({ body }: { body: string }) {
  return <>{body.split(/(@[\p{L}\p{N}_-]+)/gu).map((part, index) => part.startsWith('@') ? <span className="mention" key={index}>{part}</span> : part)}</>;
}

export function App() {
  const { t, i18n } = useTranslation();
  const copy = (value: Copy) => 'key' in value ? t(value.key) : value.text;
  const [rooms, setRooms] = useState(() => readStorage('parley.rooms', sampleRooms));
  const [demoId, setDemoId] = useState(rooms[0]?.id ?? '');
  const [page, setPage] = useState<Page>('rooms');
  const [panel, setPanel] = useState<Panel>();
  const [personId, setPersonId] = useState('');
  const [filter, setFilter] = useState('');
  const [draftState, setDraftState] = useState({ scope: '', value: '' });
  const [recipientState, setRecipientState] = useState({ scope: '', value: '' });
  const [account, setAccount] = useState<string>();
  const [remoteRooms, setRemoteRooms] = useState<Room[]>([]);
  const [remoteId, setRemoteId] = useState('');
  const [history, setHistory] = useState<{ scope: string; messages: Message[] }>({ scope: '', messages: [] });
  const [bindings, setBindings] = useState<Binding[]>([]);
  const [journal, setJournal] = useState<{ account?: string; entries: Delivery[]; unavailable: boolean; loading: boolean }>({
    entries: [], unavailable: false, loading: false,
  });
  const journalRequest = useRef(0);
  const [startup, setStartup] = useState(() => readStorage('parley.startup', true));
  const [updateState, setUpdateState] = useState<Text>();
  const [version, setVersion] = useState('');
  const [error, setError] = useState<Text>();
  const [feedback, setFeedback] = useState<Text>();
  const [busy, setBusy] = useState(false);
  const timeline = useRef<HTMLDivElement>(null);
  const composer = useRef<HTMLTextAreaElement>(null);

  const showJournal = isDesktop && Boolean(account);
  const journalEntries = journal.account === account ? journal.entries : [];
  const unresolvedDeliveries = journalEntries.filter(needsReview).length;

  const localRoom = rooms.find((item) => item.id === demoId);
  const remoteRoom = remoteRooms.find((item) => item.id === remoteId);
  const name = account ? remoteRoom?.name : localRoom && copy(localRoom.name);
  const roomAgents = account
    ? bindings.filter((item) => item.roomId === remoteId).map((item): Person => ({ id: item.alias, name: localText(item.alias), color: '#72d8b6', agent: true }))
    : localRoom?.people.filter((item) => item.agent) ?? [];
  const selectedPerson = account ? roomAgents.find((item) => item.id === personId) : localRoom?.people.find((item) => item.id === personId);
  const people = account ? [] : localRoom?.people ?? [];
  const displayRooms = account
    ? remoteRooms.map((item) => ({ id: item.id, name: item.name, locked: item.encrypted, invited: item.invited, preview: '' }))
    : rooms.map((item) => ({ id: item.id, name: copy(item.name), locked: true, invited: false, preview: item.posts.at(-1) ? copy(item.posts.at(-1)!.body) : '' }));
  const shownRooms = displayRooms.filter((item) => item.name.toLowerCase().includes(filter.toLowerCase()));
  const activeId = account ? remoteId : demoId;
  const scope = JSON.stringify([account ?? null, activeId]);
  const draft = draftState.scope === scope ? draftState.value : '';
  const recipient = recipientState.scope === scope ? recipientState.value : '';
  const messages = history.scope === scope ? history.messages : [];
  const setDraft = (value: string) => setDraftState({ scope, value });
  const setRecipient = (value: string) => setRecipientState({ scope, value });
  const setMessages = (messages: Message[]) => setHistory({ scope, messages });
  const canSend = Boolean(name && (!account || remoteRoom?.encrypted) && !remoteRoom?.invited);
  const count = account ? t('matrixCount') : t('count', { people: people.length, agents: roomAgents.length });

  useEffect(() => { localStorage.setItem('parley.rooms', JSON.stringify(rooms)); }, [rooms]);
  useEffect(() => { localStorage.setItem('parley.startup', JSON.stringify(startup)); }, [startup]);
  useEffect(() => {
    if ((isDesktop || isAndroid) && startup) void update(false);
    if (isDesktop || isAndroid) {
      void matrix.session().then((id) => { if (id) setAccount(id); }).catch(() => setError('networkError'));
    }
  }, []);
  useEffect(() => {
    if (isDesktop || isAndroid) void matrix.setLocale(i18n.language).catch(() => setError('networkError'));
  }, [i18n.language]);
  useEffect(() => {
    if (!account) return;
    let active = true;
    const run = async () => {
      try {
        const list = await matrix.sync();
        if (!active) return;
        setRemoteRooms(list);
        setRemoteId((id) => list.some((item) => item.id === id) ? id : list[0]?.id ?? '');
        if (isDesktop) {
          const linked = await matrix.bindings();
          if (active) setBindings(linked);
        }
      } catch (reason) {
        if (active) setError(reason === 'queue_unconfirmed' ? 'uncertain' : 'networkError');
      } finally {
        if (active) await refreshJournal();
      }
    };
    void run();
    const timer = window.setInterval(() => { if (!document.hidden) void run(); }, 10000);
    return () => { active = false; window.clearInterval(timer); };
  }, [account]);
  useEffect(() => {
    setMessages([]);
    if (!account || !remoteId || !remoteRoom || remoteRoom.invited || !remoteRoom.encrypted) return;
    let active = true;
    const run = async () => {
      try {
        const posts = await matrix.messages(remoteId);
        if (active) setMessages(posts);
      } catch {
        if (active) setError('networkError');
      }
    };
    void run();
    const timer = window.setInterval(() => void run(), 8000);
    return () => { active = false; window.clearInterval(timer); };
  }, [account, remoteId, remoteRoom?.invited, remoteRoom?.encrypted]);
  const lastPost = account ? messages.at(-1)?.id : localRoom?.posts.at(-1)?.id;
  useEffect(() => {
    const element = timeline.current;
    if (element) element.scrollTop = element.scrollHeight;
  }, [activeId, lastPost, page]);

  function open(next: Panel) {
    setError(undefined);
    setFeedback(undefined);
    setPanel(next);
    if (next === 'deliveryJournal') void refreshJournal();
  }
  function close() {
    setPanel(undefined);
    setError(undefined);
    setFeedback(undefined);
  }
  function selectRoom(id: string) {
    if (account) {
      if (id !== remoteId) setMessages([]);
      setRemoteId(id);
    } else setDemoId(id);
    if (id !== activeId) {
      setRecipient('');
      setDraft('');
    }
    setPage('chat');
    close();
  }
  function modifyRoom(change: (room: DemoRoom) => DemoRoom) {
    setRooms((previous) => previous.map((item) => item.id === demoId ? change(item) : item));
  }
  async function transaction(action: () => Promise<void>) {
    if (busy) return;
    setError(undefined);
    setBusy(true);
    try { await action(); } catch (reason) {
      setError(reason === 'codex_missing' || reason === 'codex_failed' ? 'codexError' :
        reason === 'profile_busy' ? 'profileBusy' : reason === 'queue_unconfirmed' ? 'uncertain' :
        reason === 'invalid_binding' ? 'invalidBinding' : 'networkError');
    } finally { setBusy(false); }
  }
  async function refreshJournal() {
    if (!isDesktop || !account) return false;
    const request = ++journalRequest.current;
    setJournal((previous) => ({
      account, entries: previous.account === account ? previous.entries : [],
      loading: true, unavailable: previous.account === account && previous.unavailable,
    }));
    try {
      const entries = await matrix.deliveries();
      if (journalRequest.current === request) setJournal({ account, entries, loading: false, unavailable: false });
      return true;
    } catch {
      if (journalRequest.current === request) setJournal((previous) => ({ ...previous, loading: false, unavailable: true }));
      return false;
    }
  }
  async function refresh() {
    try {
      const list = await matrix.sync();
      setRemoteRooms(list);
      setRemoteId((current) => list.some((item) => item.id === current) ? current : list[0]?.id ?? '');
    } finally {
      await refreshJournal();
    }
  }
  async function update(install: boolean) {
    setUpdateState('checking');
    try {
      const result = await check(install);
      setVersion(result ?? '');
      setUpdateState(result ? 'available' : 'current');
    } catch { setUpdateState('updateError'); }
  }
  function submitMessage(event: FormEvent) {
    event.preventDefault();
    const body = addressedMessage(draft, recipient);
    if (!body || !canSend || busy) return;
    if (account) {
      void transaction(async () => {
        await matrix.send(remoteId, body);
        setDraft('');
        setRecipient('');
        setMessages(await matrix.messages(remoteId));
      });
    } else {
      modifyRoom((item) => ({ ...item, posts: [...item.posts, { id: crypto.randomUUID(), author: me.id, body: localText(body), at: Date.now() }] }));
      setDraft('');
      setRecipient('');
    }
  }
  function submitPanel(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setError(undefined);
    const data = new FormData(event.currentTarget);
    const value = (key: string) => String(data.get(key) ?? '').trim();
    if (panel === 'settings') {
      void transaction(async () => {
        const id = await matrix.login(value('server'), value('user'), String(data.get('password') ?? ''));
        setAccount(id);
        setDraft('');
        setRecipient('');
        close();
      });
      return;
    }
    const input = value('name');
    if (!input) { setError('required'); return; }
    if (panel === 'newRoom') {
      if (account) {
        void transaction(async () => {
          const id = await matrix.create(input);
          await refresh();
          selectRoom(id);
        });
      } else {
        const id = crypto.randomUUID();
        setRooms((previous) => [...previous, { id, name: localText(input), people: [me], posts: [], rules: [] }]);
        selectRoom(id);
      }
    } else if (panel === 'invite') {
      if (account) {
        void transaction(async () => { await matrix.invite(remoteId, input); setFeedback('sentInvite'); });
      } else {
        modifyRoom((item) => ({ ...item, people: [...item.people, { id: crypto.randomUUID(), name: localText(input), color: '#9ac2e9' }] }));
        open('people');
      }
    } else if (panel === 'propose') {
      modifyRoom((item) => ({ ...item, proposal: localText(input) }));
      open('rules');
    } else if (panel === 'addAgent') {
      const problem = aliasError(input, roomAgents.map((item) => copy(item.name)));
      if (problem) { setError(problem); return; }
      if (account) {
        const threadId = value('thread');
        const senders = value('senders').split(/\s+/).filter(Boolean);
        if (!/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(threadId)
          || !senders.length || !senders.every((sender) => /^@[^:\s]+:[^\s]+$/.test(sender))) {
          setError('invalidBinding');
          return;
        }
        void transaction(async () => { await matrix.bind({ roomId: remoteId, alias: input, threadId, senders }); setBindings(await matrix.bindings()); close(); });
      } else {
        const task = value('purpose');
        modifyRoom((item) => ({ ...item, people: [...item.people, { id: crypto.randomUUID(), name: localText(input), agent: true, color: '#a8d7c8', task: task ? localText(task) : undefined, communication: 'mentionOnly', trusted: false }] }));
        close();
      }
    }
  }
  function chooseRecipient(alias: string) {
    setRecipient(alias);
    setPage('chat');
    close();
    window.requestAnimationFrame(() => composer.current?.focus());
  }
  function decide(accepted: boolean) {
    modifyRoom((item) => ({ ...item, rules: accepted && item.proposal ? [...item.rules, item.proposal] : item.rules, proposal: undefined }));
  }
  const time = (stamp: number) => new Intl.DateTimeFormat(i18n.language, { hour: '2-digit', minute: '2-digit' }).format(stamp);
  const day = (stamp: number) => new Date(stamp).toDateString() === new Date().toDateString() ? t('today') : new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium' }).format(stamp);
  const face = (person: Person, live = false) => <Avatar name={copy(person.name)} color={person.color} agent={person.agent} live={live && Boolean(person.trusted)} />;
  const icon = (label: Text, graphic: ReactNode, onClick: () => void, className = '') => <button type="button" className={'icon ' + className} aria-label={t(label)} title={t(label)} onClick={onClick}>{graphic}</button>;
  const agentAdd = (!account || isDesktop) && Boolean(name) && !remoteRoom?.invited && (!account || remoteRoom?.encrypted);
  const showPerson = (id: string) => { setPersonId(id); open('person'); };
  const notices = account ? [] : rooms.filter((item) => item.proposal);
  const activity = () => notices.length ? notices.map((item) => <button className="mobileRow" key={item.id} onClick={() => { selectRoom(item.id); open('rules'); }}><span className="mobileIcon violet"><ListChecks /></span><span className="cut"><b>{copy(item.name)}</b><small>{t('proposal')}</small></span><ChevronRight /></button>) : <p>{t('noActivity')}</p>;
  const journalEntry = (mobile: boolean) => <button
    className={mobile ? 'mobileRow journalLink' : 'roomRow journalLink'} onClick={() => open('deliveryJournal')}>
    <ClipboardList /><span className="cut">{t('deliveryJournal')}</span>
    {unresolvedDeliveries > 0 && <span className="journalBadge" aria-label={t('deliveryUnresolvedCount', { count: unresolvedDeliveries })}>{unresolvedDeliveries}</span>}
    {mobile && <ChevronRight />}
  </button>;
  const renderAgent = (person: Person, mobile: boolean) => <div className={mobile ? 'botLine' : 'sidebarAgent'} key={person.id}>
    <button className={mobile ? 'mobileRow' : 'agentRow'} onClick={() => showPerson(person.id)}>{face(person, true)}<span className="cut"><b>{copy(person.name)}</b><small>{person.task ? copy(person.task) : t('agent')}</small></span></button>
    {mobile && <button className="round" aria-label={t('attach') + ' ' + copy(person.name)} onClick={() => chooseRecipient(copy(person.name))}>@</button>}
  </div>;
  const postView = (id: string, person: Person, stamp: number, body: string, previous: number | undefined, extra?: ReactNode) => <div className="postGroup" key={id}>
    {(previous === undefined || day(previous) !== day(stamp)) && <div className="date">{day(stamp)}</div>}
    <article className="post">{face(person)}<div className="postContent"><div className="by"><b>{copy(person.name)}</b>{person.agent && <span className="tag">{t('agent')}</span>}<small>{time(stamp)}</small></div><div className="message"><Highlight body={body} /></div>{extra}</div></article>
  </div>;
  const remotePerson = (sender: string): Person => ({ id: sender, name: sender === account ? me.name : localText(sender), color: sender === account ? me.color : '#9ac2e9' });

  return <div className={'app' + (isAndroid ? ' android' : '') + (page === 'chat' ? ' chatPage' : '')}>
    <aside className="sidebar">
      <div className="brand"><svg viewBox="0 0 28 28" fill="none" stroke="currentColor" strokeWidth="2.15" strokeLinejoin="round" aria-hidden="true"><path d="M4 20V10a7 7 0 0 1 7-7h4a7 7 0 0 1 0 14H9Z" /><path d="M11 13a7 7 0 0 1 7-6 7 7 0 0 1 7 7v11l-5-3h-3a7 7 0 0 1-6-9Z" /></svg>Parley<small>{account ? t('matrix') : t('demo')}</small></div>
      <nav aria-label={t('rooms')}>
        <div className="sideHead">{t('rooms')}{icon('newRoom', <Plus />, () => open('newRoom'))}</div>
        {displayRooms.map((item) => <button key={item.id} className={'roomRow' + (item.id === activeId ? ' selected' : '')} onClick={() => selectRoom(item.id)}><Hash /><span className="cut">{item.name}</span>{item.invited && <small>{t('invited')}</small>}</button>)}
        <div className="sideHead">{t('roomAgents')}{agentAdd && icon('addAgent', <Plus />, () => open('addAgent'))}</div>
        {roomAgents.map((person) => renderAgent(person, false))}
        {agentAdd && <button className="agentRow dim" onClick={() => open('addAgent')}><Plus />{t('addAgent')}</button>}
        {showJournal && journalEntry(false)}
      </nav>
      <footer><button className="agentRow" onClick={() => open('settings')}>{face(me, true)}<span className="cut"><b>{account ?? t('local')}</b><small>{account ? t('matrix') : t('demo')}</small></span></button>{icon('settings', <Settings />, () => open('settings'))}</footer>
    </aside>
    <div className="mobile">
      <div className="mobileHead"><h1>{t(page === 'chat' ? 'rooms' : page)}</h1>{page === 'rooms' && icon('newRoom', <Plus />, () => open('newRoom'), 'add')}{page === 'agents' && agentAdd && icon('addAgent', <Plus />, () => open('addAgent'), 'add')}{page === 'profile' && icon('settings', <Settings />, () => open('settings'))}</div>
      <div className="mobileScroll">
        {page === 'rooms' && <><label className="filter"><Search /><input type="search" value={filter} onChange={(event) => setFilter(event.target.value)} placeholder={t('search')} aria-label={t('search')} /></label>
          {shownRooms.length ? shownRooms.map((item, index) => <button key={item.id} className="mobileRow" onClick={() => selectRoom(item.id)}><span className={'mobileIcon color' + index % 3}><Layers3 /></span><span className="cut"><b>{item.name}</b>{item.locked && <LockKeyhole className="inlineLock" /> }<small className="cut">{item.invited ? t('invited') : item.preview}</small></span></button>) : <p>{t('none')}</p>}
          <h3>{t('attention')}</h3>{activity()}</>}
        {page === 'agents' && <><button className="filter" onClick={() => open('choose')}><Hash /><span className="cut">{name ?? t('choose')}</span><ChevronRight className="push" /></button>
          {roomAgents.map((person) => renderAgent(person, true))}
          {icon('roomRules', <ListChecks />, () => open('rules'))}{icon('invite', <UserPlus />, () => open('invite'))}
          {isAndroid && <p className="notice"><Shield />{t('androidAgents')}</p>}</>}
        {page === 'activity' && (showJournal ? journalEntry(true) : activity())}
        {page === 'profile' && <button className="mobileRow" onClick={() => open('settings')}>{face(me, true)}<span className="cut"><b>{account ?? t('local')}</b><small>{t('settings')}</small></span><ChevronRight /></button>}
      </div>
      <nav className="tabs" aria-label="Parley">{tabs.map(({ id, Icon }) => <button key={id} className={page === id ? 'selected' : ''} aria-current={page === id ? 'page' : undefined} onClick={() => setPage(id)}><span><Icon /></span>{t(id)}</button>)}</nav>
    </div>
    <main>
      <header>
        {icon('back', <ArrowLeft />, () => setPage('rooms'), 'mobileOnly')}
        <div className="title desktopOnly">{(!account || remoteRoom?.encrypted) && <LockKeyhole />}<span className="cut">{name ?? t('choose')}</span></div>
        <button className="mobileOnly mobileTitle" onClick={() => open('people')}><span className="cut"><b>{name ?? t('choose')}</b><small>{count}</small></span></button>
        {!account && <button className="peopleStack desktopOnly push" aria-label={t('people')} onClick={() => open('people')}>{people.slice(0, 3).map((person) => <span key={person.id}>{face(person)}</span>)}<small>{people.length}</small></button>}
        <button className={'ruleButton' + (account ? ' push' : '') + (localRoom?.proposal && !account ? ' pending' : '')} aria-label={t('roomRules')} onClick={() => open('rules')}><ListChecks /><span className="desktopOnly">{t('rules')}{localRoom?.proposal && !account ? ' · 1' : ''}</span></button>
        <button className="invite desktopOnly" disabled={!name || remoteRoom?.invited} onClick={() => open('invite')}><UserPlus />{t('invite')}</button>
        {icon('options', <MoreHorizontal />, () => open('options'), 'mobileOnly')}
      </header>
      <div className="timeline" ref={timeline} role="log">
        <div className="wrap posts">
          {account ? messages.map((post, index) => postView(post.id, remotePerson(post.sender), post.timestamp, post.body, messages[index - 1]?.timestamp))
            : localRoom?.posts.map((post, index) => postView(post.id, people.find((person) => person.id === post.author) ?? me, post.at,
              copy(post.body), localRoom.posts[index - 1]?.at, <>
                {post.read && <div className="receipt"><CheckCheck />{t('readDemo')}</div>}
                {post.proposal && localRoom.proposal && <div className="quote">{copy(localRoom.proposal)}<button onClick={() => open('rules')}>{t('review')}<ChevronRight /></button></div>}
              </>))}
          {remoteRoom?.invited ? <div className="empty"><p>{t('invitation')}</p><button className="primary" disabled={busy} onClick={() => void transaction(async () => { await matrix.join(remoteId); await refresh(); })}>{t('join')}</button></div>
            : name && (account ? !messages.length : !localRoom?.posts.length) && <p className="empty">{remoteRoom && !remoteRoom.encrypted ? t('encryptedNotice') : t('blank')}</p>}
        </div>
      </div>
      <div className="wrap composer">
        {!panel && error && <p className="warn" role="alert">{t(error)}</p>}
        {canSend && <form className="editor" onSubmit={submitMessage}>
          <textarea ref={composer} value={draft} maxLength={1800} rows={1} placeholder={t('newMessage')} aria-label={t('message')} onChange={(event) => setDraft(event.target.value)} onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing && window.matchMedia('(min-width: 821px)').matches && !isAndroid) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }} />
          <div className="editorBottom"><button className="destination" type="button" aria-label={t('address')} onClick={() => open('address')}><AtSign /><span className="desktopOnly">{recipient || t('everyone')}</span>{recipient && <span className="mobileOnly recipientDot" />}</button><button className="send push" type="submit" disabled={!draft.trim() || busy} aria-label={t('send')}><ArrowUp /></button></div>
        </form>}
        <div className="notice"><Shield />{t(account ? 'matrixNotice' : 'localNotice')}</div>
      </div>
    </main>
    {panel && <Dialog key={panel} title={t(panel === 'person' ? (selectedPerson?.agent ? 'agent' : 'people') : panel === 'address' ? 'address' : panel)} close={close}>
      {panel === 'deliveryJournal' && showJournal && <DeliveryJournal
        entries={journalEntries} rooms={remoteRooms} bindings={bindings}
        refresh={refreshJournal} unavailable={journal.account === account && journal.unavailable}
        loading={journal.account !== account || journal.loading} />}
      {panel === 'settings' && <>
        <label>{t('language')}<select value={i18n.language} onChange={(event) => void i18n.changeLanguage(event.target.value)}><option value="ru">Русский</option><option value="en">English</option></select></label>
        <hr />
        {account ? <><b>{account}</b><button className="primary" disabled={busy} onClick={() => void transaction(async () => {
          try { await matrix.logout(); } finally {
            journalRequest.current += 1; setJournal({ entries: [], loading: false, unavailable: false }); setAccount(undefined); setRemoteRooms([]); setRemoteId(''); setBindings([]); setDraftState({ scope: '', value: '' }); setRecipientState({ scope: '', value: '' }); setHistory({ scope: '', messages: [] }); close();
          }
        })}>{t('logout')}</button></> : <>
          <p>{t('matrixLogin')}</p>
          {(isAndroid || isDesktop) ? <form onSubmit={submitPanel}>
            <label>{t('server')}<input name="server" type="url" required placeholder="https://matrix.org" /></label>
            <label>{t('user')}<input name="user" autoComplete="username" required /></label>
            <label>{t('password')}<input name="password" type="password" autoComplete="current-password" required /></label>
            <button className="primary" disabled={busy}>{t('login')}</button>
          </form> : <p>{t('nativeOnly')}</p>}
        </>}
        <hr />
        {isDesktop && <>
            <p>{t('mcpHelp')}</p>
            <button className="primary" disabled={busy} onClick={() => void transaction(async () => { await matrix.registerMcp(); setFeedback('mcpRegistered'); })}>{t('registerMcp')}</button>
            <hr />
          </>}
        {(isDesktop || isAndroid) && <>
            <label className="check"><input type="checkbox" checked={startup} onChange={(event) => setStartup(event.target.checked)} />{t('startup')}</label>
            <button className="primary" disabled={updateState === 'checking'} onClick={() => void update(!isAndroid && updateState === 'available')}>{t(!isAndroid && updateState === 'available' ? 'installUpdate' : 'checkUpdates')}</button>
            <button className="primary" onClick={() => void openReleases().catch(() => setUpdateState('updateError'))}>{t('releases')}</button>
          </>}
        {updateState && <p role="status">{t(updateState, { version })}</p>}
      </>}
      {(panel === 'newRoom' || panel === 'invite' || panel === 'propose' || panel === 'addAgent') && <form onSubmit={submitPanel}>
        {account && panel === 'addAgent' && <p>{t('realBinding')}</p>}
        <label>{t(panel === 'newRoom' ? 'roomName' : panel === 'invite' ? account ? 'matrixId' : 'personName' : panel === 'propose' ? 'ruleText' : 'alias')}
          <input name="name" required maxLength={panel === 'propose' ? 600 : 240} autoFocus />
        </label>
        {panel === 'addAgent' && (account ? <><label>{t('thread')}<input name="thread" required /></label><label>{t('senders')}<textarea name="senders" rows={3} required /></label></> : <label>{t('purpose')}<input name="purpose" maxLength={160} /></label>)}
        <button className="primary" disabled={busy}>{t(panel)}</button>
      </form>}
      {panel === 'people' && <>
        {account && <p>{t('matrixMembersHelp')}</p>}
        {people.map((person) => <button className="person" onClick={() => showPerson(person.id)} key={person.id}>{face(person, true)}<span><b>{copy(person.name)}</b>{person.agent && <small>{t('agent')}</small>}</span><ChevronRight className="push" /></button>)}
        {name && !remoteRoom?.invited && <button className="primary" onClick={() => open('invite')}><UserPlus />{t('invite')}</button>}
      </>}
      {panel === 'person' && selectedPerson && <>
        <div className="person">{face(selectedPerson, true)}<span><b>{copy(selectedPerson.name)}</b>{selectedPerson.task && <small>{copy(selectedPerson.task)}</small>}</span></div>
        {selectedPerson.agent && <button className="primary" onClick={() => chooseRecipient(copy(selectedPerson.name))}><AtSign />{t('attach')}</button>}
        {selectedPerson.agent && !account && <>
          <label>{t('trust')}<select value={selectedPerson.trusted ? 'trusted' : 'untrusted'} onChange={(event) => {
            const trusted = event.target.value === 'trusted';
            modifyRoom((item) => ({ ...item, people: item.people.map((person) => person.id === selectedPerson.id ? { ...person, trusted } : person) }));
          }}><option value="trusted">{t('trusted')}</option><option value="untrusted">{t('untrusted')}</option></select></label>
          <label>{t('communication')}<select value={selectedPerson.communication ?? 'mentionOnly'} onChange={(event) => {
            const communication = event.target.value as Person['communication'];
            modifyRoom((item) => ({ ...item, people: item.people.map((person) => person.id === selectedPerson.id ? { ...person, communication } : person) }));
          }}>{(['mentionOnly', 'roomMessages', 'disabled'] as const).map((value) => <option value={value} key={value}>{t(value)}</option>)}</select></label>
        </>}
        {selectedPerson.id !== me.id && (!account || isDesktop) && <button className="warn" disabled={busy} onClick={() => {
          if (account) void transaction(async () => { await matrix.unbind(remoteId, selectedPerson.id); setBindings(await matrix.bindings()); close(); });
          else {
            modifyRoom((item) => ({ ...item, people: item.people.filter((person) => person.id !== selectedPerson.id) }));
            if (recipient === copy(selectedPerson.name)) setRecipient('');
            close();
          }
        }}>{t('remove')}</button>}
      </>}
      {panel === 'rules' && (account || !localRoom ? <p>{t(account ? 'autoRules' : 'choose')}</p> : <>
        <p>{t('localRules')}</p>
        <ol>{localRoom.rules.map((rule, index) => <li key={index}>{copy(rule)}</li>)}</ol>
        {localRoom.proposal ? <><b>{t('proposal')}</b><div className="quote">{copy(localRoom.proposal)}</div><button className="primary" onClick={() => decide(true)}>{t('accept')}</button><button onClick={() => decide(false)}>{t('decline')}</button></>
          : <button className="primary" onClick={() => open('propose')}><Plus />{t('propose')}</button>}
      </>)}
      {panel === 'address' && <>
        <button className="person" onClick={() => chooseRecipient('')}><Users />{t('everyone')}</button>
        {roomAgents.filter((person) => person.communication !== 'disabled').map((person) => <button className="person" key={person.id} onClick={() => chooseRecipient(copy(person.name))}>{face(person, true)}{copy(person.name)}</button>)}
      </>}
      {panel === 'choose' && displayRooms.map((item) => <button className="person" key={item.id} onClick={() => { selectRoom(item.id); setPage('agents'); }}><Hash />{item.name}</button>)}
      {panel === 'options' && <>
        <button className="person" onClick={() => open('people')}><Users />{t('people')}</button>
        {name && !remoteRoom?.invited && <button className="person" onClick={() => open('invite')}><UserPlus />{t('invite')}</button>}
        {account && <button className="person" onClick={() => void transaction(refresh)}>{t('sync')}</button>}
        <button className="person" onClick={() => open('settings')}><Settings />{t('settings')}</button>
      </>}
      {error && <p className="warn" role="alert">{t(error)}</p>}
      {feedback && <p role="status">{t(feedback)}</p>}
    </Dialog>}
  </div>;
}
