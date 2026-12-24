// What the player of the site is doing. `A` is {provider, set, to}, where `set`
// is true to play, false to pause and null to only look, and `to` is a second
// of the song to go to.
const p = A.provider;
const visible = e => e && e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
const text = path => document.querySelector(path)?.textContent.trim() || '';
const control = document.querySelector({netease: '.m-playbar .btns .ply', qq: '.btn_big_play, #btnplay', kugou: '#toggle'}[p]);
const pausedClass = /(?:pas|pause|icon-playbar-pause|btn_big_play--pause)(?:\s|$)/;
const clocks = {netease: '.m-playbar .time', qq: '.player_music__time, .player__time', kugou: '.change-time, .all-time'};
const seconds = s => { const [m, d] = s.split(':').map(Number); return m * 60 + d; };
const readTimes = () => [...document.querySelectorAll(clocks[p])].flatMap(e => e.textContent.match(/\d{1,3}:\d{2}/g) || []);
let times = readTimes();
const byUse = (a, b) => (a.paused - b.paused) || (b.currentTime - a.currentTime);
const media = [...document.querySelectorAll('audio')].sort(byUse)[0];
const sound = media || [...(window.__paperMedia || [])].sort(byUse)[0];
if (A.to != null && sound) sound.currentTime = A.to;
else if (A.to != null && p === 'qq') {
  // Its sound comes from a decoder of its own, which follows the bar.
  const bar = document.querySelector('.player_progress'), all = seconds(times[1] || '0:00');
  let left = 0;
  for (let e = bar; e; e = e.offsetParent) left += e.offsetLeft;
  if (bar?.offsetWidth && all) bar.dispatchEvent(new MouseEvent('click', {bubbles: true, clientX: left + bar.offsetWidth * A.to / all}));
  times = readTimes();
}
// Without a membership some songs are only a piece from the middle.
const trial = p === 'qq' && (!!document.querySelector('.player_music__try') || parseFloat(document.querySelector('.player_progress__load')?.style.marginLeft) > 0);
const running = () => media && media.readyState ? !media.paused && !media.ended : !!(control && pausedClass.test(control.className));
// The buttons of QQ are drawn before its scripts answer to them.
const listens = p !== 'qq' || (control && Object.keys(control).some(k => k.startsWith('__react'))) || performance.now() > 12000;
if (A.set !== null && running() !== A.set && listens) {
  if (media && !A.set) media.pause();
  else if (control) control.click();
  else if (media) media.play()?.catch(() => {});
}
const about = navigator.mediaSession?.metadata;
const names = {netease: '.m-playbar .words .name', qq: '.song_info__name a, .player_music__info a', kugou: '#songName, .songName, .song_name'};
const current = {netease: '.listlyric .z-sel', qq: '#lrc_content .on, .song_info__lyric .on', kugou: '.lrcContent .on, .songModule .on, .displayRange .on'};
const line = document.querySelector(current[p]);
const all = line?.parentElement ? [...line.parentElement.children] : [];
const at = Math.max(0, all.indexOf(line) - 1);
const dialogs = {netease: '.m-layer, .m-playbar .tip, .m-playbar .tip-1', qq: '.yqq-dialog, .popup_hint, #login_div', kugou: '.kg_popup_login, .kg_popup, .playTips'};
const message = [...document.querySelectorAll(dialogs[p])].filter(visible).map(e => e.innerText).join(' ').slice(0, 1200);
const loginFrame = [...document.querySelectorAll('iframe')].some(e => visible(e) &&
  /graph\.qq\.com\/connect|open\.weixin\.qq\.com\/connect|login-user\.kugou\.com\/login/.test(e.src));
const art = about?.artwork?.length ? about.artwork[about.artwork.length - 1].src : '';
const images = {netease: '.m-playbar .head img', qq: '.song_info__cover img, .song_info__pic, .song_info img', kugou: '#singerImg, .albumImg img, .album-img img'};
return {title: about?.title || text(names[p]), artist: about?.artist || '',
  position: (A.to != null ? sound : media)?.currentTime || seconds(times[0] || '0:00'),
  duration: Number.isFinite(media?.duration) ? media.duration : seconds(times[1] || '0:00'),
  playing: !!running(), trial, ended: media?.ended || false, failed: !!media?.error, control: !!control, message,
  login: loginFrame || /登录获取更懂你的好音乐|QQ登录微信登录/.test(document.body?.innerText || ''),
  cover: art || document.querySelector(images[p])?.src || '',
  lyric: line?.textContent.trim().slice(0, 150) || '', lyrics: all.slice(at, at + 4).map(e => e.textContent.trim().slice(0, 150))};
