<template>
  <Teleport to="body">
    <div
      v-if="open"
      ref="panelRef"
      class="ui-menu ui-popover"
      popover="manual"
      role="dialog"
      tabindex="-1"
      :aria-label="label"
      :style="{ width: width ? `${width}px` : undefined }"
      @keydown="onKeydown"
    >
      <slot />
    </div>
  </Teleport>
</template>

<script setup lang="ts">
import { nextTick, onBeforeUnmount, onDeactivated, ref, watch } from 'vue';

/**
 * A panel in the top layer below its anchor: a press outside it or its anchor, a scroll outside
 * it, a resize or Escape closes it (Escape returns the focus to the anchor). The lists of `UiSelect`
 * and context menus opened from inside belong to it. Focus moves to the first field when it opens.
 */
const props = withDefaults(defineProps<{
  anchor: HTMLElement | null;
  /** Accessible name of the panel. */
  label: string;
  width?: number;
  /** Which edge of the anchor the panel lines up with. */
  align?: 'start' | 'end';
  /** Where the focus goes when the panel opens: a selector inside it, else its first field. */
  initialFocus?: string;
}>(), { width: undefined, align: 'start', initialFocus: undefined });
const open = defineModel<boolean>('open', { required: true });

const panelRef = ref<HTMLElement | null>(null);
const MARGIN = 8;
const GAP = 6;
let active = false;

const FOCUSABLE = 'input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])';

function belongs(target: EventTarget | null): boolean {
  if (!(target instanceof Node)) return false;
  if (panelRef.value?.contains(target) || props.anchor?.contains(target)) return true;
  return target instanceof Element && Boolean(target.closest('.ui-select-list, .ui-context-menu'));
}

/** Places the panel below the anchor, inside the window, scrolling within when it is too tall. */
function place() {
  const panel = panelRef.value;
  const anchor = props.anchor;
  if (!panel || !anchor) return;
  const rect = anchor.getBoundingClientRect();
  const width = panel.offsetWidth;
  const left = props.align === 'end' ? rect.right - width : rect.left;
  panel.style.left = `${Math.max(MARGIN, Math.min(left, window.innerWidth - width - MARGIN))}px`;
  const top = rect.bottom + GAP;
  panel.style.top = `${top}px`;
  panel.style.maxHeight = `${Math.max(160, window.innerHeight - top - MARGIN)}px`;
}

function activate() {
  const panel = panelRef.value;
  if (!open.value || !panel || active) return;
  active = true;
  if (typeof panel.showPopover === 'function') {
    try {
      panel.showPopover();
    } catch {
      // Already shown: the fixed layer still places it.
    }
  }
  place();
  const target = (props.initialFocus && panel.querySelector<HTMLElement>(props.initialFocus)) || panel.querySelector<HTMLElement>(FOCUSABLE);
  (target ?? panel).focus({ preventScroll: true });
  document.addEventListener('pointerdown', onOutsidePointer, true);
  document.addEventListener('scroll', onScroll, { capture: true, passive: true });
  window.addEventListener('resize', close);
}

function deactivate() {
  if (!active) return;
  active = false;
  document.removeEventListener('pointerdown', onOutsidePointer, true);
  document.removeEventListener('scroll', onScroll, true);
  window.removeEventListener('resize', close);
}

function close() {
  deactivate();
  if (open.value) open.value = false;
}

function onOutsidePointer(event: PointerEvent) {
  if (!belongs(event.target)) close();
}

function onScroll(event: Event) {
  if (!belongs(event.target)) close();
}

function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing) return;
  event.preventDefault();
  event.stopPropagation();
  close();
  props.anchor?.focus({ preventScroll: true });
}

watch(open, value => {
  if (value) void nextTick(activate);
  else deactivate();
}, { flush: 'sync' });
onDeactivated(close);
onBeforeUnmount(deactivate);

/** Moves the focus to an element of the panel, once it is open. */
function focusWithin(selector: string) {
  void nextTick(() => {
    const element = panelRef.value?.querySelector<HTMLElement>(selector);
    if (!element) return;
    element.scrollIntoView({ block: 'nearest' });
    const field = element.matches(FOCUSABLE) ? element : element.querySelector<HTMLElement>(FOCUSABLE);
    field?.focus({ preventScroll: true });
  });
}

defineExpose({ place, focusWithin });
</script>

<style scoped>
/* Normally in the top layer through the Popover API; the fixed layer and z-index only matter
   where that API is missing. */
.ui-popover {
  position: fixed;
  inset: auto;
  z-index: 9000;
  margin: 0;
  max-width: calc(100vw - 16px);
  padding: 12px;
  overflow-x: hidden;
  overflow-y: auto;
  overscroll-behavior: contain;
  outline: none;
  transform-origin: top left;
}
</style>
