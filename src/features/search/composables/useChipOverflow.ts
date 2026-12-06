import { onBeforeUnmount, onMounted, ref, type Ref } from 'vue';

/**
 * Keeps a wrapping row of chips to `lines` lines. With every chip laid out, the chips from the next
 * line on are hidden, and as many more as the "+N" button needs room for on the last line. The
 * chips carry `data-chip`; a hidden chip, and the button while nothing is hidden, get the class
 * `hidden`, which must take them out of the layout.
 */
export function useChipOverflow(row: Ref<HTMLElement | null>, more: Ref<HTMLElement | null>, lines: number) {
  /** Chips shown; the rest are behind the button. */
  const visibleCount = ref(Number.MAX_SAFE_INTEGER);

  function measure() {
    const element = row.value;
    const button = more.value;
    if (!element || !button) return;
    const chips = [...element.querySelectorAll<HTMLElement>('[data-chip]')];
    for (const chip of chips) chip.classList.remove('hidden');
    button.classList.add('hidden');
    const tops = [...new Set(chips.map(chip => chip.offsetTop))].sort((left, right) => left - right);
    let cut = chips.length;
    if (tops.length > lines) {
      const last = tops[lines - 1];
      cut = chips.findIndex(chip => chip.offsetTop > last);
      for (const chip of chips.slice(cut)) chip.classList.add('hidden');
      button.classList.remove('hidden');
      while (cut > 0 && button.offsetTop > last) {
        cut -= 1;
        chips[cut].classList.add('hidden');
      }
    }
    visibleCount.value = cut;
  }

  let observer: ResizeObserver | null = null;
  onMounted(() => {
    measure();
    if (typeof ResizeObserver !== 'undefined' && row.value) {
      observer = new ResizeObserver(() => measure());
      observer.observe(row.value);
    }
  });
  onBeforeUnmount(() => observer?.disconnect());

  return { visibleCount, measure };
}
