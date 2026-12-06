import { ref, shallowRef } from 'vue';
import type { ImageId } from '../../../lib/ipc/ids';
import type { TreeScopeItem } from '../model/searchQuery';

/** Nodes of an evidence a search should be limited to, from another page. */
export interface SearchScopeRequest {
  imageId: ImageId;
  items: TreeScopeItem[];
}

// Requests other pages make of the search page, taken when the page shows. The file list asks
// for a search in some of its nodes; the Ctrl+Shift+F shortcut asks for the query input.
const pendingScope = shallowRef<SearchScopeRequest | null>(null);
const pendingFocus = ref(false);

/** The search page takes these nodes as its scope and focuses its input, without searching. */
export function requestSearchScope(imageId: ImageId, items: readonly TreeScopeItem[]) {
  if (items.length) pendingScope.value = { imageId, items: items.map(item => ({ nodeId: item.nodeId, path: item.path })) };
}

/** The search page focuses its query input and selects what it holds. */
export function requestSearchFocus() {
  pendingFocus.value = true;
}

/** The search page's side: the pending requests, each taken once. */
export function useSearchRequests() {
  /** The scope request for this evidence, if one waits. */
  function takeScope(imageId: ImageId): SearchScopeRequest | null {
    const request = pendingScope.value;
    if (!request || request.imageId !== imageId) return null;
    pendingScope.value = null;
    return request;
  }

  /** Whether a focus request waited. */
  function takeFocus(): boolean {
    const pending = pendingFocus.value;
    pendingFocus.value = false;
    return pending;
  }

  return { pendingScope, pendingFocus, takeScope, takeFocus };
}
