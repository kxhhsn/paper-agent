'use strict';
// Taking hold of something and moving it, with a mouse, a finger or the arrow
// keys. The entries of lists are moved here; the cards of the start page add a
// way of their own.

/** What can be carried, by `data-carry`. `begin`, `over` and `drop` are told
 *  what is held, `step` which arrow key was pressed on an element. */
const carriers = {};
/** What somebody holds: `from` is the element, `x` and `y` are where it was
 *  touched, and `moved` tells whether it has left its place. */
let held = null;

document.addEventListener('pointerdown', event => {
  const from = event.target.closest('[data-carry]'), how = carriers[from?.dataset.carry];
  if (!how || event.button) return;
  // Buttons keep working, and with a finger most things scroll the page.
  const free = !event.target.closest('button, input, select, a') && (event.pointerType === 'mouse' || how.whole);
  if (free || event.target.closest('.grip')) held = {how, from, pointer: event.pointerId, x: event.pageX, y: event.pageY, moved: false};
});
document.addEventListener('pointermove', event => {
  if (!held || event.pointerId !== held.pointer) return;
  const x = event.pageX - held.x, y = event.pageY - held.y;
  if (!held.moved) {
    if (Math.hypot(x, y) < 5) return;
    held.moved = true;
    held.from.setPointerCapture(event.pointerId);
    document.body.classList.add('carrying');
    held.how.begin(held);
  }
  held.how.over(held, x, y, event);
});
/** `drop` hears whether it was let go on purpose or given up. */
function letGo(done) {
  const thing = held;
  held = null;
  document.body.classList.remove('carrying');
  if (thing.moved) thing.how.drop(thing, done);
  // Something new may have waited.
  else drawPage();
}
for (const name of ['pointerup', 'pointercancel']) {
  document.addEventListener(name, event => { if (event.pointerId === held?.pointer) letGo(name === 'pointerup'); });
}
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && held) return letGo(false);
  const way = {ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1]}[event.key];
  const from = event.target.closest?.('[data-carry]');
  if (!way || !from || event.target !== from && !event.target.closest('.grip')) return;
  if (carriers[from.dataset.carry].step(from, way) !== false) event.preventDefault();
});

// ------------------------------------------------------------------- lists

/** What is saved after an entry was moved: name of the list → function of its
 *  old and its new place, which tells whether that worked. */
const orders = {};
const grip = key => `<button type="button" class="plain grip" data-key="${esc(key)}" aria-label="拖动排序，也可以用上下键" title="拖动排序">
  ${icon('GripVertical')}</button>`;
/** A list whose entries are moved with the grip in front of them. `row` draws
 *  one of them, `key` tells them apart. */
const sortable = (name, list, row, key, kind = '') => `<ul class="rows ${kind}" data-order="${name}">${list.map((item, i) =>
  `<li data-carry="row">${list.length > 1 ? grip(`${name}-${key(item)}`) : ''}${row(item, i)}</li>`).join('')}</ul>`;

function moved(list, from, to) {
  const out = [...list];
  out.splice(to, 0, ...out.splice(from, 1));
  return out;
}
const placeInList = row => [...row.parentElement.children].indexOf(row);

carriers.row = {
  begin(h) {
    h.rows = [...h.from.parentElement.children];
    h.boxes = h.rows.map(row => { const b = row.getBoundingClientRect(); return {top: b.top + scrollY, height: b.height}; });
    h.at = h.to = placeInList(h.from);
    h.from.classList.add('lifted');
  },
  over(h, x, y, event) {
    const own = h.boxes[h.at], middle = box => box.top + box.height / 2;
    h.to = h.boxes.filter((box, i) => i !== h.at && middle(box) < middle(own) + y).length;
    // The others make room for it.
    h.rows.forEach((row, i) => {
      const shift = i === h.at ? y : i > h.at && i <= h.to ? -own.height : i < h.at && i >= h.to ? own.height : 0;
      row.style.transform = shift ? `translateY(${shift}px)` : '';
    });
    if (event.clientY < 70) scrollBy(0, -14); else if (event.clientY > innerHeight - 70) scrollBy(0, 14);
  },
  async drop(h, done) {
    const {order} = h.from.parentElement.dataset;
    // A new list is drawn if it was saved. Otherwise all of them go back.
    if (done && h.to !== h.at && await orders[order](h.at, h.to)) return;
    h.from.classList.remove('lifted');
    for (const row of h.rows) row.style.transform = '';
    drawPage();
  },
  step(row, [, down]) {
    const at = placeInList(row), to = at + down;
    if (!down) return false;
    if (to >= 0 && to < row.parentElement.children.length) orders[row.parentElement.dataset.order](at, to);
  },
};
