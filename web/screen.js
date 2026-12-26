'use strict';
// A browser as a screen. It asks for the next picture like a PaperS3 does and
// waits until there is one. Written for old tablets as well.
(function () {
  var picture = document.querySelector('img'), note = document.querySelector('p'), button = document.querySelector('button');
  var version = -1, address = '', id = '';
  try { id = localStorage.getItem('screen') || ''; } catch (e) { /* private mode */ }
  if (!/^web-[0-9a-f]{8}$/.test(id)) {
    id = 'web-' + ('0000000' + Math.floor(Math.random() * 4294967296).toString(16)).slice(-8);
    try { localStorage.setItem('screen', id); } catch (e) { /* a new one next time */ }
  }
  // Somebody at the computer has to agree to every screen, and may remove it.
  function next(again) {
    var request = new XMLHttpRequest();
    request.open('GET', '/api/screen.png?wait=10&after=' + version);
    request.responseType = 'blob';
    request.timeout = 20000;
    request.setRequestHeader('X-Paper-Id', id);
    request.setRequestHeader('X-Paper-Model', 'Browser');
    if (again) request.setRequestHeader('X-Paper-Ask', '1');
    request.onload = function () {
      var state = request.getResponseHeader('X-Screen'), shown = request.status === 200 || request.status === 304;
      if (request.status === 200) {
        version = request.getResponseHeader('X-Frame-Version');
        var old = address;
        address = URL.createObjectURL(request.response);
        picture.src = address;
        if (old) URL.revokeObjectURL(old);
      }
      if (state) { version = -1; picture.removeAttribute('src'); }
      note.textContent = shown ? '' : state === 'waiting' ? '等待添加：请在电脑上的 Paper Agent“屏幕”页中点击“添加”。'
        : state === 'refused' ? '这块屏幕已从 Paper Agent 中移除。' : '电脑上的局域网访问没有启用。';
      button.hidden = state !== 'refused';
      if (state !== 'refused') setTimeout(next, shown ? 0 : state === 'waiting' ? 2000 : 5000);
    };
    request.onerror = request.ontimeout = function () {
      note.textContent = '连接不上电脑，正在重试…';
      setTimeout(next, 3000);
    };
    request.send();
  }
  button.onclick = function () { button.hidden = true; note.textContent = '正在申请…'; next(true); };
  function touch(x, y) {
    var box = picture.getBoundingClientRect(), request = new XMLHttpRequest();
    request.open('POST', '/api/touch');
    request.setRequestHeader('Content-Type', 'application/json');
    request.setRequestHeader('X-Paper-Id', id);
    request.send(JSON.stringify({
      x: Math.min(959, Math.max(0, Math.round((x - box.left) * 960 / box.width))),
      y: Math.min(539, Math.max(0, Math.round((y - box.top) * 540 / box.height)))
    }));
  }
  // The first touch only fills the screen, so that it does not open a page as
  // well. Where that is not possible, every touch counts.
  var root = document.documentElement, fill = !navigator.standalone && (root.requestFullscreen || root.webkitRequestFullscreen);
  function isFull() { return document.fullscreenElement || document.webkitFullscreenElement; }
  picture.onclick = function (event) {
    var x = event.clientX, y = event.clientY;
    if (!fill || isFull()) return touch(x, y);
    function refused() { fill = null; touch(x, y); }
    var asked = fill.call(root);
    if (asked && asked.catch) asked.catch(refused);
    else setTimeout(function () { if (!isFull()) refused(); }, 800);
  };
  // Keep a tablet awake where the browser allows it.
  function awake() { if (navigator.wakeLock && !document.hidden) navigator.wakeLock.request('screen').catch(function () {}); }
  document.addEventListener('visibilitychange', awake);
  awake();
  next();
})();
