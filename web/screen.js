'use strict';
// A browser as a screen. It asks for the next picture like a PaperS3 does and
// waits until there is one. Written for old tablets as well.
(function () {
  var picture = document.querySelector('img'), note = document.querySelector('p');
  var version = -1, address = '', id = '';
  try { id = localStorage.getItem('screen') || ''; } catch (e) { /* private mode */ }
  if (!/^web-[0-9a-f]{8}$/.test(id)) {
    id = 'web-' + ('0000000' + Math.floor(Math.random() * 4294967296).toString(16)).slice(-8);
    try { localStorage.setItem('screen', id); } catch (e) { /* a new one next time */ }
  }
  function next() {
    var request = new XMLHttpRequest();
    request.open('GET', '/api/screen.png?wait=10&after=' + version);
    request.responseType = 'blob';
    request.timeout = 20000;
    request.setRequestHeader('X-Paper-Id', id);
    request.setRequestHeader('X-Paper-Model', 'Browser');
    request.onload = function () {
      if (request.status === 200) {
        version = request.getResponseHeader('X-Frame-Version');
        var old = address;
        address = URL.createObjectURL(request.response);
        picture.src = address;
        if (old) URL.revokeObjectURL(old);
      }
      note.textContent = request.status === 200 || request.status === 304 ? '' : '电脑上的局域网连接没有打开。';
      setTimeout(next, note.textContent ? 5000 : 0);
    };
    request.onerror = request.ontimeout = function () {
      note.textContent = '连接不上电脑，正在重试…';
      setTimeout(next, 3000);
    };
    request.send();
  }
  picture.onclick = function (event) {
    var root = document.documentElement;
    if (!document.fullscreenElement && root.requestFullscreen) root.requestFullscreen().catch(function () {});
    var box = picture.getBoundingClientRect(), request = new XMLHttpRequest();
    request.open('POST', '/api/touch');
    request.setRequestHeader('Content-Type', 'application/json');
    request.setRequestHeader('X-Paper-Id', id);
    request.send(JSON.stringify({
      x: Math.min(959, Math.max(0, Math.round((event.clientX - box.left) * 960 / box.width))),
      y: Math.min(539, Math.max(0, Math.round((event.clientY - box.top) * 540 / box.height)))
    }));
  };
  // Keep a tablet awake where the browser allows it.
  function awake() { if (navigator.wakeLock && !document.hidden) navigator.wakeLock.request('screen').catch(function () {}); }
  document.addEventListener('visibilitychange', awake);
  awake();
  next();
})();
