import { sourceText, type Translator } from '../../../i18n/translate';
import type { SearchPattern, SearchPreset } from '../../../lib/ipc/search';
import { formatPatternLines, parsePatternLines, patternKey } from './searchQuery';

// Search presets as the preset list shows them: grouped, filtered, checked against the query, and
// edited as text, one pattern a line.

export interface PresetGroup {
  name: string;
  builtin: boolean;
  presets: SearchPreset[];
}

/** The built-in groups in their order, then the user's presets by group (unnamed: 我的预设). */
export function presetGroups(presets: readonly SearchPreset[], tr: Translator = sourceText): PresetGroup[] {
  const groups: PresetGroup[] = [];
  for (const preset of presets) {
    const name = preset.builtin ? preset.group : preset.group.trim() || tr('我的预设');
    let group = groups.find(item => item.builtin === preset.builtin && item.name === name);
    if (!group) {
      group = { name, builtin: preset.builtin, presets: [] };
      groups.push(group);
    }
    group.presets.push(preset);
  }
  return groups;
}

/** The groups with only the presets whose name, group or patterns hold `needle` (case aside). */
export function filterPresetGroups(groups: readonly PresetGroup[], needle: string): PresetGroup[] {
  const text = needle.trim().toLowerCase();
  if (!text) return [...groups];
  return groups
    .map(group => ({
      ...group,
      presets: group.presets.filter(preset =>
        [preset.name, group.name, ...preset.patterns.map(pattern => pattern.text)].some(value => value.toLowerCase().includes(text)),
      ),
    }))
    .filter(group => group.presets.length > 0);
}

/** Whether every pattern of a preset is in `patterns`. */
export function presetChecked(preset: SearchPreset, patterns: readonly SearchPattern[]): boolean {
  const present = new Set(patterns.map(pattern => patternKey(pattern)));
  return preset.patterns.length > 0 && preset.patterns.every(pattern => present.has(patternKey(pattern)));
}

/** `patterns` without those of a preset. */
export function withoutPreset(patterns: readonly SearchPattern[], preset: SearchPreset): SearchPattern[] {
  const owned = new Set(preset.patterns.map(pattern => patternKey(pattern)));
  return patterns.filter(pattern => !owned.has(patternKey(pattern)));
}

/** A preset's patterns as the editor shows them, one a line. */
export function presetText(preset: Pick<SearchPreset, 'patterns'>): string {
  return formatPatternLines(preset.patterns);
}

/**
 * The patterns of the editor's text: one a line (see `parsePatternLines`); a line that is one of
 * `original` keeps its preset name.
 */
export function presetPatternsOfText(text: string, original: readonly SearchPattern[] = []): SearchPattern[] {
  const labels = new Map(original.filter(pattern => pattern.label).map(pattern => [patternKey(pattern), pattern.label]));
  return parsePatternLines(text, 'text').map(pattern => {
    const label = labels.get(patternKey(pattern));
    return label ? { ...pattern, label } : pattern;
  });
}

/** A new user preset of `patterns`, or a copy of another preset. */
export function draftPreset(patterns: readonly SearchPattern[], name = '', group = ''): SearchPreset {
  return { id: '', name, group, patterns: patterns.map(pattern => ({ ...pattern })), builtin: false };
}
