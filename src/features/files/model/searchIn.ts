import { sourceText, type Translator } from '../../../i18n/translate';
import { isIndexedVolumeRoot } from '../../../lib/models/volumeNames';

/** What a global search limited to a node searches: a volume (分区 N), a directory or a file. */
export type SearchInKind = 'partition' | 'dir' | 'file';

/**
 * What a global search limited to the node would search, or `null` for a node the volume indexes
 * do not hold: unallocated space and partition gaps (searched as empty space) and Docker container
 * views.
 */
export function searchInKind(node: { id: string; kind: string }): SearchInKind | null {
  if (isIndexedVolumeRoot(node.id)) return 'partition';
  if (node.id.startsWith('diskgap:') || node.id.startsWith('unalloc:') || node.id.startsWith('host-docker:')) return null;
  return node.kind === 'dir' ? 'dir' : node.kind === 'file' ? 'file' : null;
}

/** The menu label of a search limited to `count` nodes, the one of them being of `kind`. */
export function searchInLabel(kind: SearchInKind | null, count: number, tr: Translator = sourceText): string {
  if (count > 1 || !kind) return tr('在勾选的 {0} 项中搜索', { 0: count.toLocaleString() });
  if (kind === 'partition') return tr('在此分区中搜索');
  return kind === 'dir' ? tr('在此目录中搜索') : tr('在此文件中搜索');
}
