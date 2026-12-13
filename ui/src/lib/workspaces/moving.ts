/**
 * Pages this device is moving between trees: made private, restricted to some people, or opened
 * to everyone again. Each leaves the list of pages a moment before its new tree arrives, and stays
 * open meanwhile rather than another page opening.
 */
const until = new Map<string, number>();

/** For how long a move may take to arrive. */
const FOR = 15_000;

/** `page` is being moved now. */
export function moving(page: string): void {
  until.set(page, Date.now() + FOR);
}

/** Whether `page` was moved here a moment ago. */
export function isMoving(page: string): boolean {
  const t = until.get(page);
  if (t === undefined) return false;
  if (t < Date.now()) {
    until.delete(page);
    return false;
  }
  return true;
}
