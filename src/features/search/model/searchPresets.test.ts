import { describe, expect, it } from 'vitest';
import type { SearchPreset } from '../../../lib/ipc/search';
import { draftPreset, filterPresetGroups, presetChecked, presetGroups, presetPatternsOfText, presetText, withoutPreset } from './searchPresets';

const phone: SearchPreset = { id: 'mobile-cn', name: '手机号', group: '个人信息', builtin: true, patterns: [{ kind: 'regex', text: '1[3-9][0-9]{9}', label: '手机号' }] };
const words: SearchPreset = { id: 'password-words', name: '口令关键词', group: '凭据', builtin: true, patterns: [{ kind: 'text', text: 'password' }, { kind: 'text', text: '密码' }] };
const mine: SearchPreset = { id: 'u1', name: '案件词', group: '', builtin: false, patterns: [{ kind: 'text', text: 'alice' }] };
const shared: SearchPreset = { id: 'u2', name: '账号', group: '团队', builtin: false, patterns: [{ kind: 'hex', text: '50 4B' }] };

describe('search presets', () => {
  it('groups built-in presets in their order, then the user’s', () => {
    const groups = presetGroups([phone, words, mine, shared]);
    expect(groups.map(group => [group.name, group.builtin, group.presets.map(preset => preset.id)])).toEqual([
      ['个人信息', true, ['mobile-cn']],
      ['凭据', true, ['password-words']],
      ['我的预设', false, ['u1']],
      ['团队', false, ['u2']],
    ]);
    expect(filterPresetGroups(groups, 'PASS').map(group => group.name)).toEqual(['凭据']);
    expect(filterPresetGroups(groups, '团队').map(group => group.presets[0].id)).toEqual(['u2']);
    expect(filterPresetGroups(groups, '  ')).toHaveLength(4);
  });

  it('is checked while all its patterns are in the query', () => {
    const query = [{ kind: 'text' as const, text: 'password' }, { kind: 'text' as const, text: 'other' }];
    expect(presetChecked(words, query)).toBe(false);
    const all = [...query, { kind: 'text' as const, text: '密码' }];
    expect(presetChecked(words, all)).toBe(true);
    expect(withoutPreset(all, words)).toEqual([{ kind: 'text', text: 'other' }]);
  });

  it('edits patterns as lines, keeping the names of unchanged ones', () => {
    expect(presetText(phone)).toBe('re:1[3-9][0-9]{9}');
    expect(presetPatternsOfText('re:1[3-9][0-9]{9}\nre:\\d{4}\n', phone.patterns)).toEqual([
      { kind: 'regex', text: '1[3-9][0-9]{9}', label: '手机号' },
      { kind: 'regex', text: '\\d{4}' },
    ]);
    expect(draftPreset(phone.patterns, '副本')).toEqual({ id: '', name: '副本', group: '', builtin: false, patterns: phone.patterns });
  });
});
