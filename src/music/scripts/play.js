// Press the button that starts the song of this page. `A` is {provider, row}.
// Answers `done`, the address of the player in `next`, a `problem`, or that the
// page is still `blank`.
if (window.__paperNext) { const next = window.__paperNext; window.__paperNext = ''; return {done: true, next}; }
if (!document.body?.innerText.trim()) return {blank: true};
const waited = window.__paperPressed ? Date.now() - window.__paperPressed : 0;
// QQ always opens its player, and Netease names the song in its bar or shows
// a dialog. If nothing happened, nobody was listening yet: press again.
const seen = path => [...document.querySelectorAll(path)].some(e => e.getClientRects().length && e.textContent.trim());
const answered = A.provider === 'kugou' || (A.provider === 'netease' && (window.__paperPresses > 2 || seen('.m-playbar .words .name, .m-layer, .m-playbar .tip')));
if (waited && answered) return {done: waited > 1500};
if (document.readyState === 'loading' || (waited && waited < 2500)) return {};
const press = e => { window.__paperPressed = Date.now(); window.__paperPresses = (window.__paperPresses || 0) + 1; e.click(); return {}; };
if (A.provider === 'netease') {
  const doc = document.querySelector('#g_iframe')?.contentDocument;
  if (!doc) return {};
  if (doc.querySelector('#content-operation .u-btni-openvipply')) return {problem: 'member'};
  if (/您所在的地区暂时无法使用|所在地区暂时无法使用/.test(doc.body?.innerText || '')) return {problem: 'region'};
  const button = doc.querySelector('#content-operation [data-res-action=play]');
  if (button) return press(button);
  if (doc.querySelector('#content-operation .u-btni-play-dis, #content-operation .u-btni-play.u-btni-play-dis')) return {problem: 'member'};
  return {};
}
if (A.provider === 'qq') {
  const button = document.querySelector('.data__actions .mod_btn_green');
  // The button is drawn seconds before the scripts of the page answer to it.
  const listens = button && (Object.keys(button).some(k => k.startsWith('__react')) || performance.now() > 12000);
  return listens ? press(button) : {};
}
if (!A.row) return {done: true};
const same = (a, b) => a.replace(/\s+/g, ' ').trim() === b;
const row = [...document.querySelectorAll('a.song_name')].find(a => {
  const line = a.closest('li');
  const cell = path => line?.querySelector(path)?.textContent.trim() || '';
  return same(a.title || a.textContent, A.row[1]) && (!A.row[2] || cell('.album_name') === A.row[2]) &&
    (!A.row[3] || cell('.width_t_li') === A.row[3]);
});
return row ? press(row) : {};
