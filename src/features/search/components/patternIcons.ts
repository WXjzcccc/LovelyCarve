import { Binary, Regex, Type } from 'lucide-vue-next';
import type { Component } from 'vue';
import type { SearchPatternKind } from '../../../lib/ipc/search';

/** One icon per pattern kind, the same in the query bar, the results and the history. */
export const PATTERN_KIND_ICONS: Readonly<Record<SearchPatternKind, Component>> = { text: Type, regex: Regex, hex: Binary };

/** The icon of a kind as hits name it (`keyword` | `regex` | `hex`). */
export function hitKindIcon(kind: string): Component {
  return kind === 'regex' ? Regex : kind === 'hex' ? Binary : Type;
}
