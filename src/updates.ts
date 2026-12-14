import { openUrl } from '@tauri-apps/plugin-opener';
import { isTauri } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { isAndroid, isDesktop } from './bridge';

const releases = 'https://github.com/Dizory/parley/releases';

export async function openReleases(): Promise<void> {
  if (isTauri()) await openUrl(releases);
  else window.open(releases, '_blank', 'noopener,noreferrer');
}

export async function check(install: boolean): Promise<string|null> {
  if (isAndroid && isTauri()) {
    const response = await fetch('https://api.github.com/repos/Dizory/parley/releases/latest', {
      credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(15000)
    });
    if (!response.ok) throw new Error('release_unavailable');
    const data = await response.json();
    const next = String(data.tag_name).replace(/^v/, '');
    if (!/^\d+\.\d+\.\d+$/.test(next)) throw new Error('bad_version');
    const version = (await getVersion()).split('.').map(Number);
    const delta = next.split('.').map((part,i) => Number(part)-version[i]).find(n => n !== 0);
    if (!delta || delta < 0 || !data.assets?.some((a: {name: string}) => a.name.endsWith('.apk'))) return null;
    if (install) await openReleases();
    return next;
  }
  if (!isDesktop) throw new Error('desktop_only');
  const updater = await import('@tauri-apps/plugin-updater');
  const update = await updater.check({timeout: 15000});
  if (!update) return null;
  try {
    if (install) {
      await update.downloadAndInstall();
      const { relaunch } = await import('@tauri-apps/plugin-process');
      await relaunch();
    }
    return update.version;
  } finally { await update.close(); }
}
