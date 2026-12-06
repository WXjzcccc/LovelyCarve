// How the interface names the volumes of an evidence item. The evidence root lists every volume
// side by side as `p<N>` (partition table entries, then the logical volumes, APFS volumes and
// snapshots their containers hold), partition gaps as `gap<N>` and the Docker group as `docker`;
// the interface shows them as 分区 N, 分区间隙 N and Docker. Volume keys stay identifiers.
import { sourceText, type Translator } from '../../i18n/translate';
import type { FsVolume } from '../ipc/fs/types';

/** `N` of a volume name `p<N>`, or `null` for any other name. */
export function volumeNumberOf(name: string): number | null {
  const digits = /^p(\d+)$/.exec(name)?.[1];
  return digits === undefined ? null : Number(digits);
}

/** Whether `id` is the single root entry of a logical source (a folder, an archive, an AD1 image,
 *  a Docker image), which is named after the source and not numbered. */
export function isLogicalRootId(id: string): boolean {
  return ['folder:', 'tar:', 'zip:', 'sevenz:', 'ad1:', 'docker:'].includes(id);
}

/** How the interface names an entry of the evidence root: 分区 N for `p<N>`, 分区间隙 N for `gap<N>`,
 *  Docker for the Docker group; the root of a logical source, and anything else, by its name. */
export function rootEntryLabel(entry: { id: string; name: string }, tr: Translator = sourceText): string {
  if (isLogicalRootId(entry.id)) return entry.name;
  const volume = volumeNumberOf(entry.name);
  if (volume !== null) return tr('分区 {0}', { 0: volume });
  const gap = /^gap(\d+)$/.exec(entry.name)?.[1];
  if (gap !== undefined && entry.id.startsWith('diskgap:')) return tr('分区间隙 {0}', { 0: gap });
  if (entry.name === 'docker' && entry.id === 'host-docker:') return 'Docker';
  return entry.name;
}

/** 分区 N, then the volume's title after a space. */
export function volumeLabel(volume: Pick<FsVolume, 'number' | 'title'>, tr: Translator = sourceText): string {
  const title = volume.title?.trim();
  const number = tr('分区 {0}', { 0: volume.number });
  return title ? `${number} ${title}` : number;
}

/** How the interface names a volume key: by the volume table when it lists the key, 分区 N for a
 *  partition (`part:N`), 根目录 for the root of a logical source, else the key itself. */
export function volumeKeyLabel(key: string, volumes: readonly FsVolume[] | undefined, tr: Translator = sourceText): string {
  const volume = volumes?.find(candidate => candidate.volume_key === key);
  if (volume) return volumeLabel(volume, tr);
  const partition = /^part:(\d+)$/.exec(key)?.[1];
  if (partition !== undefined) return tr('分区 {0}', { 0: partition });
  return key === 'root' ? tr('根目录') : key;
}

/** Whether `id` is the root of a volume with an index of its own: a partition (`part:N`), a logical
 *  volume (`lvm:N:M`) or an APFS volume (`apfs:part:N:I:`). */
export function isIndexedVolumeRoot(id: string): boolean {
  return /^part:\d+$/.test(id) || /^lvm:\d+:\d+$/.test(id) || /^apfs:part:\d+:\d+:$/.test(id);
}

/**
 * The key of the volume whose tree holds node `id`, as far as its form tells: `lvm:N:M` for a node
 * in a logical volume, `apfs:part:N:I:` for one in an APFS volume (`apfs:part:N:I@X:` in one of its
 * snapshots), `part:N` for one in a partition (the free space of a volume group included). `null`
 * for nodes outside any volume.
 */
export function volumeKeyOfNode(id: string): string | null {
  const isNumber = (text: string | undefined) => text !== undefined && /^\d+$/.test(text);
  const apfs = /^apfs:part:(\d+):([^:]+)/.exec(id);
  if (apfs) return `apfs:part:${apfs[1]}:${apfs[2]}:`;
  const fields = id.split(':');
  if (fields[0] === 'unalloc' && fields[1] === 'lvm' && isNumber(fields[2])) return `part:${fields[2]}`;
  for (let index = 0; index < fields.length; index += 1) {
    const field = fields[index];
    if (field === 'lvm' && isNumber(fields[index + 1]) && isNumber(fields[index + 2])) {
      return `lvm:${fields[index + 1]}:${fields[index + 2]}`;
    }
    if ((field === 'part' || field === 'unsupported') && isNumber(fields[index + 1])) return `part:${fields[index + 1]}`;
  }
  return null;
}
