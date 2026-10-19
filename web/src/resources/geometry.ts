// ResIndexView.kt: bodyMedium 14sp × 1.3, ID 160dp, name/value 240dp.
export const ROW_HEIGHT = 14 * 1.3;
export const ID_WIDTH = 160;
export const CELL_WIDTH = 240;
export const FIXED_WIDTH = ID_WIDTH + CELL_WIDTH;
export function columnAt(x: number, scrollLeft: number) {
  if (x < ID_WIDTH) return 0;
  if (x < FIXED_WIDTH) return 1;
  return 2 + Math.floor((x - FIXED_WIDTH + scrollLeft) / CELL_WIDTH);
}
export function visibleRows(top: number, height: number, total: number) {
  return {
    start: Math.max(0, Math.floor(top / ROW_HEIGHT)),
    end: Math.min(total, Math.ceil((top + height - ROW_HEIGHT) / ROW_HEIGHT)),
  };
}
