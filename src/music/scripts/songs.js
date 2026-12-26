// The songs a page lists: what was found, or the hit list. `A` is {provider, chart}.
const doc = A.provider === 'netease' ? document.querySelector('#g_iframe')?.contentDocument : document;
const visible = e => e && e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
const text = (root, path) => root?.querySelector(path)?.textContent.trim() || '';
const body = (document.body?.innerText || '') + ' ' + (doc && doc !== document ? doc.body?.innerText || '' : '');
const dialogs = {netease: '.m-layer', qq: '.yqq-dialog, #login_div', kugou: '.kg_popup_login'};
const login = [...document.querySelectorAll(dialogs[A.provider])].some(e => visible(e) &&
  (e.querySelector('iframe') || /扫码登录|登录获取|QQ登录|微信登录/.test(e.innerText))) ||
  /登录获取更懂你的好音乐|QQ登录微信登录/.test(body);
const region = /所在(?:的)?地区(?:暂时)?(?:无法|不能|不可)使用|当前地区(?:暂)?不支持/.test(body);
const answer = {rows: [], login, region, blank: !body.trim(),
  empty: /未能找到相关搜索结果|暂无搜索结果|没有找到相关歌曲|未找到(?:相关)?结果/.test(body)};
if (!doc) return answer;
// Songs for members of the service carry a sign.
const members = row => !!row?.querySelector('[class*="vip" i], [title="VIP"]');
const all = path => [...doc.querySelectorAll(path)].slice(0, 100);
const names = (row, path) => [...(row?.querySelectorAll(path) || [])].map(x => x.title || x.textContent.trim()).join(' / ');
if (A.chart) {
  // Netease hides nonsense between the letters; the hints are clean.
  const rows = {netease: 'table.m-table tbody tr', qq: '.songlist__item', kugou: '.pc_temp_songlist li'}[A.provider];
  for (const row of all(rows)) {
    const link = row.querySelector('a[href^="/song?id="], a[href*="/songDetail/"], a[href*="/mixsong/"]');
    if (!link) continue;
    const own = {members: members(row)};
    if (A.provider === 'kugou') answer.rows.push({...own, name: row.title || link.title, href: link.href, length: text(row, '.pc_temp_time')});
    else if (A.provider === 'qq') answer.rows.push({...own, title: link.title || link.textContent.trim(), href: link.href, artist: names(row, '.songlist__artist a'),
      length: text(row, '.songlist__time'), album: row.querySelector('a[href*="/albumDetail/"]')?.title || '', artwork: row.querySelector('a[href*="/albumDetail/"]')?.href || ''});
    else answer.rows.push({...own, title: row.querySelector('b[title]')?.title || '', href: link.href, artist: row.querySelector('td:last-child [title]')?.title || '',
      length: text(row, '.u-dur'), artwork: row.querySelector('[data-res-pic]')?.dataset.resPic || ''});
  }
  return answer;
}
let anchors = [];
if (A.provider === 'netease') {
  if (doc.location.pathname.startsWith('/search')) anchors = all('a[href^="/song?id="], a[href^="/#/song?id="]');
} else if (A.provider === 'qq') {
  if (location.pathname.endsWith('/search')) anchors = all('a[href*="/songDetail/"]');
} else {
  anchors = all('a.song_name');
}
for (const a of anchors) {
  if (!a.textContent.trim()) continue;
  if (A.provider === 'kugou') {
    const row = a.closest('li');
    answer.rows.push({members: members(row), name: a.title || a.textContent.trim(), album: text(row, '.album_name'), length: text(row, '.width_t_li')});
  } else {
    const row = a.closest('.songlist__item, .item, tr, li, [class*="song-item"], [class*="songItem"]');
    const artist = text(row, '.songlist__artist, [class*="artist"], [class*="singer"]') ||
      [...(row?.querySelectorAll('a[href*="/artist?id="], a[href*="/singerDetail/"]') || [])].map(x => x.textContent.trim()).join(' / ');
    answer.rows.push({members: members(row), title: a.textContent.trim(), artist, href: a.href,
      album: text(row, 'a[href*="/album?id="], a[href*="/albumDetail/"], .songlist__album'),
      length: text(row, '.songlist__time, .time, [class*="duration"]')});
  }
}
return answer;
