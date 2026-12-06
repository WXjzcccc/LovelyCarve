import { reactive } from 'vue';
import { tr } from '../../../composables/useLocale';
import { pluginTextKey } from '../../../lib/models/pluginText';
import { volumeKeyLabel } from '../../../lib/models/volumeNames';
import { fsVolumes } from '../../../lib/ipc/fs/query';
import type { FsVolume } from '../../../lib/ipc/fs/types';
import type { TimelineRow } from '../../../lib/ipc/timeline';
import { usePluginCatalog } from '../../tasks/api';
import { eventLabel, sourceLabel } from '../model/timelineEvent';

/** Names of timeline events in the interface language. */
export function useEventLabels() {
  const catalog = usePluginCatalog();
  // The volume tables of the evidence the events come from, read once per evidence while this
  // instance lives: a file system event's source is its volume, named 分区 N like the file tree. A
  // table that cannot be read leaves the volume keys as they are.
  const tables = reactive(new Map<string, FsVolume[]>());
  const reading = new Set<string>();
  function volumesOf(imageId: string): FsVolume[] | undefined {
    const table = tables.get(imageId);
    if (table === undefined && imageId && !reading.has(imageId)) {
      reading.add(imageId);
      void fsVolumes({ imageId })
        .then(volumes => { tables.set(imageId, volumes); }, () => { tables.set(imageId, []); })
        .finally(() => reading.delete(imageId));
    }
    return table;
  }

  /** The plugin's name; its id once it is no longer installed. */
  function pluginName(id: string): string {
    const installed = catalog.packages.value.find(item => item.id === id);
    return installed ? catalog.text(id, pluginTextKey.plugin(), installed.name) : id;
  }

  /** A source of events of the evidence `imageId`: a plugin by its name, a volume as 分区 N. */
  function sourceName(fromApp: string, imageId: string): string {
    if (catalog.packages.value.some(item => item.id === fromApp)) return pluginName(fromApp);
    return fromApp.includes(':') || fromApp === 'root' ? volumeKeyLabel(fromApp, volumesOf(imageId), tr) : fromApp;
  }

  return {
    pluginName,
    sourceName,
    eventOf: (row: TimelineRow) => eventLabel(row, tr),
    sourceOf: (row: TimelineRow) => sourceLabel(row, pluginName, tr, volumesOf(row.eid)),
  };
}
